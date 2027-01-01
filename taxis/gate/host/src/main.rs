//! The redeemer's host for the Taxis gate program (`taxis/gate/program`). It fetches everything the program reads,
//! checks it natively first (so nothing is proven that the program would refuse), writes the program's input and
//! runs it.
//!
//!   taxis-gate-host preflight --consensus-rpc <url> --execution-rpc <url> --pool <gate> --seed <seed> [--fork-witness <file>]
//!   taxis-gate-host <mode> --elf <gate ELF> --consensus-rpc <url> --execution-rpc <url>
//!       [--pool 0x.. --seed 0x.. --key <file with the redeemer's 32-byte secret, hex>]
//!       [--nonce w0,w1,w2,w3] [--stdin-out <file>] [--other-groth16-key] [--save <file>] [--fork-witness <file>]
//!   taxis-gate-host <mode> --elf <gate ELF> --load <file> --key <file> [--pool 0x.. --seed 0x..] [--nonce w0,w1,w2,w3] ...
//!
//! --save: after the fetch and the native check, write the program's input to a file, without the burn's secret
//! (`taxis_gate_core::saved`). Needs --pool, --seed and --key. Do this right after the burn is finalized, with mode
//! `inputs`: `taxis-gate-host inputs --consensus-rpc .. --execution-rpc .. --pool .. --seed .. --key .. --save <file>`.
//! Nothing is written unless the program would accept the inputs now, so the file shows the burn in a finalized state,
//! and unless the file reads back and checks as --load will read it.
//! --load: take the program's input from a file --save wrote and the secret from --key, in place of both nodes. The
//! inputs are replayed natively as fetched ones are, then proven (mode `inputs` stops after the replay: it checks a
//! file). The file names the lock; --pool and --seed, when given with it, must be that lock's. The file keeps working
//! after a fork whose formats this program cannot read (`taxis/DESIGN-gate.md` §5), when the nodes no longer give an
//! input it accepts. It holds no secret, but it names the pool and the lock: it is written mode 0600 like the other
//! files.
//! --fork-witness: for a build that pins no Gloas epoch (mainnet's), once Gloas is live: the chain's own record of when
//! Gloas began (`shared::ForkWitness`; `taxis/gate/fork-witness.mjs` makes the file, once, from public data). The
//! program checks it; a saved input carries it, so --load needs no file.
//! --key: for a kind 1 pool the redeem key's BIP-340 secret, for a kind 2 pool the secret `r` whose hash the burn named.
//! The pool says which it is (`KIND()`, and for kind 2 `LOCK_VERSION()` and `HORIZON()`), read at the proof's block; a
//! pool with no `KIND()` is kind 1's.
//! --nonce: the four nonce words of the lock to open (`cargo run --example poolnonce` prints them from the pool's
//! header). A proof carries its nonce in its fifth public input and opens only the locks encrypted to it, so a proof
//! over a burn needs one; without it SP1 proves with nonce 0.
//! --other-groth16-key: the circuit directory holds another Groth16 key than Succinct's (the Taxis ceremony's): the
//! proof is written, and the SDK's own check, which knows only Succinct's key, is skipped.
//!
//! --stdin-out and the proof file (gate-<mode>.proof.json) are written mode 0600 and never over an existing file.
//!
//! mode: `preflight` (versioned gate RPC only, no key or ELF; exit 0 empty, 2 recorded, 1 check failed),
//! `vkey` (print the program's vkey; --elf only), `inputs` (fetch and check, write --stdin-out), `execute`, `core`,
//! `compressed`, `groth16`.
//! A proving mode gives every thread of the prover a stack of 256 MiB (`THREAD_STACK`): SP1's own 2 MiB can be too
//! little for a large proof.
//! Without --pool the burn is a placeholder: only an `lc-check` build of the program accepts that, and it commits the
//! finalized slot and state root the light client reached, which this host compares with the execution RPC.
use alloy_primitives::{Address, B256};
use anyhow::{anyhow, bail, ensure, Context, Result};
use helios_consensus_core::{calc_sync_period, expected_current_slot, types::{LightClientHeader, OptimisticUpdate}};
use helios_ethereum::rpc::{http_rpc::HttpRpc, ConsensusRpc};
use serde_json::{json, Value};
use sp1_sdk::{blocking::{ProveRequest, Prover, ProverClient}, Elf, HashableKey, ProvingKey, SP1Stdin};
use std::process::ExitCode;
use std::str::FromStr;
use std::time::{Instant, SystemTime};

#[path = "../../program/src/shared.rs"]
mod shared;
use shared::{chain, walk, ForkWitness, GateInputs, Walker, S};
use taxis_gate_core::{header_format_fits, later_forks_fit, saved, Burn, Gloas, LaterFork, SLOTS_PER_EPOCH};

/// The redeemer's burn, for a pool of either kind: read from the execution RPC and checked natively with the program's own
/// check. It lives in `taxis/gate/burn`, with its tests; it is included as is, as `shared.rs` is.
#[path = "../../burn/src/lib.rs"]
#[allow(dead_code)]
mod burn;
use burn::{parse_secret, placeholder, read_burn};

/// The program's input is saved and loaded as the type the guest reads (`taxis_gate_core::saved`): this names the two
/// fields that module reads in it.
impl saved::Inputs for GateInputs {
    fn execution_header(&self) -> Option<&[u8]> {
        self.execution_header.as_ref().map(|h| &h[..])
    }
    fn burn(&self) -> &Burn {
        &self.burn
    }
    fn burn_mut(&mut self) -> &mut Burn {
        &mut self.burn
    }
}

/// A file only its owner reads, never overwritten: the program's input holds the redeem key's secret signature and a
/// proof is a bearer proof, so neither may sit world-readable on a shared machine (as `std::fs::write` leaves a new
/// file, mode 0644). `create_new` also refuses a path that is already there, a planted link included.
fn write_private(path: &str, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path).with_context(|| format!("{path}: a file is never overwritten, remove it first"))?.write_all(bytes)?;
    Ok(())
}

fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == &format!("--{name}")).and_then(|i| a.get(i + 1).cloned())
}
fn has(name: &str) -> bool {
    std::env::args().any(|x| x == format!("--{name}"))
}
fn need(name: &str) -> Result<String> {
    arg(name).ok_or_else(|| anyhow!("missing --{name}"))
}

async fn eth(rpc: &str, method: &str, params: Value) -> Result<Value> {
    let r: Value = reqwest::Client::new()
        .post(rpc)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
        .send()
        .await?
        .json()
        .await?;
    r.get("result").cloned().filter(|v| !v.is_null()).ok_or_else(|| anyhow!("{method}: {r}"))
}

/// What the consensus node says of the forks this build does not pin (`/eth/v1/config/fork_schedule`; a fork with no
/// date yet has the far-future epoch and is left out): Gloas, and the forks after it, oldest first. For a build that
/// pins Gloas the first is the pin. For one that does not, it is the fork the node lists as following the last
/// version before Gloas, and it only tells this host whether to ask for a fork witness: the program takes Gloas from
/// the chain's state, never from here. The later forks go to the program as the redeemer's claim, and the committee's
/// signatures settle them, so a node that lies here only makes a proof that does not verify.
async fn node_schedule(consensus: &str) -> Result<(Option<Gloas>, Vec<LaterFork>)> {
    let url = format!("{}/eth/v1/config/fork_schedule", consensus.trim_end_matches('/'));
    let v: Value = reqwest::Client::new().get(&url).send().await?.json().await?;
    let version = |f: &Value, k: &str| -> Result<[u8; 4]> {
        let hex = f[k].as_str().ok_or_else(|| anyhow!("fork schedule: no {k}"))?.trim_start_matches("0x");
        ensure!(hex.len() == 8, "fork schedule: a version is four bytes");
        let mut out = [0u8; 4];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)?;
        }
        Ok(out)
    };
    // (previous version, current version, epoch) of every fork with a date
    let mut listed = Vec::new();
    for f in v["data"].as_array().ok_or_else(|| anyhow!("fork schedule: {v}"))? {
        let epoch: u64 = f["epoch"].as_str().ok_or_else(|| anyhow!("fork schedule: no epoch"))?.parse()?;
        if epoch != u64::MAX {
            listed.push((version(f, "previous_version")?, version(f, "current_version")?, epoch));
        }
    }
    listed.sort_by_key(|f| f.2);
    let gloas = chain::GLOAS.or_else(|| {
        listed
            .iter()
            .find(|f| f.0 == chain::BEFORE_GLOAS && f.1 != chain::BEFORE_GLOAS)
            .map(|f| Gloas { epoch: f.2, version: f.1 })
    });
    let later: Vec<LaterFork> = match gloas {
        Some(g) => listed.iter().filter(|f| f.2 > g.epoch).map(|f| LaterFork { epoch: f.2, version: f.1 }).collect(),
        None => Vec::new(),
    };
    ensure!(gloas.map_or(true, |g| later_forks_fit(g.epoch, &later)), "the node's fork schedule names two later forks at one epoch");
    Ok((gloas, later))
}

/// A fork witness from a file (`--fork-witness`, JSON): `{"update": <a light-client optimistic update, the `data` a
/// beacon node serves>, "epoch": "<the epoch Gloas began at>", "version": "0x<its version>", "branch": [five 0x roots]}`.
/// `taxis/gate/fork-witness.mjs` makes one. Where the walk takes it (`before`) is set by `build`.
fn read_witness(file: &str) -> Result<ForkWitness> {
    let v: Value = serde_json::from_slice(&std::fs::read(file).with_context(|| file.to_string())?)?;
    let update: OptimisticUpdate<S> = serde_json::from_value(v["update"].clone()).context("fork witness: update")?;
    let epoch: u64 = match &v["epoch"] {
        Value::String(e) => e.parse()?,
        e => e.as_u64().ok_or_else(|| anyhow!("fork witness: no epoch"))?,
    };
    let hex = v["version"].as_str().ok_or_else(|| anyhow!("fork witness: no version"))?.trim_start_matches("0x");
    ensure!(hex.len() == 8, "fork witness: a version is four bytes");
    let mut version = [0u8; 4];
    for (i, b) in version.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)?;
    }
    let branch = v["branch"]
        .as_array()
        .ok_or_else(|| anyhow!("fork witness: no branch"))?
        .iter()
        .map(|x| B256::from_str(x.as_str().unwrap_or_default()).map_err(|e| anyhow!("fork witness: branch: {e}")))
        .collect::<Result<Vec<_>>>()?;
    Ok(ForkWitness { before: 0, update, epoch, version, branch })
}

/// The bytes of the block `hash`'s header. A node with `debug_getRawHeader` gives them whatever fields the chain has
/// by then; without it they are encoded again from `block`, which works only while this build knows every field.
async fn raw_header(execution: &str, hash: B256, block: Value) -> Result<alloy_primitives::Bytes> {
    let raw = match eth(execution, "debug_getRawHeader", json!([hash])).await {
        Ok(v) => serde_json::from_value(v)?,
        Err(no_raw) => {
            let header: alloy_consensus::Header = serde_json::from_value(block)?;
            let raw = alloy_primitives::Bytes::from(taxis_gate_core::alloy_rlp::encode(&header));
            ensure!(
                alloy_primitives::keccak256(&raw) == hash,
                "this build cannot rebuild the block's header (a field it does not know?): use an execution RPC that serves debug_getRawHeader ({no_raw})"
            );
            raw
        }
    };
    ensure!(alloy_primitives::keccak256(&raw) == hash, "the execution RPC's header does not hash to the finalized block");
    Ok(raw)
}

/// The finalized header the light client reaches from `input`, as `taxis_gate_core::saved` reads it (its slot and, by
/// its format, the state root it carries or the execution block it commits to), and the Gloas epoch the walk holds
/// (`u64::MAX` when it knows none). The walk is the program's own (`shared::walk`), run natively. What the program does
/// after the light client is replayed from these (`saved::replay`).
fn reached(input: &GateInputs) -> Result<(saved::Finalized, u64)> {
    let r = walk(input).map_err(|e| anyhow!(e))?;
    let slot = r.head.beacon().slot;
    let head = match &r.head {
        LightClientHeader::Gloas(h) => saved::Finalized::Gloas { slot, execution_block_hash: h.execution_block_hash },
        h => {
            let e = h.execution().map_err(|_| anyhow!("no execution payload"))?;
            saved::Finalized::Payload { slot, state_root: *e.state_root() }
        }
    };
    Ok((head, r.gloas_epoch()))
}

async fn build(consensus: &str, execution: &str) -> Result<(GateInputs, u64, B256)> {
    let rpc = <HttpRpc as ConsensusRpc<S>>::new(consensus);
    let chain_id: u64 = u64::from_str_radix(eth(execution, "eth_chainId", json!([])).await?.as_str().unwrap().trim_start_matches("0x"), 16)?;
    ensure!(chain_id == chain::CHAIN_ID, "the execution RPC is chain {chain_id}, this build is {}", chain::CHAIN_ID);

    let bootstrap = rpc.get_bootstrap(chain::ANCHOR).await.map_err(|e| anyhow!("bootstrap: {e}"))?;
    let now = expected_current_slot(SystemTime::now(), chain::GENESIS_TIME);
    // every handoff from the anchor's period; keep the run that verifies (the last ones may run past the finalized head)
    // a beacon node serves at most 128 updates a request: ask again from where the last answer ended, so an anchor
    // more than 128 periods (about 145 days) back still reaches the head
    let mut period = calc_sync_period::<S>(chain::ANCHOR_SLOT);
    let mut updates = Vec::new();
    for _ in 0..64 {
        let batch = rpc.get_updates(period, 128).await.map_err(|e| anyhow!("updates: {e}"))?;
        let n = batch.len() as u64;
        updates.extend(batch);
        if n < 128 {
            break;
        }
        period += n;
    }
    updates.sort_by_key(|u| *u.signature_slot());
    let finality_update = rpc.get_finality_update().await.map_err(|e| anyhow!("finality update: {e}"))?;
    // An update signed after the finality update is never needed to check the finality update, and one can take the
    // walk past the period the finality update was signed in (a node that kept an old finality update through a
    // stall): leave them out. The fork witness could need one of them, so a walk that ends before Gloas takes no
    // witness (below). The head is read from what is kept: when an update left out named a newer finalized header
    // than any input kept, the head is an older one (on one chain, the finality update's own), and when none kept is
    // past the anchor there is no head until the node serves a newer finality update.
    updates.retain(|u| *u.signature_slot() <= *finality_update.signature_slot());
    let (node_gloas, later_forks) = node_schedule(consensus).await?;
    if !later_forks.is_empty() {
        eprintln!("forks after Gloas, from the consensus node: {later_forks:?}");
    }
    // A build that pins no Gloas reads it from the chain's state once its walk passes it (`shared::ForkWitness`): the
    // witness is the same file for every lock, made once from public data.
    let mut fork_witness = match (arg("fork-witness"), chain::GLOAS) {
        (Some(_), Some(_)) => bail!("this build pins Gloas: it takes no --fork-witness"),
        (Some(file), None) => Some(read_witness(&file)?),
        (None, _) => None,
    };
    if let (Some(w), Some(g)) = (&fork_witness, node_gloas) {
        if (w.epoch, w.version) != (g.epoch, g.version) {
            eprintln!("note: the fork witness names Gloas at epoch {} version {:02x?}, the consensus node at epoch {} version {:02x?}; the program takes the witness's, if the chain's state bears it out", w.epoch, w.version, g.epoch, g.version);
        }
    }
    if let (None, None, Some(g)) = (&fork_witness, chain::GLOAS, node_gloas) {
        ensure!(
            g.epoch.saturating_mul(SLOTS_PER_EPOCH) > now,
            "the consensus node has Gloas live since epoch {}: this build reads Gloas from the chain's state, give --fork-witness <file> (taxis/gate/fork-witness.mjs makes one; a saved input from before Gloas still proves with --load)",
            g.epoch
        );
    }
    // A walk that ends at a finality update signed before Gloas takes no witness: every update kept is signed before
    // Gloas too, and the witness may need a committee that only an update left out teaches, or be past the walk's
    // reach.
    let ends_before_gloas = fork_witness
        .as_ref()
        .is_some_and(|w| finality_update.signature_slot().saturating_sub(1) < w.epoch.saturating_mul(SLOTS_PER_EPOCH));
    if ends_before_gloas {
        fork_witness = None;
    }
    // forks after Gloas can be named only by a walk that knows Gloas
    let later_forks = if chain::GLOAS.is_some() || fork_witness.is_some() { later_forks } else { Vec::new() };
    // the witness goes before the first update signed in the Gloas era: the slot before its signature slot is Gloas's
    if let Some(w) = fork_witness.as_mut() {
        let first = w.epoch.saturating_mul(SLOTS_PER_EPOCH);
        w.before = updates.iter().take_while(|u| u.signature_slot().saturating_sub(1) < first).count() as u32;
    }
    {
        let mut walker = Walker::start(&bootstrap, &later_forks, now).map_err(|e| anyhow!(e))?;
        let mut keep = 0;
        for (i, u) in updates.iter().enumerate() {
            if let Some(w) = &fork_witness {
                if w.before as usize == i {
                    walker.learn(w).map_err(|e| anyhow!("--fork-witness: {e}"))?;
                }
            }
            if walker.update(u).is_err() {
                break;
            }
            keep += 1;
        }
        updates.truncate(keep);
        if let Some(w) = fork_witness.as_mut() {
            w.before = w.before.min(keep as u32);
        }
    }
    let mut input = GateInputs {
        bootstrap,
        updates,
        finality_update,
        expected_current_slot: now,
        later_forks,
        fork_witness,
        execution_header: None,
        burn: placeholder(),
    };
    // the whole walk as the program makes it, natively, before anything is proven: when it refuses, its message is
    // the error
    let reached = walk(&input).map_err(|e| anyhow!(e))?;
    // the program reads the head only in the format its slot has (its `state_root`): the same check here, so that no
    // proof is started that the program would refuse
    let head = reached.head.clone();
    let slot = head.beacon().slot;
    ensure!(
        header_format_fits(slot, reached.gloas_epoch(), matches!(head, LightClientHeader::Gloas(_))),
        "the finalized header at slot {slot} does not come in the format its slot has, and the program refuses it as the head. Right after Gloas begins a node serves the last headers finalized before it inside Gloas updates: wait until a block of the Gloas era is finalized, or prove from an input saved before the fork (--load)"
    );
    let (state_root, number) = match &head {
        LightClientHeader::Gloas(h) => {
            let hash = h.execution_block_hash;
            let v = eth(execution, "eth_getBlockByHash", json!([hash, false])).await?;
            let number = v["number"].as_str().ok_or_else(|| anyhow!("the execution RPC's block has no number"))?;
            let number = u64::from_str_radix(number.trim_start_matches("0x"), 16)?;
            let raw = raw_header(execution, hash, v).await?;
            let state_root = taxis_gate_core::execution_state_root(&raw, hash)
                .ok_or_else(|| anyhow!("the execution header does not read as the finalized block's"))?;
            input.execution_header = Some(raw);
            (state_root, number)
        }
        h => {
            let e = h.execution().map_err(|_| anyhow!("no execution payload"))?;
            (*e.state_root(), *e.block_number())
        }
    };
    eprintln!(
        "anchor slot {} -> finalized slot {} with {} handoffs; execution block {number}, state root {state_root}",
        chain::ANCHOR_SLOT,
        head.beacon().slot,
        input.updates.len()
    );
    Ok((input, number, state_root))
}

/// The stack every thread the prover starts gets, in bytes. SP1 6.2.4 names no stack size for its threads (rayon's and
/// tokio's), so each takes std's default of 2 MiB, and the core prover can overrun that: in its LogUp-GKR trace
/// generation a rayon worker that waits for half of a join takes another such job and runs it on top of its own stack,
/// and these nest. The process then dies with SIGSEGV and no message (seen twice in `taxis/filecheck-prove`, whose
/// proof is larger; this host runs the same prover). std reads `RUST_MIN_STACK` once, when the first thread is started,
/// so `main` sets it before anything else and every thread started after that gets this much. It is address space and
/// not memory: a stack is committed only as deep as its thread goes. A larger value already in the environment is kept.
const THREAD_STACK: usize = 256 << 20;

fn preflight_status(state: burn::preflight::SlotState, block: u64, root: B256, pool: Address, seed: B256) -> ExitCode {
    match state {
        burn::preflight::SlotState::Empty => {
            println!("Verified an empty slot for gate {pool}, seed {seed} at finalized block {block} ({root}). RPC check only.");
            ExitCode::SUCCESS
        }
        burn::preflight::SlotState::Recorded => {
            eprintln!("Redemption key already recorded at finalized block {block}. Check recovery. This check does not verify Bitcoin settlement.");
            ExitCode::from(2)
        }
    }
}

fn main() -> Result<ExitCode> {
    // first of all, while this is the only thread (see THREAD_STACK)
    if std::env::var("RUST_MIN_STACK").ok().and_then(|v| v.parse::<usize>().ok()).map_or(true, |v| v < THREAD_STACK) {
        std::env::set_var("RUST_MIN_STACK", THREAD_STACK.to_string());
    }
    let mode = std::env::args().nth(1).context("mode: preflight | vkey | inputs | execute | core | compressed | groth16")?;
    if mode == "preflight" {
        let args: Vec<_> = std::env::args().skip(2).collect();
        let mut seen = std::collections::HashSet::new();
        for pair in args.chunks(2) {
            ensure!(pair.len() == 2 && !pair[1].starts_with("--")
                && matches!(pair[0].as_str(), "--pool" | "--seed" | "--execution-rpc" | "--consensus-rpc" | "--fork-witness")
                && seen.insert(&pair[0]), "invalid or duplicate preflight option");
        }
        let pool = Address::from_str(&need("pool")?)?;
        let seed = B256::from_str(&need("seed")?)?;
        let (consensus, execution) = (need("consensus-rpc")?, need("execution-rpc")?);
        return tokio::runtime::Runtime::new()?.block_on(async {
            let (_, block, root) = build(&consensus, &execution).await?;
            let state = burn::preflight::check(&execution, block, root, pool, seed).await?;
            Ok(preflight_status(state, block, root, pool, seed))
        });
    }
    run(mode)?;
    Ok(ExitCode::SUCCESS)
}

fn run(mode: String) -> Result<()> {
    if mode == "vkey" {
        // the program's vkey: the `gateVkey` a pool for this build names
        let elf: &'static [u8] = Box::leak(std::fs::read(need("elf")?)?.into_boxed_slice());
        let pk = ProverClient::builder().cpu().build().setup(Elf::Static(elf)).map_err(|e| anyhow!("setup: {e}"))?;
        println!("VKEY {}", pk.verifying_key().bytes32());
        return Ok(());
    }
    let input: GateInputs = if let Some(file) = arg("load") {
        // a saved file and the redeemer's secret: no node is asked anything, and the clock is not read
        ensure!(arg("save").is_none(), "--load reads a saved file and --save writes one: give one of the two");
        let secret = parse_secret(&std::fs::read_to_string(need("key")?)?)?;
        let bytes = std::fs::read(&file).with_context(|| file.clone())?;
        let input: GateInputs = saved::load(chain::CHAIN_ID, &bytes, &secret).map_err(|e| anyhow!("{file}: {e}"))?;
        // the file names the lock, so --pool and --seed are not needed; when given, the file must be that lock's
        if let Some(pool) = arg("pool") {
            ensure!(Address::from_str(&pool)? == input.burn.pool(), "{file} is for the pool {}, not {pool}", input.burn.pool());
        }
        if let Some(seed) = arg("seed") {
            ensure!(B256::from_str(&seed)? == input.burn.seed(), "{file} is for the lock of seed {}, not {seed}", input.burn.seed());
        }
        // the whole program natively, as for fetched inputs: the light client, then the state root and the burn
        let (head, gloas) = reached(&input)?;
        let s = saved::replay(chain::CHAIN_ID, gloas, &head, &input).map_err(|e| anyhow!("{file}: {e}"))?;
        eprintln!("{file} checks natively, with no node: S = {}", hex::encode(s));
        input
    } else {
        ensure!(arg("save").is_none() || arg("pool").is_some(), "--save writes a burn's inputs: give --pool, --seed and --key");
        let (consensus, execution) = (need("consensus-rpc")?, need("execution-rpc")?);
        let rt = tokio::runtime::Runtime::new()?;
        let input = rt.block_on(async {
            let (mut input, block, root) = build(&consensus, &execution).await?;
            if let Some(pool) = arg("pool") {
                let secret = std::fs::read_to_string(need("key")?)?;
                let (burn, s) = read_burn(
                    &execution,
                    chain::CHAIN_ID,
                    block,
                    root,
                    Address::from_str(&pool)?,
                    B256::from_str(&need("seed")?)?,
                    &secret,
                )
                .await?;
                input.burn = burn;
                eprintln!("the burn checks natively: S = {}", hex::encode(s));
            }
            anyhow::Ok(input)
        })?;
        drop(rt);
        input
    };
    if let Some(out) = arg("save") {
        // refused unless the program would accept these inputs now, under the finalized header they reach
        let (head, gloas) = reached(&input)?;
        let file = saved::save(chain::CHAIN_ID, gloas, &head, &input).map_err(|e| anyhow!("--save: {e}"))?;
        // and read back as --load will read it, before anything is written: a file that would not check later is
        // found now, while the nodes still answer
        let secret = parse_secret(&std::fs::read_to_string(need("key")?)?)?;
        let again: GateInputs =
            saved::load(chain::CHAIN_ID, &file, &secret).map_err(|e| anyhow!("--save: the file does not read back: {e}"))?;
        let (head, gloas) = reached(&again)?;
        saved::replay(chain::CHAIN_ID, gloas, &head, &again)
            .map_err(|e| anyhow!("--save: the file does not check when read back: {e}"))?;
        write_private(&out, &file)?;
        eprintln!("wrote {out}: the program's input without the burn's secret; `--load {out} --key <file>` proves from it with no node");
    }
    let bytes = serde_cbor::to_vec(&input)?;
    let mut stdin = SP1Stdin::new();
    stdin.write_vec(bytes);
    if let Some(out) = arg("stdin-out") {
        write_private(&out, &serde_json::to_vec(&stdin)?)?;
        eprintln!("wrote {out}");
    }
    if mode == "inputs" {
        return Ok(());
    }
    let elf: &'static [u8] = Box::leak(std::fs::read(need("elf")?)?.into_boxed_slice());
    let c = ProverClient::builder().cpu().build();
    let t = Instant::now();
    if mode == "execute" {
        let (out, rep) = c.execute(Elf::Static(elf), stdin).run().map_err(|e| anyhow!("execute: {e}"))?;
        println!(
            "EXECUTE exit={} cycles={} public=0x{} ({:.1}s)",
            rep.exit_code,
            rep.total_instruction_count(),
            hex::encode(out.as_slice()),
            t.elapsed().as_secs_f64()
        );
        // a guest that panics (a refused burn, a bad light-client step) still runs to an end: only exit code 0 is an accepted run
        ensure!(rep.exit_code == 0, "the guest exited with code {}: the run is refused", rep.exit_code);
        return Ok(());
    }
    let nonce: [u32; 4] = match arg("nonce") {
        Some(n) => {
            let w = n.split(',').map(|x| x.trim().parse::<u32>()).collect::<Result<Vec<_>, _>>()?;
            w.try_into().map_err(|_| anyhow!("--nonce takes four words"))?
        }
        None => {
            ensure!(arg("pool").is_none() && arg("load").is_none(), "a proof over a burn needs the lock's --nonce, or it opens nothing");
            [0; 4]
        }
    };
    let pk = c.setup(Elf::Static(elf)).map_err(|e| anyhow!("setup: {e}"))?;
    println!("VKEY {}", pk.verifying_key().bytes32());
    let req = c.prove(&pk, stdin).with_proof_nonce(nonce);
    let p = match mode.as_str() {
        "core" => req.core().run(),
        "compressed" => req.compressed().run(),
        "groth16" => req.groth16().run(),
        m => bail!("mode {m}"),
    }
    .map_err(|e| anyhow!("prove: {e}"))?;
    write_private(&format!("gate-{mode}.proof.json"), &serde_json::to_vec(&p)?)?;
    println!("PROVED {mode} nonce={nonce:?} public=0x{} ({:.1}s)", hex::encode(p.public_values.as_slice()), t.elapsed().as_secs_f64());
    match c.verify(&p, pk.verifying_key(), None) {
        Ok(()) => println!("VERIFIED by the SDK"),
        // the SDK checks a Groth16 proof against Succinct's key alone; one made with another key (the Praxis
        // ceremony's, swapped into the circuit directory) is checked by its own verifier, as `taxis open` does
        Err(e) if has("other-groth16-key") => println!("not checked by the SDK (another Groth16 key): {e}"),
        Err(e) => bail!("verify: {e}"),
    }
    Ok(())
}

#[test]
fn recorded_key_has_a_distinct_non_success_status() {
    use burn::preflight::SlotState;
    let status = |state| preflight_status(state, 42, B256::ZERO, Address::ZERO, B256::ZERO);
    assert_eq!(status(SlotState::Empty), ExitCode::SUCCESS);
    assert_eq!(status(SlotState::Recorded), ExitCode::from(2));
}
