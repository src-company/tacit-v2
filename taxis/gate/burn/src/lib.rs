//! What the redeemer's host reads from an execution RPC to show the Taxis gate program a burn (`taxis/DESIGN-gate.md`),
//! for a pool of either kind, and checks natively with the program's own check before anything is proven.
//!
//! A pool says which kind it is: `KIND()` is 1 (a signature by the key the burn named) or 2 (a hash key, with the lock's
//! `LOCK_VERSION()` and `HORIZON()` in its statement). A pool that has no `KIND()` (the first, flat pools) is kind 1's.
//! Everything is read at the block the proof is for, so the kind, the version and the horizon are the ones the state
//! root the program proves against holds.
use alloy_primitives::{keccak256, Address, Bytes, B256, U256};
use anyhow::{anyhow, bail, ensure, Context, Result};
use k256::schnorr::SigningKey;
use serde_json::{json, Value};
use std::str::FromStr;
use taxis_gate_core::{
    open_message, redeem_key_slot, redeem_key_v2, statement, statement_v2, Burn, BurnInput, BurnInputV2, KIND_BURN_PLAIN,
    KIND_BURN_VERSIONED,
};

/// which burn a pool opens locks with
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolKind {
    /// kind 1: a BIP-340 signature by the key the burn named
    V1,
    /// kind 2: the preimage of a hash key; the statement carries the pool's lock version and horizon
    V2 { lock_version: u16, horizon: u64 },
}

/// a JSON-RPC call; the whole response is returned, `error` or `result`
async fn rpc(url: &str, method: &str, params: Value) -> Result<Value> {
    let r: Value = reqwest::Client::new()
        .post(url)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
        .send()
        .await
        .with_context(|| format!("{method}: no answer from the execution RPC"))?
        .json()
        .await
        .with_context(|| format!("{method}: the answer is not JSON"))?;
    Ok(r)
}

/// the one-word answer of `to.sig()` at `block`, or `None` when the pool has no such function (the call reverts, or
/// answers nothing). Any other failure is an error: a node that is down or rate-limiting is not "no `KIND()`"
async fn call_word(execution: &str, to: Address, sig: &str, block: u64) -> Result<Option<U256>> {
    let data = format!("0x{}", hex::encode(&keccak256(sig.as_bytes())[..4]));
    let r = rpc(execution, "eth_call", json!([{"to": to.to_string(), "data": data}, format!("0x{block:x}")])).await?;
    if let Some(e) = r.get("error") {
        // nodes word a revert differently: geth and anvil use code 3, others name it in the message or only in the data
        let says_revert = |k: &str| e[k].as_str().unwrap_or("").to_lowercase().contains("revert");
        if e["code"].as_i64() == Some(3) || says_revert("message") || says_revert("data") {
            return Ok(None);
        }
        bail!("eth_call {sig}: {e}");
    }
    let hex = r["result"].as_str().ok_or_else(|| anyhow!("eth_call {sig}: no result: {r}"))?;
    let bytes = hex::decode(hex.trim_start_matches("0x")).with_context(|| format!("eth_call {sig}: result is not hex"))?;
    if bytes.is_empty() {
        return Ok(None);
    }
    ensure!(bytes.len() == 32, "eth_call {sig}: {} bytes, not one word", bytes.len());
    Ok(Some(U256::from_be_slice(&bytes)))
}

/// the kind of `pool` as of `block`
pub async fn pool_kind(execution: &str, pool: Address, block: u64) -> Result<PoolKind> {
    let Some(k) = call_word(execution, pool, "KIND()", block).await? else { return Ok(PoolKind::V1) };
    let kind = u32::try_from(k).ok();
    if kind == Some(KIND_BURN_PLAIN) {
        return Ok(PoolKind::V1);
    }
    if kind != Some(KIND_BURN_VERSIONED) {
        bail!("the pool is kind {k}: this program opens kinds {KIND_BURN_PLAIN} and {KIND_BURN_VERSIONED}");
    }
    let version = call_word(execution, pool, "LOCK_VERSION()", block).await?.context("a kind 2 pool has no LOCK_VERSION()")?;
    let horizon = call_word(execution, pool, "HORIZON()", block).await?.context("a kind 2 pool has no HORIZON()")?;
    Ok(PoolKind::V2 {
        lock_version: u16::try_from(version).map_err(|_| anyhow!("LOCK_VERSION() is {version}, not a u16"))?,
        horizon: u64::try_from(horizon).map_err(|_| anyhow!("HORIZON() is {horizon}, not a u64"))?,
    })
}

/// the 32 bytes of a secret as the redeemer keeps them: hex, with or without `0x`, and any trailing newline
pub fn parse_secret(secret: &str) -> Result<[u8; 32]> {
    let bytes = hex::decode(secret.trim().trim_start_matches("0x")).context("the secret is not hex")?;
    bytes.try_into().map_err(|b: Vec<u8>| anyhow!("the secret is {} bytes, not 32", b.len()))
}

/// the burn of `pool`'s lock `seed` at `block`, whose state root is `state_root`, as the redeemer shows it to the program,
/// and `S`, the statement the program will commit. `secret` is the redeemer's: for a kind 1 pool the redeem key's BIP-340
/// secret, for a kind 2 pool the secret `r` whose hash the burn named. Checked natively with the program's own check,
/// so a burn the program would refuse is refused here before anything is proven.
pub async fn read_burn(
    execution: &str,
    chain_id: u64,
    block: u64,
    state_root: B256,
    pool: Address,
    seed: B256,
    secret: &str,
) -> Result<(Burn, Vec<u8>)> {
    let kind = pool_kind(execution, pool, block).await?;
    let slot = redeem_key_slot(seed);
    let r = rpc(execution, "eth_getProof", json!([pool.to_string(), [format!("{slot:#x}")], format!("0x{block:x}")])).await?;
    let p = r.get("result").filter(|v| !v.is_null()).ok_or_else(|| anyhow!("eth_getProof: {r}"))?;
    let s = |k: &str| p[k].as_str().map(str::to_string).ok_or_else(|| anyhow!("eth_getProof: no {k}"));
    let list = |v: &Value| -> Result<Vec<Bytes>> {
        v.as_array().context("proof list")?.iter().map(|x| Ok(Bytes::from_str(x.as_str().context("proof node")?)?)).collect()
    };
    let sp = &p["storageProof"][0];
    let value = U256::from_str(sp["value"].as_str().context("slot value")?)?;
    if value.is_zero() {
        bail!("redeemKeyOf[{seed}] is empty at block {block}: no burn there yet");
    }
    let nonce = u64::from_str_radix(s("nonce")?.trim_start_matches("0x"), 16)?;
    let balance = U256::from_str(&s("balance")?)?;
    let storage_root = B256::from_str(&s("storageHash")?)?;
    let code_hash = B256::from_str(&s("codeHash")?)?;
    let (account_proof, storage_proof) = (list(&p["accountProof"])?, list(&sp["proof"])?);
    let secret = parse_secret(secret)?;

    let burn = match kind {
        PoolKind::V1 => {
            let key = SigningKey::from_bytes(&secret).map_err(|e| anyhow!("key: {e}"))?;
            let k = B256::from_slice(&key.verifying_key().to_bytes());
            ensure!(U256::from_be_bytes(k.0) == value, "the burn named {value:#x}, not this key ({k})");
            let aux: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(hex::encode(secret).as_bytes()).into();
            let sig = key
                .sign_prehash_with_aux_rand(&open_message(&statement(chain_id, pool, seed)), &aux)
                .map_err(|e| anyhow!("sign: {e}"))?;
            Burn::V1(BurnInput {
                pool,
                seed,
                nonce,
                balance,
                storage_root,
                code_hash,
                account_proof,
                storage_proof,
                redeem_key: k,
                signature: sig.to_bytes().to_vec(),
            })
        }
        PoolKind::V2 { lock_version, horizon } => {
            let k = redeem_key_v2(&statement_v2(chain_id, pool, seed, lock_version, horizon), &secret);
            ensure!(U256::from_be_bytes(k.0) == value, "the burn named {value:#x}, not the hash of this secret ({k})");
            Burn::V2(BurnInputV2 {
                pool,
                seed,
                lock_version,
                horizon,
                nonce,
                balance,
                storage_root,
                code_hash,
                account_proof,
                storage_proof,
                redeem_key: k,
                preimage: B256::from(secret),
            })
        }
    };
    // the program's own check, natively, before anything is proven
    let s = burn.check(state_root, chain_id).map_err(|e| anyhow!("the burn does not check: {e:?}"))?;
    Ok((burn, s))
}

/// the burn of a run that opens nothing (the `lc-check` build, which stops at the light client): kind 1, all zero
pub fn placeholder() -> Burn {
    Burn::V1(BurnInput {
        pool: Address::ZERO,
        seed: B256::ZERO,
        nonce: 0,
        balance: U256::ZERO,
        storage_root: B256::ZERO,
        code_hash: B256::ZERO,
        account_proof: vec![],
        storage_proof: vec![],
        redeem_key: B256::ZERO,
        signature: vec![0; 64],
    })
}

pub mod preflight;
