# The rehearsal on public test networks: Sepolia and signet

What a txBTC rehearsal needs before its gate is deployed: a test token, the seats contract, a header relay that follows
Bitcoin's signet, and the values the deploy script reads. Everything here is for test networks. The scripts refuse
chain id 1.

The commands need `forge` and `cast` (Foundry 1.5 or later), `curl`, `bash` and, for the seats source, `git`.
Key files hold one hex private key each and are read with `$(cat file)`: no script prints one.

## What is where

| file | what it does |
|---|---|
| `seats/src/RehearsalTac.sol` | the test token "Rehearsal TAC" (rTAC): 18 decimals, a fixed supply to its deployer, no owner |
| `seats/fetch-seats-source.sh` | copies the seats contract's source (`TacitSeatsV2.sol` and what it imports) from a checkout of the main repository; the source is not kept here |
| `seats/foundry.toml` | the compiler settings the seats contract was built with for Ethereum (solc 0.8.39, prague, via-IR, 200 runs, no metadata) |
| `seats/stage1.sh` | deploys the token and two seats contracts, sends gas and tokens to the accounts, takes one seat for each holder in each seats contract |
| `relay/script/DeploySignetRelay.s.sol` | deploys `contracts/poolv2/src/BitcoinHeaderRelay.sol` with signet's proof-of-work limit and a checkpoint built from raw headers |
| `relay/fetch-headers.sh` | prints the raw headers of a range of signet heights from an Esplora API |
| `relay/feed.sh` | keeps the relay at signet's tip (a loop that sends `advanceTip`) |
| `deploy.env` | every value `DeployTaxisSeatGate.s.sol` reads on Sepolia, with the pin beside each value that differs from it |
| `deploy-test-params.env` | loaded after `deploy.env`: the words and the short waits of a gate for a redemption test on one machine (section 7) |
| `redeem-test.sh`, `redeem-test.conf` | one lock from the gate's deploy to the lock's coin spent on signet, unattended, and the config it ran with (section 7) |

## 1. The token, the seats and the accounts

Needs: a deployer key with Sepolia ETH (0.3 ETH covers this section and the relay), a folder of key files, and a file
of lines `<name> <address>` for the accounts (`sepolia-house`, `sepolia-house-maker`, `sepolia-holder1..3`,
`sepolia-maker1..3`, `sepolia-asker`, `sepolia-feeder`).

```
cd taxis/ops/sepolia/seats
./fetch-seats-source.sh <checkout of the main repository>     # prints the commit and the source's sha256
forge build
./stage1.sh <keys folder> <addresses file> [state file]
```

`stage1.sh` prints one line for each step with its transaction hash, block and gas, writes them to the state file
(default `./stage1.state`), and skips the steps already there when it is run again. It ends by reading back both seats
contracts: the epoch, the house, and the seats that count from the next epoch.

It deploys the seats contract twice, from the same source, so that a rehearsal can choose how long it waits:

- `seats`: 50 blocks a slot, as on Ethereum: epochs of 800 blocks (about 2 h 40 min);
- `seatsShort`: 17 blocks a slot: epochs of 272 blocks (about 54 min), the shortest the draw takes (`TaxisSeatDraw`
  needs an epoch longer than 256 blocks).

Both take the test token as the stake (1,000 a seat), the `sepolia-house` account as the house with 10 standing seats,
and no chain contract (`CHAIN` is zero, so `stakeToken()` is the test token). A seat taken with `join()` counts from
the next epoch of that seats contract. The house stakes nothing: its seats stand from deployment.

To compare the build with the code on Ethereum: the runtime code of `out/TacitSeatsV2.sol/TacitSeatsV2.json` has five
immutables (`TAC`, `CHAIN`, `SEAT`, `SLOT_BLOCKS`, `HOUSE_SEATS`); with Ethereum's values in their places its keccak256
is `SEATS_CODE_HASH` of `taxis/sol/script/DeployTaxisSeatGate.s.sol`.

## 2. The header relay for signet

The relay is the one the mainnet deploy pins (`contracts/poolv2/script/RelayPinned.sol`), built with the same settings
(`relay/foundry.toml`). Its constructor takes the network's proof-of-work limit, so the code on Sepolia differs from the
pinned code in that one immutable. `contracts/poolv2/script/DeployHeaderRelay.s.sol` holds Bitcoin mainnet's limit as a
constant and cannot deploy for signet; `DeploySignetRelay.s.sol` builds the checkpoint the same way, from raw headers.

Pick a checkpoint about 10 blocks below signet's tip and at least 10 blocks into its 2016-block epoch, then:

```
cd taxis/ops/sepolia/relay
tip=$(curl -s https://mempool.space/signet/api/blocks/tip/height); anchor=$((tip - 10)); start=$((anchor - anchor % 2016))
./fetch-headers.sh $start $anchor > epoch-headers.hex          # every header from the epoch's first to the checkpoint
export RELAY_DEPLOYER=<the deployer's address> RELAY_EPOCH_HEADERS=$(cat epoch-headers.hex) RELAY_ANCHOR_HEIGHT=$anchor
forge script script/DeploySignetRelay.s.sol:DeploySignetRelay --rpc-url $SEPOLIA_RPC          # a dry run: prints the checkpoint
forge script script/DeploySignetRelay.s.sol:DeploySignetRelay --rpc-url $SEPOLIA_RPC \
  --broadcast --skip-simulation --private-key "$(cat <deployer key file>)"
```

The script checks that the headers link, share one difficulty and each meet it, and after the deployment reads the
relay back against the checkpoint. `RELAY_ADDRESS=<a relay>` makes it only check a relay that has landed. Compare the
printed checkpoint hash with a second explorer before using the relay.

`--skip-simulation` matters on Sepolia: it makes forge take each transaction's gas from the node. Sepolia charges
about 1,540 gas for each byte of new contract code, forge's own estimate does not, and a deployment sent with forge's
estimate runs out of gas. A transaction may ask for more than 16,777,216 gas there.

Start the feeder at once: the relay counts as fed for 3 hours from its deployment.

```
nohup ./feed.sh <relay> <feeder key file> >> feed.log 2>&1 &
```

Each look prints one line: the headers it sent with the transaction hash and gas, or that there was nothing to send
and for how many minutes the relay still counts as fed. Each block the tip gains adds 30 minutes, up to 3 hours ahead.
If the relay is left unfed past that, its next tip change starts a quarantine of 7,200 Ethereum blocks (about a day),
and a payment confirmed meanwhile waits until the quarantine ends. Anyone may feed a relay; the feeder's account needs
only gas (about 400,000 gas a header on Sepolia with the relay of commit a70401404: ten headers took 4,016,252).

## 3. The gate's deploy inputs

`deploy.env` holds every `TAXIS_*` value for Sepolia, as the gate of 27 Dec 2026 was deployed with them
(`0xBE738247C42226107a2c5a900219894E2833Ef1b`, from commit 40673e639). One value belongs to that commit and must be
made again for any other:

- `TAXIS_GATE_VKEY`: the key of the gate program built for Sepolia (section 4). A gate deployed with a key that is not
  the key of the program the redeemer proves with can never be opened.

`TAXIS_WORDS`, the nine header words of the encoder, repeats the script's own pin (`wordsPin()`): a maker's tool
(`taxis-ops-maker make`) and a checker's (`taxis check-share`) hold them to the encoding for every lock.

```
cd taxis/sol
set -a; . ../ops/sepolia/deploy.env; set +a
forge script script/DeployTaxisSeatGate.s.sol:DeployTaxisSeatGate --rpc-url $SEPOLIA_RPC       # a dry run
forge script script/DeployTaxisSeatGate.s.sol:DeployTaxisSeatGate --rpc-url $SEPOLIA_RPC \
  --broadcast --skip-simulation --slow --private-key "$(cat <deployer key file>)"
```

The run sends four transactions from four consecutive nonces of the deployer, so nothing else may be sent from that
account while it runs. `--slow` sends each one after the one before has landed: the gate's own gas can only be
estimated once the draw and the locks contract are there.

The gate's creation takes about 63 million gas on Sepolia, and a public node may refuse to estimate above a cap of
its own (`gas required exceeds: 50000000`): forge then stops with the draw and the locks contract landed. The rest is
in forge's record (`broadcast/DeployTaxisSeatGate.s.sol/11155111/run-latest.json`): send each remaining creation's
`input` from the deployer at the nonce the record gives, with a gas limit, and it lands at the address the record
names: `cast send --nonce <n> --gas-limit <estimate + 5%> --create <input>` (`cast estimate --create <input>` against
a node that answers). `redeem-test.sh` does this by itself.

After the gate is deployed, in one epoch of the seats contract: the house names its maker and each holder names its
maker (`enlist`, after the maker's `serve`), each maker registers commitments (`arm`), and the asker asks (`ask`). All
of these count from the next epoch. The lock is drawn in that next epoch, once the epoch is 65 blocks old (`keep` with
the header of the block 64 after the epoch's first, then `draw`), and before the epoch ends: a lock not drawn in that
epoch lapses, and its asker takes the deposit back (`reclaim`).

## 4. The gate program for Sepolia

The gate program (`taxis/gate/program`) is built for one chain. Its default feature is `sepolia`: the build pins
Sepolia's genesis, its fork schedule with Gloas, and a light-client anchor (slot 11,734,464). Its key is what a gate on
Sepolia must be deployed with, and what every maker's file is encrypted to (a maker's tool reads it in the gate's
`header(seed)`).

1. The program: in a clean copy of the commit to be used,
   `cd taxis/gate/program && cargo prove build --locked --elf-name taxis-gate-sepolia --output-directory <dir>`
   (Succinct's toolchain; no feature arguments). `repro/taxis-guests.sh` and `taxis/gate/build-mainnet.sh` build the
   mainnet program only: both hold the feature arguments as a constant.
2. The key: `taxis-gate-host` built against the BLS12-381 port of SP1 6.2.4 at the commit `bls_port_commit` of
   `taxis/gate/mainnet-pin.json`, as `build-mainnet.sh` does it:
   `cd taxis/gate/host && ./vendor-sp1.sh && ./use-bls-sp1.sh <checkout of the port> && cargo run -q --release -- vkey --elf <dir>/taxis-gate-sepolia`
   prints `VKEY 0x...`. What fixes the key is the ELF and the port's commit (`host/use-bls-sp1.sh`): a host built
   without that step is built against crates.io's SP1. `./use-bls-sp1.sh --off` puts the host's lockfile back.
3. `TAXIS_GATE_VKEY` in `deploy.env` is that key. Keep the ELF: the redeemer proves with the same file.

A redemption proof also needs the Groth16 key of the ceremony in `$HOME/.sp1/circuits/8023db1a697598a2-groth16-dev/`
(`groth16_pk.bin`, 8,781,425,781 bytes, sha256 `e1d73f59bfb73b37983f70e61993b5572ed6bc804a96588b0a48eb43269460e1`;
`groth16_circuit.bin`; and `tools/bridge/ceremony/groth16_vk.bin`), with `SP1_CIRCUIT_MODE=dev` and the host's
`--other-groth16-key`, as `taxis/gate/evidence/mainnet-lc-2026-12-22/prove-lc.sh` ran it.

## 5. The first-generation tools

`tools/taxis-signet.mjs`, `tools/taxis-gate.mjs` and the page under `dapp/praxis/signet/` were written for the earlier
contracts (a `TaxisLocks` used alone, and `TaxisPool`). Against `TaxisSeatGate`, by reading them (none was run here):

- still fit, as library functions of `dapp/praxis/signet/gate.js`: `mintDomain` and `mintScript` (the `TXMINT`
  OP_RETURN a payment must carry), `mintOf`, `claimPlan` (the eight arguments of `deposit`: headers, the payment
  without witness data, its merkle path, the coinbase and its path), `depositData`, `advanceData`, `headerData`,
  `listSeedData`, `esplora`, `stripWitness`, `taprootAddress`;
- `taxis-gate.mjs pool-header` and `pool-list` call functions the gate has (`header`, `list`), with the gate's
  address as `--pool`;
- `taxis-signet.mjs spend` signs for a lock whose point and opened key it is given (for a lock of several makers: a
  file whose first line is the sum of their points, and the rebuilt key), and `broadcast` sends any transaction;
- `taxis-signet.mjs fund` cannot pay a seat-gate lock: it takes 1,000 to 20,000 sats only, its `--pool` checks read
  `size()` (the largest size) and `listClose()` (not there), and `--no-claim` pays without the OP_RETURN, which the gate
  never takes;
- `taxis-gate.mjs advance`, `pool-share`, `pool-deposit`, `pool-redeem` and `pool-state` call functions the current
  contracts do not have (`note`, `advance`, `seenAt`, `share`, `mintedOn`, `redeem`, `token`).

## 6. What the rehearsal of 27 and 28 Dec 2026 did, and what it left on Sepolia

The gate of section 3 (`0xBE738247C42226107a2c5a900219894E2833Ef1b`; draw
`0x323aadf5e2C948320be48037097ffe1fb4947eA6`) is deployed and stays usable: the seats contract, the test token, the
signet relay `0x0201579a86B2c872616D8B065FF192d4507E063b` and the accounts are as sections 1 to 3 made them. The
house's maker and one holder's maker are enlisted, and each has one commitment ready.

One lock was asked for and drawn with those two makers (seed
`0xac8cecb31b96975be5ad3c2a931bb78d9e3d11dd9eb0bab3d3fe768c35f0587f`). Both makers' full-size files and both share
proofs were made on a second machine. No share reached the gate before `SHARE_BLOCKS` ran out (block 12428102): the
session that carried files between the two machines was paused for nine hours. A share sent after that was refused
(`TooLate`), the lock was dropped (`drop`, tx `0xe5c6468c79022fb01ac6d13be3a83490455a43b018fbeaedef289ed923380cba`)
and the asker had its deposit back. Nothing from `shareChecked` on was run there.

Left open: a second asking in epoch 45694, place 0 (tx
`0x0e82ab21f1f3ae5ec417b0cfa3cf7be86accec3218fc554903df92443d17f37b`), for which nothing was drawn. Its deposit of
50 rTAC goes back to the asker with `cast send $DRAW 'reclaim(uint256,uint256)' 45694 0`, from block 12429312 on.

A rerun starts at `ask.sh` (the top-level README, by role). The steps, their times and the two deadlines that matter
(`keep` and `draw` inside the epoch after the ask; both shares within 3,600 blocks of the draw) are in the run's
`RESULTS.md`, section 9.8. The relay must be fed all along (section 2).

## 7. One lock from the gate's deploy to its coin spent: `redeem-test.sh`

`redeem-test.sh <config>` runs one lock's whole life on Sepolia and signet, on one machine, with nobody watching. It
deploys a gate, opts two makers in, asks, keeps and draws, makes both makers' files and share proofs, sends the
shares, vouches both ways, lists, reserves, pays on signet, shows the payment, has the NFT issued, takes it through
the vault to the ERC-20 and back, burns it (`redeemCommit`), waits for the burn's block to finalize, proves the burn
with the gate program, opens both files with `taxis open`, and spends the lock's coin on signet.

```
nohup taxis/ops/sepolia/redeem-test.sh <config> >/dev/null 2>&1 &     # run, or go on after any stop
taxis/ops/sepolia/redeem-test.sh <config> status                      # where it is; starts nothing
```

- The config is shell (`redeem-test.conf` is the one of 28 Dec 2026): the run's folder `RT`, the kit, the tree to
  deploy, the folder of key files, the nodes, the relay, the signet wallet that pays, and the paths of the tools.
- One log: `<RT>/logs/driver.log`. Each long job has its own beside it (`make-<maker>.log`, `prove-<maker>-<try>.log`,
  `gate-proof-<try>.log`, with `.time` from `/usr/bin/time -v` and `.mem`, the free memory every 30 s).
- State: `<RT>/state/`. `<step>.done` marks a finished step; `GATE`, `SEED`, `OKEY`, `TXID`, `NFT` and the others
  hold what a step learned. A step that is done is skipped; inside a step every transaction is sent only if the
  chain does not show it yet. `FAILED` ends the run with the step and the reason (remove it to go on after a fix);
  `DONE` ends it for good.
- It waits for the chains itself: the draw's blocks, the payment's confirmations, the mint wait, finality of the
  reservation's block and of the burn's. It starts the relay feeder after the deploy and stops it once the NFT is
  issued, and serves the makers' files on a loopback port for the fetch scripts.
- While it runs it touches the config's `KEEPALIVE` file every four minutes, and no longer once it has ended.
- A step that ends badly within ten minutes is tried again, three times in all (a public node fails a read now and
  then); one that ends badly after its long job is not repeated by itself. A long job runs in a session of its own:
  if the script is stopped while one runs, the next start waits for that job and does not start a second.
- A maker's file is 9.7 GB under these words. The run keeps both makers' files, one checker's copy at a time, and the
  redeemer's two copies: about 40 GB of disk at most.
- One run holds a lock on `<RT>/state/lock`: a second start with the same folder exits at once.

It is a rehearsal: the accounts' key files sit in one folder, the token is the test token, and the gate's files hide
nothing. Nothing in it is for a lock that holds a coin of value.

### The gate it deploys

`deploy.env` with `deploy-test-params.env` over it, through the repo's deploy script on its test-chain path. What
differs from the script's pins:

| value | this gate | the pin |
|---|---|---|
| `TAXIS_WORDS` | `946275,128,8,8,3,8,1,64,64` | `946275,4864,152,16,11,8,75,64,111128001578143158` |
| `TAXIS_CONFIRMATIONS` | 1 | 6 |
| `TAXIS_DELAY` | 5 blocks | 300 |
| `TAXIS_MINT_WAIT` | 300 s | 21,600 s |
| `TAXIS_MINT_CONFIRMATIONS` | 2 | 12 |
| `TAXIS_GATE_VKEY` | the Sepolia program's key (section 4) | the mainnet program's |
| `TAXIS_HEADER_RELAY`, `TAXIS_GENESIS` | the signet relay and signet's genesis (section 2) | Bitcoin's |
| `TAXIS_TAC`, `TAXIS_SEATS` | the test token; seats with epochs of 272 blocks (section 1) | TAC; epochs of 800 blocks |

The nine words are the encoder's parameters, and every file's header carries them. The first (946,275 unknowns) and
the sixth (8) are what the statement encodes to: the gate program's Groth16 verifier, for this lock's burn. The other
seven set how large the file is and how hard it is to open without a proof. Here those seven are the toy level's, so a
file is 9,716,521,504 bytes (31,440,932,032 at the level mainnet pins), and the statement is the real one, so a gate
proof opens it. The memory is the statement's: a make held about 85 GB here, as a full-size one does. With toy words throughout
(`taxis-ops-maker words --toy`) the tools encrypt to a two-word test statement: such a file can be made, checked,
vouched for and listed, and no proof of the gate program opens it.

With `TAXIS_TEST_PARAMS=1` (the driver sets it) `maker-make.sh` passes `--test-params` to `taxis-ops-maker make`,
which then takes the toy level's parameters with the real statement and refuses any header but such a gate's, and
`checker-check.sh` runs `taxis-ops-maker check`, the same library call `taxis check-share` makes
(`checked::vouch`), since `taxis check-share` takes a level's parameters or the toy statement and not the two
together. `taxis open` is the main tool as it is: it reads the parameters from each file's header.

### The steps, and what each waits for

Step 08 checks each maker's slot against the note computed from its local `checked.bin` and `proof.bin`.
Only an explicit zero permits submission. A missing reply after RPC retries, malformed value or different
note stops the run. If a successful send remains unconfirmed after polling, check the transaction and
the slot on a current node before clearing `FAILED`. Keep the original files. On restart a matching
note skips the send. If the node loses the send response before reporting a receipt, the driver
can still retry after zero reads. Check the transaction history before manually retrying.

Run `python3 -B taxis/ops/sepolia/test-redeem-share.py` offline with Bash and
Foundry's `cast` to exercise this step with simulated reads and sends.

| step | what it runs | waits for |
|---|---|---|
| `00-tools` | checks the tools, the circuit files, the node and the wallet | |
| `01-deploy` | the dry run, then the deploy (finished from forge's record if a node refused an estimate) | |
| `03-optin` | `maker-serve.sh`, `holder-enlist.sh`, `maker-arm.sh` for the house's maker and one holder's | |
| `04-ask-draw` | `ask.sh`, then `keep.sh` and `draw.sh` | the next epoch's 65th block |
| `06-make`, `07-prove` | `maker-make.sh`, `maker-prove.sh`, one maker after the other | free memory |
| `08-send`, `09-vouch`, `10-list` | `maker-send.sh`; `checker-fetch.sh` and `checker-check.sh ... send` both ways; `list.sh` | |
| `11-reserve` | `reserve.sh <output key> <SATS>` | the reservation's block to be final |
| `12-pay` | `pay-bitcoind.sh` from the config's wallet (not again if the wallet already paid this lock) | |
| `13-show` | `show.sh` | the payment's confirmations on the relay, and `DELAY` |
| `14-finalize` | `finalize.sh` | the mint wait and the mint confirmations |
| `15-vault` | `vault-deposit.sh`, `vault-wrap.sh`, then `vault-unwrap.sh` and `vault-withdraw.sh` | |
| `16-burn` | `redeem-commit.sh <nft> <secret file> send` | |
| `17-inputs` | `taxis-gate-host inputs --save` against each beacon node in turn | the burn's block to be final |
| `18-execute`, `19-gate-proof` | `taxis-gate-host execute`, then `groth16`, from the saved inputs | free memory |
| `20-export`, `21-open` | `export`; `checker-fetch.sh` for both files, `open-prep.sh`, `taxis open` | |
| `22-spend` | `signet-wallet.sh`, `spend-bitcoind.sh` back to the paying wallet | one confirmation of a spend of the shown output |

A saved `PAYID` alone does not prove the showing landed. Step 13 can learn the output index before
the gate accepts the payment. When resuming with a payment id, the driver checks the pending record
against the original funding outpoint, amount and lock. An unreadable record stops that attempt.
Before step 13 completes, an empty record still permits the normal showing of the original payment.

After `13-show.done`, step 14 checks again before each finalization attempt. If the record disappears,
it checks for issuance again. If neither record is visible, the step retries only when the attempt
lasted less than ten minutes and fewer than three attempts have run. Otherwise it writes `FAILED`.
Check node sync and the gate's `Shown`, `Expired` and `Deposited` events. If the relay's canonical date
changed, even if the block returned, the driver stops immediately with `Interrupted`. The pending
record and relay date are separate reads. A lagging node or a new showing between reads can also
cause a mismatch. Check the original outpoint and current gate state before clearing `FAILED`.
The driver does not expire or re-show a completed step automatically. If the same payment was
shown again, it reads the new record on restart.
Keep the original funding transaction and markers. Do not pay again.

While pending, a read-only simulation must succeed before the driver invokes `finalize.sh`. A wait,
shallow relay, quarantine, full issuance window or failed simulation causes another check within the
existing polling budget. Reads can race with chain changes. The gate still checks the transaction.

If someone finalized while the driver was down, step 14 reads the issued NFT directly from the gate.
It checks the lock receipt against the saved funding transaction, seed, output key, amount and class, and
checks that the outpoint identifies that NFT. It restores a missing `PAYID` from the transaction and output
index. A restart past step 14 repeats this check, even after burn, because the lock retains the receipt.
If the read fails or a saved identifier disagrees, inspect the RPC and run state before clearing `FAILED`.
Preserve the saved identifiers and step markers. Recovery does not require another payment.

Step 22 checks the decoded inputs from Bitcoin Core’s verbose `gettransaction` against the saved `TXID` and
`PAYID` reconciled at step 14. A wallet history entry alone cannot complete the run. If the lock wallet has
already been unloaded, the paying wallet must be loaded and able to see the returned payment. A restart
between `22-spend.done` and `DONE` rechecks the spend through that wallet without sending again. If the
check fails, inspect the payment record and node status before resuming. Keep the saved transaction IDs.
Existing `DONE` runs stay terminal.

Run `python3 -B taxis/ops/sepolia/test-redeem-spend.py` from the repository root with Bash and Foundry’s
`cast` on PATH. The test uses temporary files and simulated wallet replies. It needs no node or keys.

`PROOF_WORKERS` in the config sets how wide the gate proof runs: each entry is
`<core workers>,<recursion provers>` (`SP1_WORKER_NUM_CORE_WORKERS`, `SP1_WORKER_NUM_RECURSION_PROVER_WORKERS`; SP1's
own are 4 and 8), tried in order, so a machine with less memory can try narrower settings before it gives up. A long
job is stopped by the driver, and the step tried again or failed, when the machine has under 4 GB free.

