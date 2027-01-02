# Tacit V2

Tacit V2 is a shielded pool on Ethereum (`ShieldedPoolV2`), a bridge between that pool and Bitcoin (`BridgeGate`), and txBTC, the pool's Bitcoin asset.
Every spend of the pool proves one relation, and the pool's one verifier, `DualMode`, checks two proofs of it: a Groth16 proof on BLS12-381 and a hash-based FRI proof.
The bridge takes a statement only if two proof systems accept it: SP1, wrapped in a Groth16 proof on BLS12-381, and Ziren, whose proofs are hash-based.
Hash-based proofs do not rest on the problems a quantum computer is known to break.
txBTC stands for Bitcoin paid into lethes. A lethe is a lock with a forgotten key: its key is made as shares by several makers, each share is encrypted to the lock's statement and then destroyed.
This repository also holds Starfish, the second version of TacitBlocks, Tacit's rollup design, which is live on Ethereum mainnet, and the Tide Pool, which applies that design to liquidity.

Tacit V2 launches as a public production alpha with real funds, observed in the open, on the way to beta; the alpha is under independent review by two teams, JadeWard and ShredSec.

This file is the map: what each folder is, what checks it on chain, how to build and test it, and where its pinned values are.
[`TESTING.md`](TESTING.md) records the rehearsals run in the open ahead of the alpha: the deployment, a round trip through the bridge, and a full-size txBTC lethe on Sepolia and signet.
[`DEPLOYMENTS.md`](DEPLOYMENTS.md) lists the alpha's contract addresses on Ethereum mainnet.
[`SOURCES.md`](SOURCES.md) says which repository and commit every file was taken from.

## The map

The pool, the bridge and txBTC are at the paths their own scripts, tests and documents use. Starfish and the Tide Pool each have a folder.

| Folder | What it is | Checked on chain by | Status |
|---|---|---|---|
| [`contracts/poolv2/`](contracts/poolv2) | The pool (`ShieldedPoolV2`) and its verifier (`DualMode`). The bridge (`BridgeGate`, `BridgeDualVerifier`, `GateAncestry`) and the Bitcoin header chain it reads (`BitcoinHeaderRelay`). `SwapEscrow`, the routers, the deposit boxes and the txBTC adapter. The proof-stream verifiers under `vendor/`. Deploy scripts, tests and notes. | This is the on-chain side. `DualMode` checks each spend with `TransactVerifier` (Groth16 on BLS12-381) and with the garnish v2 verifier (FRI). A slow spend is a branch to a batch published through the zk shrink stream (`ZirenBlockVerifier`). `BridgeDualVerifier` takes a bridge statement only if `BridgeSP1Verifier` accepts it and a settled batch of Ziren proofs holds it. | alpha, deploying |
| [`dapp/circuits/pool-v2/`](dapp/circuits/pool-v2) | The spend relation: `transact.circom`, `PoolV2Transact(32, 2, 2)`, Poseidon2 over the BLS12-381 scalar field. | `TransactVerifier`, generated from the sealed phase-2 ceremony key. | alpha, deploying |
| [`contracts/sp1/pool-s/`](contracts/sp1/pool-s) | The bridge's two guest programs for SP1 (`relay`, `mint`), their shared crate `cxfer-core`, and the pinned ELFs. | `BridgeSP1Verifier`, by the program keys `RELAY_VKEY` and `MINT_VKEY` that `BridgeGate` holds. | alpha, deploying |
| [`contracts/ziren/pool-s/`](contracts/ziren/pool-s) | The same two guests built for Ziren, and the batch guest, which checks 1 to 256 of their proofs and commits one id for the set. | `ZkShrinkStreamBatch` (`contracts/poolv2/vendor/bridge-gen2`), through `BridgeDualVerifier`, by each guest's Ziren program key. | alpha, deploying |
| [`taxis/`](taxis) | txBTC. `taxis/sol` and `taxis/vault`: the contracts (`TaxisSeatGate`, `TaxisSeatDraw`, `TaxisLocks`, `TaxisVault` and the rest). `taxis/src`: the Taxis lock, the witness encryption a share is encrypted with. `taxis/gate`: the gate program, whose proof opens a lethe. `taxis/filecheck-*`: the program a maker proves its share's file with. | No contract checks a proof here. `TaxisLocks` checks a Bitcoin payment against `BitcoinHeaderRelay`. A lethe is listed once each of its makers has vouched on chain for every other maker's file; the makers check the files off chain (`taxis check-share`). | alpha, deploying |
| [`dapp/pool-v2/`](dapp/pool-v2) | The wallet's pool code: keys, notes, memos, scanning, proving, exits. | Not on chain. | alpha |
| [`tools/`](tools), [`worker/src/pool-v2-relay.js`](worker/src/pool-v2-relay.js), [`fulfiller/pool-v2-relay.mjs`](fulfiller/pool-v2-relay.mjs) | Generators and checks for the pool (`tools/pool-v2`). The bridge verifier's generator and its ceremony inputs (`tools/bridge`). The measuring and proving scripts of the bridge's Ziren side (`tools/bridge-gen2`). The program for whoever feeds the bridge gate (`tools/bridge-operator`). Gas tables (`tools/fork-gas`). The relayer, which sends a spend for a wallet and pays its gas. | Not on chain. | alpha |
| [`tests/`](tests) | The JavaScript suites of the wallet, the relayer and the tools. | Not on chain. | alpha |
| [`repro/`](repro) | Recipes that rebuild the pinned binaries and compare them with the pins. `repro/REPRODUCE.md` gives the state of each. | Not on chain. | alpha |
| [`AUDIT-SCOPE.md`](AUDIT-SCOPE.md), [`SPEC.md`](SPEC.md) | The scope document of the pool, the bridge and txBTC: every contract, guest program and pin, the deploy path, what is trusted, and what was run. The protocol specification. | | |
| [`starfish/`](starfish) | Starfish: the chain contract `TacitBlocksV2`, its two block verifiers, the seats contract `TacitSeatsV2`, the boxes, zaps and routers, the block and spend programs, the wallet core, the docs, and JadeWard's review. | `TacitBlocksV2.land`: every block verifier that has not been dropped must accept a block. Two at deployment: `ZirenBlockVerifier` (the hash-based leg) and `SP1BlockVerifier`. | Deployed on Ethereum mainnet: `TacitBlocksV2` at `0x000000000000001a8f86d612db457d7c0252a282`, block 26,645,808, 2026-12-16. |
| [`tidepool/`](tidepool) | The Tide Pool: the chain contract `TidePool`, its zaps, wrappers and boxes, as deployed. | `TidePool.land`: the deployed block verifiers that check Starfish's blocks check its blocks. | Deployed on Ethereum mainnet: `TidePool` at `0x0000000042f1E6B752c846853c337fA0d767004D`, block 26,692,548, 2026-12-23. |
| [`TESTING.md`](TESTING.md) | The rehearsals ahead of the alpha, with their receipts' figures. | | |
| [`whitepaper/`](whitepaper) | The paper. | | |

## The pool, the bridge and txBTC

[`AUDIT-SCOPE.md`](AUDIT-SCOPE.md) is the place to start. It says of this tree: "No contract in V2 has an owner, an upgrade path or a setter".

**The pool.** `ShieldedPoolV2` keeps one Poseidon2 note tree of depth 32 and one nullifier set. ETH is listed at deployment, txBTC when the deployment names its gate, and anyone lists any other plain ERC-20 with `register`.
The first byte of a proof names how the spend is proven. Fast (`0x00`) is the Groth16 proof and the FRI proof of the same statement, both checked on chain.
Slow (`0x01`) is a Merkle branch to a batch of statements published in `DualMode` under a Ziren proof, followed by the spend's own Groth16 proof.
If the BLS12-381 verifier stops accepting the real proof kept at deployment, as after a fork that removed or repriced its precompiles, anyone can show it (`tripDead`). From then on the hash-based proof alone is taken (`0x02`, or a slow branch alone).

**The bridge.** `BridgeGate` holds in escrow what leaves for Bitcoin (`crossOut`) and releases it into the pool against a proof that notes were burned on the Bitcoin side (`bridgeMint`). It takes every asset the pool lists.
Its waiting periods rest on `BitcoinHeaderRelay`, a header chain that anyone can feed and that checks headers as Bitcoin does.
A bridge statement is the output of the relay guest or of the mint guest. `BridgeDualVerifier` needs both legs: the SP1 proof under `BridgeSP1Verifier`, and the same statement inside a batch of Ziren proofs settled through `ZkShrinkStreamBatch`.

**txBTC.** A lethe is a Bitcoin taproot output whose key is the sum of its makers' shares. The key is made once, when the lethe is made.
The makers of a lethe are the maker of the house (`house` of Starfish's `TacitSeatsV2`) and one to five makers drawn from that contract's staked seats. Each maker encrypts its share to the lethe's statement with a Taxis lock and is to destroy it.
The coin can move before a burn only if every maker of the lethe kept its share, so one maker that destroyed its share is enough.
After a lethe's NFT is burned, one proof of the gate program opens every share, for the key the burn recorded.
[`taxis/sol/README.md`](taxis/sol/README.md) has the life of a lock step by step, and its section "What is trusted" says what a holder relies on.

## Build and test

The pool, the bridge, txBTC and Starfish build with Foundry 1.5.1, solc 0.8.39 and EVM version Prague.

### The pool, the bridge and txBTC

Start at the repository root. The first run fetches the two [pinned submodules](SOURCES.md) and solc unless they are already cached.
Leave `MAINNET_RPC_URL`, `SEPOLIA_RPC_URL`, `FORK_GAS_EXPORT`, `WALLET_FORK_OUT` and `BRIDGE_GEN2_EXPORT` unset for the local run.

```sh
git submodule update --init contracts/poolv2/lib/forge-std contracts/poolv2/lib/solady &&
(cd taxis/sol && forge test) &&
(cd contracts/poolv2 && forge build && forge test)
```

#### Local test checklist

- [ ] After both builds, check that the Taxis integration tests actually ran.

```sh
(cd contracts/poolv2 && forge test --match-path 'test/Taxis*.t.sol')
```

If whole suites skip in `setUp()`, rebuild Taxis to refresh `taxis/sol/out/`. If the deployment test cannot find `ZkStatementStage.json`, run the full Pool build above.
A filtered test run alone can miss contracts loaded from disk. The [seat lifecycle tests](contracts/poolv2/test/TaxisWeLifecycle.t.sol) stub the header relay and proof check, so they cannot confirm a live Bitcoin redemption.

- [ ] Run the standalone JavaScript checks (tested with Node.js 25.2.1, no npm install).

```sh
node tests/pool-v2-artifacts.test.mjs &&
node tests/pool-v2-verifier-gas.test.mjs &&
node tests/taxis-pool-checks.test.mjs &&
node tests/pool-v2-poseidon2.test.mjs
```

Expect five artifact checks, two verifier files, four Taxis checks and 144 JavaScript vectors.
Without the circuit builds, Poseidon2 skips `perm3` and `perm4` and reports zero circuit vectors even on success.

#### Offline wallet audit

The [wallet audit tests](tests/wallet-audit/) use the web modules and vendor bundles checked into `dapp/`.
From the repository root, run each file in a separate process (tested with Node.js 25.2.1 and Git). No npm install or Classic checkout is needed.

```sh
(
  for suite in tests/wallet-audit/*.test.mjs; do
    echo "$suite"
    node "$suite" || exit 1
  done
)
```

The loop stops on the first failure. On a clean public clone, expect 12 suites to pass (134 cases from the shared harness and 15 from `node:test`).
[The historical comparison](tests/wallet-audit/main-vs-audit.test.mjs) prints a skip and exits successfully when either referenced commit is unavailable. Count that separately.

The [harness](tests/wallet-audit/harness.mjs) simulates the chain, prover and relayer. These checks require no wallet credentials and do not establish live settlement.
The glob excludes `live-sepolia.mjs`.

#### Swap wallet checks

From a clean checkout with Node.js 20 or newer, run:

```sh
node tools/pool-v2/test-swap-wallet.mjs
node tools/pool-v2/test-swap-wallet.mjs --offline  # replay with the populated cache
```

The first command downloads missing inputs from [Tacit Classic](https://github.com/z0r0z/tacit/tree/1483cf6987e2731e52866541eac57065f75690a9).
The [manifest](tools/pool-v2/swap-wallet-inputs.json) pins eight JavaScript files and two public deployment fixtures.
The runner checks SHA-256 on every use, stages a temporary copy and leaves the checkout untouched.
The cache is `$XDG_CACHE_HOME/tacit-swap-wallet` (default `~/.cache/tacit-swap-wallet`).
Offline mode refuses missing files. For a digest mismatch, inspect the named cache entry before removing it and retrying online.

Expect 32 checks from `pool-v2-wallet` and 32 cases from `exit-data`, including swap escrow and router checks.
These are component tests with fixtures. They require no wallet or live chains and do not demonstrate a settled cross-chain swap or run the full wallet audit.

#### Rust

Use a current stable Rust toolchain for the [Rust tests](AUDIT-SCOPE.md#building). Some locked dependencies require Rust 2024 edition support. Cargo downloads missing dependencies on the first run.

```sh
(cd taxis && cargo test --locked) &&
(cd taxis/gate/core && cargo test --locked) &&
(cd taxis/gate/burn && cargo test --locked) &&
(cd contracts/sp1/pool-s/cxfer-core && cargo test --locked) &&
(cd contracts/poolv2/ziren-fri72/core && cargo test --locked)
```

### Starfish

From [`starfish/docs/REPRODUCE.md`](starfish/docs/REPRODUCE.md), run from the folder `starfish/`:

```sh
foundryup --install v1.5.1
rustup toolchain install 1.100.1 --profile minimal
contracts/starfish/programs/install-forge-deps.sh          # forge-std v1.16.1, solady v0.1.26, pinned commits, into contracts/lib

(cd contracts/starfish && forge build)
(cd contracts/starfish && forge test)
(cd contracts/starfish && FOUNDRY_TEST=fv/adversarial forge test)
(cd contracts/starfish/block && cargo +1.100.1 test --locked)
(cd contracts/starfish/spend && cargo +1.100.1 test --locked --release)
contracts/starfish/script/verify-pins.sh                   # compiled code against programs/pins.json; add a mainnet RPC URL to check deployed code
```

### Tide Pool

`tidepool/` holds sources and no build files. [`tidepool/VERIFIED.md`](tidepool/VERIFIED.md) gives the compiler version and settings of each deployed contract, and the address whose code a build is compared with.

## Pinned values

Each program that a contract or a maker checks is pinned by a key or a hash. Each pin has a file and a way to check it again.

| Pin | Where | How to check it again |
|---|---|---|
| The bridge's SP1 guests: ELF hashes, program keys, source trees | `contracts/sp1/pool-s/elf-vkey-pin.json` | `bash tools/bridge/check-guest-pins.sh` (needs python3 and git); `repro/sp1-guests.sh` rebuilds the ELFs |
| The bridge's Ziren guests (relay, mint, batch): ELF hashes and program keys | `contracts/poolv2/test/fixtures/bridge-gen2/guests.json` | the same script; `repro/ziren-guests-e4e7f03c.sh` rebuilds the ELFs |
| `BridgeSP1Verifier`: the contract against the ceremony key, and its runtime code hash | `tools/bridge/ceremony/`, `contracts/poolv2/src/BridgeSP1Verifier.sol` | `tools/bridge/check-verifier.sh` (needs python3 and solc 0.8.39) |
| The garnish v2 prover kernels and verifier runtime | `contracts/poolv2/garnish/pins.json` | `repro/garnish-kernels.sh`, `repro/garnish-prove-check.sh`, `repro/garnish-runtime.sh` |
| The slow-mode guest program | `contracts/poolv2/slow-mode/guest-pin.json` | `repro/fri72-guest.sh` |
| The proof streams: every landed contract, and the vendored sources | `contracts/poolv2/slow-mode/pins-dual-v1.json`, `contracts/poolv2/slow-mode/pins-bridge-batch-v1.json`, `contracts/poolv2/vendor/zk-stages-4e76d7aa8/SHA256SUMS` | `tools/pool-v2/pin-pool-stream.sh`, `tools/bridge-gen2/pin-streams.sh` |
| The txBTC gate program and file-check program | `taxis/gate/mainnet-pin.json`; `CHECK_VKEY_PIN` in `taxis/sol/script/DeployTaxisSeatGate.s.sol` | `repro/taxis-guests.sh`; `taxis/gate/build-mainnet.sh` |
| Starfish: creation code hashes, program keys, addresses | `starfish/contracts/starfish/programs/pins.json`, `starfish/contracts/starfish/script/create3.json` | `starfish/contracts/starfish/script/verify-pins.sh <mainnet RPC URL>` |
| Tide Pool: the deployed code | [`tidepool/VERIFIED.md`](tidepool/VERIFIED.md) | Sourcify's record of each address |

[`repro/REPRODUCE.md`](repro/REPRODUCE.md) describes each recipe and what it was run on. It says of the Zig and Rust builds: "Those builds need Linux x86_64 and root, for `chroot`."
The deploy scripts under `contracts/poolv2/script/` and `taxis/sol/script/` carry the same keys and code hashes as constants; `AUDIT-SCOPE.md`, "Deploy path", lists them.

## Reviews

- **Starfish.** JadeWard reviewed Starfish before its deployment. The reports are in [`starfish/review/jadeward/`](starfish/review/jadeward), with the reviewer's tests, patches and scripts: `JadeWard-Tacit-Starfish-Beta-Pre-Deploy-Review.pdf` and `JadeWard-Tacit-Starfish-Review-Summary.pdf`.
- **The pool, the bridge and txBTC.** The alpha is under independent review by two teams, JadeWard and ShredSec.
- **Tide Pool.** It runs Starfish's block and spend programs, which JadeWard reviewed for Starfish.

## License

`LICENSE` at the root is the MIT license file that the tree of the pool, the bridge and txBTC carries at its root, and that [`z0r0z/tacit`](https://github.com/z0r0z/tacit) carries at its root.
The Solidity sources under `contracts/poolv2/src`, `taxis/sol/src`, `taxis/vault/src`, `starfish/contracts/starfish/src`, `starfish/contracts/starfish-swapzap/src` and `tidepool/` carry `SPDX-License-Identifier: MIT`.
Vendored third-party code keeps its own license, for example `starfish/contracts/starfish/vendor/p3-uni-stark` (MIT OR Apache-2.0).
`z0r0z/starfish-beta`, where the Starfish docs and the review files come from, carries no license file.
