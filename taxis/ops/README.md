# txBTC: the commands, by role

`taxis/sol/README.md` ("The life of a lock") says what happens to a lock, step by step. This folder has one command
for each step up to the txBTC token, so that every participant can do its part from a terminal. Each script is a few
lines around `cast` (transactions and reads), `taxis-ops-maker` (the share's file), `taxis-filecheck-prove` (the
file's proof), `taxis check-share` (a checker's whole check) and `btc.mjs` (Bitcoin reads). Read a script before you
run it: each one starts with what it does.

Redeeming a lock (burning its NFT and opening the makers' files) has its own section near the end, with what of it
has been run and what has not.

## What the chain checks, and what it does not

- The gate checks a share's point and its proof of possession, the output key at listing, the Bitcoin payment
  (through the header relay) and the waits.
- **Neither contract reads a share's file or verifies its proof.** `shareChecked` stores a hash of the checked share
  and of the proof's file (`noteOf`); `proofHash` is held to nothing. What stands between a bad file and a listed
  lock is the other makers of that lock: each one fetches the file and the proof, runs `checker-check.sh` on its
  own machine (the proof, then the whole file), and only then vouches. A lock is listed when every maker vouched for
  every other. A vouch is a record of who said so, nothing more.
- So a maker that vouches without checking, or a checker that skips the file, removes the only check there is.

## What you need

| Thing | Where it comes from |
|---|---|
| `cast` | foundry |
| `node` 18 or later, `curl`, `bash`, `od`, `sha256sum` | the system |
| `taxis-ops-maker` (makers) | `cd taxis/ops/maker && cargo build --release` (copy `taxis/Cargo.lock` beside its `Cargo.toml` first, to build with the versions the main tool pins) |
| `taxis` (checkers, redeemers) | `cd taxis && cargo build --release --locked --features parallel --bin taxis` |
| `taxis-filecheck-prove` (makers) | `cd taxis/filecheck-prove && cargo build --release --locked`, with Go and `protoc` (the system's `protobuf-compiler`) on `PATH`: the Groth16 prover is built in, and without `protoc` the build stops in `sp1-prover-types`. The same two are needed to build `taxis-gate-host` (redeemers) |
| the file-check program (an ELF file) (makers) | the pinned build of `taxis/filecheck-guest` (`repro/taxis-guests.sh`). `taxis-filecheck-prove vkey <elf>` must print the draw's `CHECK_VKEY()` |
| `groth16_vk.bin` | `tools/bridge/ceremony/groth16_vk.bin` (the tools refuse any other file) |
| the ceremony's circuit files (makers) | `groth16_pk.bin` (8,781,425,781 bytes, sha256 `e1d73f59bfb73b37983f70e61993b5572ed6bc804a96588b0a48eb43269460e1`, the `pk_sha256` of `tools/bridge/ceremony/groth16_vk.bin.seal.json`), `groth16_circuit.bin` (1,545,308,789 bytes, sha256 `0e9730237d1daba6b6c068774c3bc855510bb86eb79d20003b312b9bcb95fe78`) and `groth16_vk.bin`, all three in `$HOME/.sp1/circuits/8023db1a697598a2-groth16-dev/`. The repo does not yet say where the first two are published: ask the deployer, and check both hashes |

Every script reads:

| Variable | Meaning |
|---|---|
| `ETH_RPC_URL` | your Ethereum node |
| `GATE` | the `TaxisSeatGate` address. The draw, the locks contract, the NFT, the vault, the fee token and the header relay are read from it |
| `KEY_FILE` | a file that holds the hex private key of the account that sends (mode 600; never printed). Reads need none |
| `TAXIS_VK_BIN` | the path of `groth16_vk.bin` (makers and checkers) |
| `SP1_CIRCUIT_DIR` | only if the circuit files are not in `$HOME/.sp1/circuits/8023db1a697598a2-groth16-dev` and only for this folder's check of them: the prover itself reads `$HOME/.sp1/circuits` |
| `BITCOIN_RPC` or `ESPLORA` | for the Bitcoin steps: `http://user:password@host:port` of a Bitcoin Core node (with `-txindex`), or the base address of an Esplora API |

Optional: `MAKER_TOOL`, `PROVE_TOOL`, `TAXIS_TOOL` (paths of the three tools, when they are not in their build
folders), `MAX_FEE`, `CAST_SEND_FLAGS` (extra flags for `cast send`, a gas price for instance), and for test gates
only, where the files hide nothing: `TAXIS_TOY=1` (a gate deployed with toy words: the two-word test statement, which
no gate proof opens) or `TAXIS_TEST_PARAMS=1` (a gate deployed with `sepolia/deploy-test-params.env`: the real
statement under toy parameters, which a gate proof opens; `sepolia/README.md`, section 7).

A script that sends a transaction prints `tx <hash> block <n> gas <n>`. A refusal prints the node's error and
`refused: <the contract's error name>`, and the script stops with a non-zero exit.

Use a node of your own where you can. `ask.sh`, `reserve.sh` and `vault-deposit.sh` send two transactions in a row,
and a public node behind a load balancer can answer the second one's nonce from a state before the first: the script
then stops with `nonce too low` after its first transaction landed. Run it again; it repeats the first (an `approve`)
and goes on.

`lock-state.sh <seed>` prints everything the chain holds about a lock at any time: its state, makers, notes, vouches,
output key, reservation and NFT. For a drawn lock it also shows how many shares and vouches are in,
their last allowed blocks and how many blocks remain after the reported Ethereum head. For example:

```
shares 1/2 by block 13600 (1 block left at block 13599)
vouches 0/2 by block 17200 (3601 blocks left at block 13599)
```

The transaction must land by the indicated block. Once that block is mined an unfinished window shows
as closed. A vouch window can outlast the share window; it cannot make up for a missing share.
Run `bash taxis/ops/lock-state.test.sh` from the repository root for the offline checks.

## Seat holder (once)

A holder of a seat in the seats contract opts in by naming a maker: the account that will make shares for it. The
house's account names the house's maker the same way.

| Step | Command | Needs | Prints |
|---|---|---|---|
| The maker agrees | `maker-serve.sh <holder>` | `KEY_FILE` of the maker | who the maker acts for |
| The holder names it | `holder-enlist.sh <maker>` | `KEY_FILE` of the holder | the epoch it counts from (the next) |

## Maker

Once, and again whenever its commitments run low:

| Step | Command | Needs | Prints |
|---|---|---|---|
| Register commitments | `maker-arm.sh <count> <seed dir>` | `KEY_FILE` of the maker | the commitments, and how many are registered and used |

Each commitment serves one lock. Its seed is kept in `<seed dir>/<commitment>.hex` (mode 600) until the maker is drawn
for a lock, and `maker-make.sh` deletes it as soon as the share's file is made. **A seed is as secret as the share's
key**: once the file is published, the seed alone is enough to work out the share's scalar. So:

- keep `<seed dir>` on a disk only you read, encrypted or memory-backed, and **never in a backup, a snapshot or a
  synced folder**: a copy that outlives the lock's making is a copy of the key;
- arm a few commitments at a time, on the machine that will make the files;
- a maker drawn for a lock whose seed it lost cannot make the share, and its holder is benched. That is the cheaper
  loss: do not keep copies to avoid it.

`maker-send.sh` refuses to send a share while the seed file it was made from still exists. Commitments count from the
next epoch.

For each lock it is drawn for (watch the draw's `Drawn` events, or run `lock-state.sh <seed>`), within `SHARE_BLOCKS`
(3,600 blocks, about 12 hours) of the draw:

| Step | Command | Needs | Prints |
|---|---|---|---|
| 1. Make the file | `maker-make.sh <seed> <seed dir> <out dir>` | `KEY_FILE`, `TAXIS_VK_BIN`; the machine below; 31.5 GB of disk in `<out dir>` | the share's point, the file's size and sha256 |
| 2. Prove the claim | `maker-prove.sh <out dir> <elf>` | `TAXIS_VK_BIN`, the circuit files; the machine below | `proof.bin`'s sha256; refuses if the program's key is not the draw's `CHECK_VKEY`, or if the circuit folder is not the ceremony's |
| 3. Check your own share (optional) | `checker-check.sh <seed> <your slot> <out dir>` | as a checker, below | the note your share will have; sends nothing |
| 4. Publish | put `share.lock`, `checked.bin` and `proof.bin` under one web address | a host that serves large files | (nothing: any static host) |
| 5. Send the share | `maker-send.sh <seed> <out dir> <uri>` | `KEY_FILE` | the slot and the note on chain |

`<out dir>` then holds:

- `share.lock` (31,440,932,032 bytes, 29.3 GiB): the share's file. **Keep it and keep it published for as long as the
  lock holds a coin**: whoever redeems the lock must fetch every maker's file, and the lock cannot be opened without
  each one.
- `checked.bin` (1,041 bytes): what `shareChecked` takes.
- `proof.bin` (512 bytes): the proof of the file's claim, the one kind makers exchange (a Groth16 proof under the
  ceremony's sealed key). Its sha256 goes on chain; the proof itself does not.
- `job.bin`: the prover's input. It holds the share's scalar and its seed: `maker-prove.sh` deletes it once the proof
  is made (and keeps it if the proof fails, for another try: delete it yourself if you give up). Until then keep it
  on a machine you control, and never publish it. The same goes for anything else the prover writes while it runs:
  the proofs underneath `proof.bin` do not hide the scalar. `maker-prove.sh` points the prover's temporary files at
  a private folder (`<out dir>/.prover-tmp`, or `PROVER_TMPDIR`) and removes it however the run ends. An earlier
  version of the tool wrote one of those as `proof.json`: never publish such a file, and no checker takes it.
- `seed.path`: where the seed file was (a path, not a secret), so that `maker-send.sh` can check it is gone.

The address (`uri`) is this folder's convention, not the contract's: the contract stores any string. Here it is a
base address, and the three files are found at `<uri>/share.lock`, `<uri>/checked.bin` and `<uri>/proof.bin`.
A host that cannot serve a file of that size can hold it in pieces: put a list at `<uri>/parts.txt`, a line a piece,
`<file> <place, from 0> <bytes> <sha256> <web address>`, for all three files. `checker-fetch.sh` reads the list first,
fetches the pieces, compares each with the list and joins them; `checker-check.sh` then checks the files as always.

### What a maker's machine needs

Measured on 27 Dec 2026 at a lock's real size (the run's `RESULTS.md`, sections 7 and 9.4). None of these is an
estimate.

| Stage | Peak memory | Wall time | Measured on |
|---|---|---|---|
| `maker-make.sh` | 89.8 GB (85.6 GiB) | 1 h 47 min: 16 min encoding the lock's statement, 46 min writing the file, 44 min reading it back | 128 threads, about 49 busy, shared with other jobs |
| `maker-make.sh`, two makers at once on one machine | 89.5 GB each | 2 h 43 min each: 14 min encoding, 86 min writing, 64 min reading back | 128 cores (255 threads), about 51 busy for each |
| `maker-prove.sh` (the 512-byte kind) | 111.4 GB (106.2 GiB) | 56 min | 128 threads at a load of about 200, under a debugger |
| the same, two makers at once on one machine | 116.5 GB and 110.1 GB | 1 h 20 min each | 128 cores (255 threads) |
| the same on a small machine | 104.5 GB | 1 h 29 min | 44 threads |

- Memory: plan for a machine with 128 GB; the highest peak measured is 116.5 GB. The make stage's memory is the
  lock's statement and its working form, not the file: the file is written as it is made, so a smaller file would not
  need less.
- Two makers on one machine gain nothing in time: two makes at once took as long as two in a row, and two proofs at
  once need about 227 GB.
- The prover's threads need a larger stack than SP1 gives them. With SP1's 2 MiB a proof at a lock's real size died
  twice, after 42 minutes and after 7, with SIGSEGV and no message: a worker thread ran out of stack inside SP1's core
  prover. How deep a thread goes depends on scheduling, so the same job may also pass. Two tools start that prover and
  must be built from a commit whose `main` sets the stack itself (the first lines of `main` say so; 256 MiB a thread,
  address space and not memory): **`taxis-filecheck-prove` for a maker, `taxis-gate-host` for a redeemer**. To see
  that a build has it: while `<tool> vkey ...` runs, `grep -c 'Size: *262144 kB' /proc/<pid>/smaps` counts its
  256 MiB stacks (about two for each core); a build without it has none. `maker-prove.sh` also sets
  `RUST_MIN_STACK=268435456` for a tool built before that commit, and whoever runs such a tool by hand must set it too.
  `taxis`, `taxis-ops-maker` and the scripts start no SP1 prover.
- Disk: 31.5 GB for the file, 10.4 GB for the circuit files, and room for the prover's temporary folder.
- Do the two stages one after the other on one machine, never at once.
- **The share must reach the gate within `SHARE_BLOCKS` of the draw, or the lock is dead** (`TooLate`; anyone can then
  `drop` it and the asker has the deposit back). Making and proving take 3 to 5 hours of the 12. If you prove on one
  machine and sign on another, script the hand-over of `checked.bin` and `proof.bin` (1.5 kB together) so that no
  person and no session has to be there when the proof ends: on 27 Dec 2026 a rehearsal lock on Sepolia was lost
  exactly so, with both files and both proofs made and nobody to carry them across.

After sending, the maker's work for the lock is the checker's (below) for every other maker's share. Its pay is
claimed with `cast send $DRAW 'claim(bytes32,uint256)' <seed> <slot>` (anyone may send it; it pays the slot's holder).

## Checker (each maker, for every other maker's share)

Within `LIST_BLOCKS` (14,400 blocks, about 48 hours) of the draw:

| Step | Command | Needs | Prints |
|---|---|---|---|
| 1. Fetch | `checker-fetch.sh <seed> <slot> <dir>` | 31.5 GB of disk | the address the share named, and the three files' sizes |
| 2. Check, then vouch | `checker-check.sh <seed> <slot> <dir> [send]` | `TAXIS_VK_BIN`; the machine below; `KEY_FILE` to send | `ok: ...`, then the vouch (sent only with the word `send`) |

`checker-check.sh` reads the lock's values from the chain and runs one command, `taxis check-share`, which does the
whole check and prints the three arguments of `vouch` only when all of it passed:

1. the proof is a 512-byte Groth16 proof (no other kind is taken) and verifies under the sealed key for the draw's
   `CHECK_VKEY` and for exactly the public values cut from `checked.bin`;
2. the lock's statement, encoded on the checker's machine, gives the gate's own `header(seed)` word for word;
3. the whole file passes `check_share` against those values, the lock's beacon and that maker's commitment.

The note it prints is made of the bytes it checked; the script holds it to the chain's note for that slot, and the
draw refuses a vouch whose note is not the chain's (`BadVouch`). Any `FAIL` stops the script and nothing is sent.

Keep the three files: a vouch says that you do.

### What a checker's machine needs

`taxis check-share` encodes the same statement the maker's tool does and holds the same working form, so plan for the
maker's machine: 128 GB of memory and 31.5 GB of disk for the file. Measured on 27 Dec 2026 at a lock's real size
(the run's `RESULTS.md`, section 7.1):

| Stage | Peak memory | Wall time | Measured on |
|---|---|---|---|
| `checker-check.sh` (`taxis check-share`) | 88.4 GB (84.3 GiB) | 48 min: 13 min encoding the lock's statement, 35 min for the proof and the whole file | 128 threads, about 53 busy, shared with other jobs |

The proof alone verifies in a fraction of a second, but the command encodes the statement first (13 to 30 minutes
at real size, on one core), so a bad proof is only refused after that. A toy lock's check: 15 s, 37 MB.

## Asker

| Step | Command | Needs | Prints |
|---|---|---|---|
| 1. Ask | `ask.sh` | `KEY_FILE`; 25 TAC (the deposit; `askDeposit()`) | the epoch and place, and the block the lock is drawn from |
| 2. Wait | `lock-state.sh <seed>` | the seed, from `draw.sh` or the `Drawn` event | the lock's state: wait for `listed` |
| 3. Reserve | `reserve.sh <output key> <sats>` | `KEY_FILE`; the fee in TAC (`minFee()` at least: 10 at first) | the reservation as the chain holds it |
| 4. See what to pay | `pay-info.sh <output key> <bc\|tb\|bcrt>` | (reads only) | the address, the exact satoshis, the OP_RETURN script |
| 5. Pay | `pay-bitcoind.sh <output key> <bc\|tb\|bcrt>` | `BITCOIN_CLI`: a Bitcoin Core wallet; optional `CHANGE_ADDRESS` and `FEE_RATE` (sat/vB, for a wallet with no fee estimate) | the txid |

- **Always name the size.** `<sats>` is one of 100000000, 10000000, 1000000, 100000 or 10000. The word `largest` in
  its place sends the call that names no size, which reserves 1 BTC. A reservation is made once and never changed.
- Only the asker can reserve (`NotAsker` for anyone else).
- Pay once, the exact amount, in one transaction that carries both outputs. A payment of another amount is refused
  at the showing (`WrongAmount`) and issues nothing; its coin stays in the lock for whoever redeems it.
- Pay only once the reservation is in a finalized Ethereum block and `pay-info.sh` shows your account and size.
- With another wallet: build one transaction with an output of exactly `sats` to `address` and a zero-value output
  whose script is `opreturn`, both as `pay-info.sh` prints them.

## Anyone

These steps are open to every account; someone has to send each one.

| Step | Command | When | Prints |
|---|---|---|---|
| Keep the randomness | `keep.sh` | in the epoch after an asking, from block 65 of the epoch to its end | the randomness kept |
| Draw | `draw.sh` | after `keep.sh`, once for each lock asked for | the seed, the makers and their slots, the deadlines |
| List | `list.sh <seed>` | once every share and every vouch is in | the output key |
| Feed the header relay | `relay-feed.sh [loop]` | always: a relay that gains no block for 3 hours starts a quarantine of 7,200 blocks | the heights sent |
| Show the payment | `show.sh <output key> <txid>` | 6 Bitcoin blocks on the payment's block, the sixth on the relay for 300 Ethereum blocks (`TooSoon` before) | the payment id |
| Issue | `finalize.sh <payment id>` | 6 hours after the showing, with 12 blocks on the payment's block (`TooSoon`, `Shallow` before) | the NFT's id and owner |

`keep.sh` must run inside the epoch: with no randomness kept by the epoch's end, its locks are not drawn and the
deposits go back (`cast send $DRAW 'reclaim(uint256,uint256)' <epoch> <place>`).

`keep` takes a block's header, and the draw refuses one that does not hash to that block's hash (`BadHeader`). A fork
that adds fields to the header breaks every tool that does not know them yet: on Sepolia on 27 Dec 2026
`cast block --raw` of foundry 1.5.1 left out the two fields its newest fork added (`blockAccessListHash` and
`slotNumber`, in that order after `requestsHash`), and its header hashed to something else. So `keep.sh` hashes
what it is about to send and sends only a header whose hash is the block's: `cast`'s, or else the one `header.mjs`
encodes from the node's JSON. The contract reads the randomness as the header's fourteenth field, wherever the header
ends, and took the longer header as it was. Before Ethereum's next fork: run `keep.sh` once on a network that has the
fork (it costs one transaction), and if it stops with "no encoding ... hashes to the block's hash", add the new
field to `header.mjs`. An epoch is 800 blocks, and the randomness can only be kept inside it.

## Vault and the ERC-20

| Step | Command | Needs | Prints |
|---|---|---|---|
| NFT to units | `vault-deposit.sh <nft id>` | `KEY_FILE` of the NFT's owner | the class, the units held, the ERC-20's address |
| Units to ERC-20 | `vault-wrap.sh <units>` | `KEY_FILE` | the ERC-20's balance |
| ERC-20 to units | `vault-unwrap.sh <amount>` | `KEY_FILE` | both balances |
| Units to an NFT | `vault-withdraw.sh <nft id>` | `KEY_FILE`; as many units as that NFT's lock has satoshis | the NFT's owner |

One unit is one satoshi. Any NFT in the vault can be taken by anyone who holds enough units: check the lock behind
the one you take (`lock-state.sh`, and its payment on Bitcoin).

## The tools underneath

- `maker/` builds `taxis-ops-maker`: `commit`, `make`, `check`, `output-key`, `words`. It calls the library's own
  `make_checked` and `vouch` (`taxis/src/checked.rs`) and adds no logic of its own. The `taxis` tool has no command
  that makes a share for the seat gate, so without this a maker could not make one. It takes the two levels
  `taxis check-share` takes (112 and 100). Checking a share is `taxis check-share`, in the main tool; the kit's
  `check` is only for a test gate under `TAXIS_TEST_PARAMS=1`, whose parameters `taxis check-share` does not take.
- `btc.mjs`: `tip`, `hash`, `headers`, `address`, `proof`. It recomputes the txid, the merkle root and the header
  chain from the raw bytes it is given before it prints anything.
- `header.mjs <rpc> <block>`: an Ethereum block header encoded from the node's JSON, for `keep.sh`. It hashes
  nothing: `keep.sh` keeps only an encoding whose hash is the block's.
- `lib.sh`: shared by the scripts (reads, sending, error names).

## Rehearsals

- `local/`: both chains on one machine. `up.sh` starts `bitcoind -regtest`, deploys the header relay and the seat
  gate (the repo's deploy script, test-chain mode) on an anvil fork of Ethereum mainnet; `tick.sh <n>` moves both
  clocks together. `RESULTS.md` of the run says what was done with it and what differs from mainnet.
- `sepolia/`: Sepolia and Bitcoin's signet. Its own README says what is deployed there. `sepolia/redeem-test.sh`
  runs one lock there from the gate's deploy to the lock's coin spent, unattended (its README, section 7).

## Redeemer

Whoever owns a lock's NFT can burn it and take the coin on Bitcoin. If the NFT is in the vault, take it out first
(`vault-withdraw.sh <nft id>`). The burn cannot be undone.

### Check the maker files before burning (mainnet)

Use a trusted Ethereum mainnet node (`ETH_RPC_URL`), Foundry `cast`, Python 3 and a trusted release build
at `taxis/target/release/taxis`. From this directory run `python3 -B preburn.py NFT_ID DIRECTORY` with a
decimal lock NFT id. The checker reads the finalized NFT record and reports its seed and maker count.
With an empty directory it stops with a list of missing files. Obtain the files in step 0 **before burning**,
using one numbered directory per slot starting at zero, e.g. `DIRECTORY/0/{checked.bin,proof.bin,share.lock}`.
Treat maker URLs as untrusted. The checker never follows them. Keep the directory private and unchanged.
Allow about 31.5 GB per maker. Use the `--features parallel` build in the tools table. On the measured
128-thread machine one check took 48 minutes and peaked at 88.4 GB of memory. Slots run sequentially,
so budget roughly 96 minutes for two makers or 144 minutes for three on similar hardware, plus downloads.
Actual times vary.

Run the same command again. It first compares every gate point and each small file pair against its on-chain
note. These checks alone cannot verify the large files. It then runs the production `taxis check-share` for every slot,
requiring the exact seed, slot and nonzero on-chain note for each. Any failure or interruption leaves the set
unverified. Keep the verified copies for steps 6 and 7 instead of fetching them again. Recheck after any change.
The script checks file metadata for changes during the run, assuming a trusted local filesystem and RPC.
It uses the deployment in `DEPLOYMENTS.md` and reports a historical block, even if ownership changes later.
It never signs, writes a secret, or authorizes a burn. Success only covers maker files. It cannot establish
key deletion, current ownership or maturity, node history availability, future proof generation, opening or payout.
The existing burn command does not enforce this check.

Offline harness: `python3 -B test_preburn.py` (mock chain and checker, real ABI round trip if cast is installed).

### Redemption steps

| Step | Command | Needs | Prints |
|---|---|---|---|
| 0. Fetch and verify every maker's files before burning | `checker-fetch.sh <seed> <slot> <dir>` per slot, then on mainnet `python3 -B preburn.py NFT_ID DIRECTORY` as above | 31.5 GB per maker and a checker machine | Keep every verified copy. Stop on any missing or failed check. |
| 1. Burn, naming a key (only after step 0 and the node checks below) | `redeem-commit.sh <nft id> <secret file> [send]` | `KEY_FILE` of the NFT's owner | the key; with `send`, the transaction, then the key as the gate holds it |
| 2. Wait | (nothing) | the burn's block finalized on Ethereum (about 13 minutes) | |
| 3. Gather the proof's inputs | `taxis-gate-host inputs --consensus-rpc <url> --execution-rpc <url> --pool $GATE --seed <seed> --key <secret file> --save <file>` | a beacon node and an execution node | a file that holds all the program reads but the secret |
| 4. Prove the burn | `taxis-gate-host groth16 --elf <gate program> --load <file> --key <secret file> --nonce <w0,w1,w2,w3>` | the gate program's pinned build, the circuit files, a large machine | the proof and its public values |
| 5. Locate the copies retained in step 0 | Use the same numbered directories | All slots unchanged | Three files per maker |
| 6. Write each share's record | `open-prep.sh <seed> <slot> <dir>/checked.bin <dir>/share.lock` | (reads only) | `<dir>/share.lock.share`, refused if the share is not the slot's |
| 7. Open | `taxis open --output-key <outputKeyOf(seed)> --vk-bin $TAXIS_VK_BIN <export> <proof> <dir0>/share.lock <dir1>/share.lock ...` | every maker's file | `<dir0>/share.lock.key`: the lock's private key (mode 600) |
| 8. Spend | import `tr(<that key>)` into a Bitcoin wallet, then `spend-bitcoind.sh <wallet> <destination>` | `BITCOIN_CLI` | the txid |

- `<secret file>` holds the 32 bytes the key is made of. `redeem-commit.sh` makes it (mode 600) and never prints it.
  **Back it up before you send**: after the burn, only its holder can make the proof that opens the lock.
- The lock's key in step 7 is the internal key: the coin is at the taproot output of that key with no script tree. A
  wallet that takes a `tr(<key>)` descriptor applies the tweak itself (`sepolia/signet-wallet.sh` with `KIND=tr` does
  the import on a test network without printing the key).
- Steps 3 and 4 are the gate's own tool (`taxis/README.md`, "Opening a lock"; `taxis/gate/host`). They need a burn on a
  chain the program's light client follows, so a local fork cannot run them.
- Step 3 needs a beacon node that still serves the light-client updates of every sync-committee period since the
  program's pinned anchor, and not every public node keeps them. On Sepolia on 27 Dec 2026, with an anchor 21 days and
  19 periods old: the Lodestar team's public Sepolia node and Nimbus's `unstable.sepolia.beacon-api.nimbus.team`
  served them all, and the walk passed against each ("anchor slot ... -> finalized slot ... with 20 handoffs");
  `ethereum-sepolia-beacon-api.publicnode.com` gave an empty answer for the anchor's period and the six after it, and
  the tool stopped with `finality update: invalid sync committee period`, which says nothing of the cause. To test a
  node before a burn: `curl '<node>/eth/v1/beacon/light_client/updates?start_period=<the anchor's slot / 8192>&count=1'`
  must give an update, and `taxis-gate-host inputs --elf <gate program> --consensus-rpc <node> --execution-rpc <node>`
  (no lock named) must print the "anchor slot" line. The older the anchor, the fewer nodes can serve it: test before
  burning, and keep the file step 3 saves (it holds everything the proof reads, and needs no node again).

- One public node is not enough to count on: three hours after the test above, Nimbus's node presented a certificate
  that did not verify, and only the Lodestar team's was left. A redeemer should have a beacon node of its own, or two
  public ones tested that day.
- The machine for steps 4 and 7 has not been measured. Step 4 runs SP1's prover with its default workers; a smaller
  walk peaked at 118 GB (`taxis/DESIGN-gate.md`). Step 7, by the code: `taxis open` holds one maker's whole file in
  memory as points (about 94 GB for a 31 GB file) beside the statement's working form (about 88 GB, the form
  `taxis check-share` holds), one file after the other, so about 180 GB; the tool's own header says "hundreds of GB".
  Plan for 256 GB until someone measures it, and for 31.5 GB of disk for each maker's file.

What of this has been run (28 Dec 2026): steps 1, 6 and 8 on local chains (a burn on the fork, the record written and
refused for a wrong slot, a coin spent on regtest from a `tr()` wallet of a test key), and the walk of step 3 without
a lock on Sepolia. Steps 3 (for a real burn), 4 and 7 have not been run on a seat-gate lock: the Sepolia and signet
rehearsal of 27 Dec ended before them, when its lock missed the share deadline (`sepolia/README.md`, section 6).

## Not here

- Watching for events. The scripts read the state when they are run; nothing here waits for a draw or a listing.
- Hosting the files. Each maker needs a web host that serves a file of about 30 GiB, or its pieces and a `parts.txt`,
  for as long as the lock lives.
- `drop`, `settle`, `claim`, `reclaim`, `expire`, `expose`, `disarm`: one `cast send` each, as the contracts' comments
  describe them.
