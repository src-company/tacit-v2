#!/usr/bin/env bash
# One seat-gate lock on Sepolia and signet, from the gate's deploy to the lock's coin spent on signet, on one machine
# and with nobody watching. Every step waits for the chains itself, keeps what it learned in a state folder and is
# skipped when the script is run again: start it again after any stop and it goes on where it was.
#
#   nohup redeem-test.sh <config> >/dev/null 2>&1 &      run (one log file: <RT>/logs/driver.log)
#   redeem-test.sh <config> status                       where it is; starts nothing
#   UNTIL=<step> ...                                     stop after that step (the relay feeder is left running)
#
# The steps: 00-tools, 01-deploy, 03-optin, 04-ask-draw, 06-make, 07-prove, 08-send, 09-vouch, 10-list, 11-reserve,
# 12-pay, 13-show, 14-finalize, 15-vault, 16-burn, 17-inputs, 18-execute, 19-gate-proof, 20-export, 21-open, 22-spend.
# <RT>/state/<step>.done marks a finished step; <RT>/state/FAILED or DONE ends the run (remove FAILED to go on after
# a fix). While it runs it touches KEEPALIVE every four minutes, and stops when it ends for any reason. A step that
# ends badly within ten minutes is tried three times before the run fails; a long job still going from a stopped run
# is waited for, not started again.
#
# It is a rehearsal: test accounts whose key files sit in one folder, a test token, a gate whose files hide nothing
# (deploy-test-params.env). Nothing here is for a lock that holds a coin of value.
#
# The config file is shell and sets (see redeem-test.conf for an example):
#   RT           the run's folder                    OPS         this kit (taxis/ops)
#   DEPLOY_DIR   taxis/sol of the tree to deploy     KEYS        folder of sepolia-<name>.key files (deployer, house,
#   ETH_RPC_URL  a Sepolia node                                  house-maker, holder1, maker1, asker, feeder)
#   CONS_RPCS    Sepolia beacon nodes, tried in order            RELAY   the signet header relay on Sepolia
#   BITCOIN_CLI  bitcoin-cli with its options (signet)           PAYER_WALLET  the wallet that pays the lock
#   ESPLORA      a signet Esplora API (payment proofs)           SATS    the size to reserve
#   TAXIS_VK_BIN, MAKER_TOOL, PROVE_TOOL, TAXIS_TOOL, GATE_HOST, GATE_ELF, CHECK_ELF, EXPORT_TOOL, POOLNONCE_TOOL
#   KEEPALIVE    the file to touch                   PUB_PORT    the port the makers' files are served on (loopback)
#   EST_RPCS     more Sepolia nodes to ask for a gas estimate when the deploy has to be finished by hand (optional)
#   MODE         test-params (the real statement under toy parameters: a gate proof opens the files) or toy (the
#                two-word test statement: the run ends after the gate proof, which opens no such file)
#   PROOF_WORKERS  attempts of the gate proof as "<core workers>,<recursion provers>" (SP1_WORKER_NUM_CORE_WORKERS and
#                SP1_WORKER_NUM_RECURSION_PROVER_WORKERS), tried in order, e.g. "2,4 1,2"; "-" is SP1's own (4 and 8)
set -u
cfg=${1:?the config file}; mode=${2:-run}
# shellcheck disable=SC1090
. "$cfg"
S=$RT/state; L=$RT/logs; G=$RT/gate; F=$RT/files; LOG=$L/driver.log
MODE=${MODE:-test-params}; SATS=${SATS:-10000}; PUB_PORT=${PUB_PORT:-18700}; PROOF_WORKERS=${PROOF_WORKERS:-"2,4 1,2"}
mkdir -p "$S" "$L" "$G" "$F"; chmod 700 "$G"
export ETH_RPC_URL TAXIS_VK_BIN MAKER_TOOL PROVE_TOOL TAXIS_TOOL ESPLORA
if [ "$MODE" = toy ]; then export TAXIS_TOY=1; else export TAXIS_TEST_PARAMS=1; fi
STEP=start

have() { [ -e "$S/$1" ]; }
val() { cat "$S/$1"; }
keep() { printf '%s\n' "$2" > "$S/$1.tmp" && mv "$S/$1.tmp" "$S/$1"; }
now() { date -u +%FT%TZ; }
lower() { tr 'A-F' 'a-f'; }
ZERO32=0x0000000000000000000000000000000000000000000000000000000000000000
ZERO20=0x0000000000000000000000000000000000000000

if [ "$mode" = status ]; then
  echo "run folder $RT; log $LOG"
  for f in GATE DRAW ASK_EPOCH SEED OKEY TXID PAYID NFT ERC20 ERC20_BALANCE CYCLES SPEND_TXID; do have $f && echo "$f $(val $f)"; done
  echo "steps done: $(cd "$S" && ls -- *.done 2>/dev/null | sed 's/\.done$//' | tr '\n' ' ')"
  if have DONE; then echo "DONE: $(val DONE)"; elif have FAILED; then echo "FAILED: $(val FAILED)";
  elif flock -n "$S/lock" true 2>/dev/null; then echo "NOT RUNNING, not ended (start it again)"; else echo "RUNNING"; fi
  echo "--- last lines of the log"; tail -n 6 "$LOG" 2>/dev/null | cut -c1-220
  exit 0
fi

exec 9>"$S/lock"
# (a run that was just stopped can leave a `sleep` of its own holding the lock for a few minutes: wait for that)
flock -w 330 9 || { echo "another run holds $S/lock" >&2; exit 1; }
exec >>"$LOG" 2>&1
have DONE && { echo "=== $(now) already done: $(val DONE)"; exit 0; }
have FAILED && { echo "=== $(now) ended earlier as failed ($(val FAILED)): remove $S/FAILED to go on"; exit 1; }

# the machine is kept up while this runs, and no longer: the loop ends with this process, however it ends
( while kill -0 $$ 2>/dev/null; do touch "$KEEPALIVE"; sleep 240; done ) 9>&- &
TOUCHER=$!
trap 'kill $TOUCHER 2>/dev/null' EXIT

# ---- reading the chain: a read is tried for ten minutes before it counts as failed
c() {
  local i out
  for ((i = 0; i < 60; i++)); do
    if out=$(cast call --rpc-url "$ETH_RPC_URL" "$@" 2>/dev/null); then printf '%s\n' "$out"; return 0; fi
    sleep 10
  done
  echo "the node did not answer for ten minutes: cast call $*" >&2; return 1
}
w() { c "$@" | awk 'NR==1{print $1}'; }
blk() {
  local i b
  for ((i = 0; i < 60; i++)); do
    b=$(cast block-number --rpc-url "$ETH_RPC_URL" 2>/dev/null) && [[ "$b" =~ ^[0-9]+$ ]] && { echo "$b"; return 0; }
    sleep 10
  done
  return 1
}
say() { echo "=== $(now) [block $(blk)] $*"; }
addr() { cast wallet address --private-key "$(cat "$KEYS/sepolia-$1.key")"; }
same() { [ "$(lower <<<"$1")" = "$(lower <<<"$2")" ]; }
# as <account> <kit command...>: run a kit command as that account (its key file is read by the command, never printed)
as() { local who=$1; shift; echo "\$ [as $who] $*"; KEY_FILE=$KEYS/sepolia-$who.key GATE=$(val GATE) "$@"; }

feeder_up() {
  local p; p=$(cat "$S/feeder.pid" 2>/dev/null || true)
  if [ -n "$p" ] && kill -0 "$p" 2>/dev/null && grep -q feed.sh "/proc/$p/cmdline" 2>/dev/null; then return 0; fi
  SEPOLIA_RPC=$ETH_RPC_URL setsid nohup "$OPS/sepolia/relay/feed.sh" "$RELAY" "$KEYS/sepolia-feeder.key" >> "$L/feed.log" 2>&1 9>&- &
  echo $! > "$S/feeder.pid"; say "relay feeder started, pid $(cat "$S/feeder.pid") (log $L/feed.log)"
}
feeder_down() {
  local p; p=$(cat "$S/feeder.pid" 2>/dev/null || true)
  [ -n "$p" ] && kill -0 "$p" 2>/dev/null && grep -q feed.sh "/proc/$p/cmdline" 2>/dev/null && { kill -- "-$p" 2>/dev/null || kill "$p"; say "relay feeder stopped (pid $p)"; }
  rm -f "$S/feeder.pid"
}
pub_up() {
  local p; p=$(cat "$S/pub.pid" 2>/dev/null || true)
  if [ -n "$p" ] && kill -0 "$p" 2>/dev/null && grep -q http.server "/proc/$p/cmdline" 2>/dev/null; then return 0; fi
  setsid nohup python3 -m http.server "$PUB_PORT" --bind 127.0.0.1 --directory "$F" >> "$L/pub.log" 2>&1 9>&- &
  echo $! > "$S/pub.pid"; sleep 2; say "the makers' files are served at http://127.0.0.1:$PUB_PORT/ (pid $(cat "$S/pub.pid"))"
}
pub_down() {
  local p; p=$(cat "$S/pub.pid" 2>/dev/null || true)
  [ -n "$p" ] && kill -0 "$p" 2>/dev/null && grep -q http.server "/proc/$p/cmdline" 2>/dev/null && kill "$p"
  rm -f "$S/pub.pid"
}
fail() { say "FAILED for good at $STEP: $*"; keep FAILED "$STEP: $*"; feeder_down; pub_down; exit 1; }

# ensure <tries> <pause> <check...> -- <action...>: run the action until the check holds. The check is read before
# every try, so an action that landed is never sent twice; after an action that ended well the check is given two
# minutes to show it (a public node can answer from a state before the transaction).
ensure() {
  local tries=$1 pause=$2; shift 2
  local check=() i j
  while [ "$1" != -- ]; do check+=("$1"); shift; done; shift
  for ((i = 1; i <= tries; i++)); do
    "${check[@]}" && return 0
    if "$@"; then
      for ((j = 0; j < 12; j++)); do "${check[@]}" && return 0; sleep 10; done
      echo "the action ended well and the chain does not show it: not sent again"; return 1
    fi
    for ((j = 0; j < 3; j++)); do sleep 10; "${check[@]}" && return 0; done
    echo "(try $i of $tries did not take; next in $pause s)"; sleep "$pause"
  done
  "${check[@]}"
}
# settle <seconds> <check...>: wait for a check to hold
settle() { local t=$1 i; shift; for ((i = 0; i < t; i += 10)); do "$@" && return 0; sleep 10; done; "$@"; }
# once <name> <check...> -- <action...>: a part of a step that is done once, kept as <name>.done
once() {
  local name=$1; shift
  have "$name.done" && return 0
  ensure 4 40 "$@" || return 1
  keep "$name.done" "$(now)"
}
# wait_mem <GB>: wait until that much memory is available (the machine may be shared), at most two hours
wait_mem() {
  local need=$1 i a
  for ((i = 0; i < 240; i++)); do
    a=$(awk '/^MemAvailable/{print int($2 / 1048576)}' /proc/meminfo)
    [ "$a" -ge "$need" ] && return 0
    [ $((i % 10)) = 0 ] && echo "$(now) waiting for $need GB of memory ($a GB available)"
    sleep 30
  done
  return 1
}
# heavy <name> <command...>: a long job in a session of its own, with its time and peak memory (<name>.time), a sample
# every 30 s (<name>.mem) and a guard that stops it when less than 4 GB of memory is left. Output: <name>.log
heavy() {
  local name=$1 pid rc; shift
  echo "\$ $*   (output: $L/$name.log)"
  setsid /usr/bin/time -v -o "$L/$name.time" "$@" > "$L/$name.log" 2>&1 9>&- &
  pid=$!
  echo "$pid $name" > "$S/heavy.pid"
  ( n=0
    while kill -0 "$pid" 2>/dev/null; do
      a=$(awk '/^MemAvailable/{print int($2 / 1024)}' /proc/meminfo)
      [ $((n % 6)) = 0 ] && echo "$(date -u +%T) rss_kb $(ps -o rss= -s "$pid" | awk '{s += $1} END{print s + 0}') avail_mb $a load $(cut -d' ' -f1 /proc/loadavg)"
      if [ "$a" -lt 4000 ]; then echo "$(date -u +%T) only $a MB available: stopping the job"; kill -- "-$pid"; sleep 20; fi
      n=$((n + 1)); sleep 5
    done ) > "$L/$name.mem" 2>&1 9>&- &
  wait "$pid"; rc=$?
  rm -f "$S/heavy.pid"
  echo "$name ended, exit $rc; $(grep -E 'Elapsed|Maximum resident' "$L/$name.time" 2>/dev/null | sed 's/^\s*//' | tr '\n' ';')"
  grep -q 'stopping the job' "$L/$name.mem" && echo "$name was stopped by the memory guard"
  return $rc
}
# A long job runs in a session of its own and outlives a run of this script that is stopped. The next run waits for
# it (its guard and its samples go on with it) and then lets the step find what it wrote, so no job runs twice at once.
adopt() {
  local pid="" name=""
  [ -f "$S/heavy.pid" ] || return 0
  read -r pid name < "$S/heavy.pid" || true
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null && grep -q time "/proc/$pid/cmdline" 2>/dev/null; then
    say "the long job $name of an earlier run is still going (pid $pid): waiting for it"
    while kill -0 "$pid" 2>/dev/null; do sleep 30; done
    say "$name ended; $(grep -E 'Elapsed|Maximum resident|Exit status' "$L/$name.time" 2>/dev/null | sed 's/^\s*//' | tr '\n' ';')"
  fi
  rm -f "$S/heavy.pid"
}
# A step that ends badly within ten minutes is tried again, three times in all: a public node fails a read now and
# then, and every step looks at the chain and at its own files before it sends or makes anything again. A step that
# ends badly after longer has done its long job and is not repeated by itself.
step() {
  STEP=$1
  if ! have "$1.done"; then
    local try=1 t0
    while :; do
      say "step $1$([ "$try" -gt 1 ] && echo " (try $try)")"
      t0=$SECONDS
      "$2" && break
      [ $((SECONDS - t0)) -lt 600 ] && [ "$try" -lt 3 ] || fail "the step did not end well: the lines above say why"
      say "step $1 did not end well after $((SECONDS - t0)) s: again in a minute"
      try=$((try + 1)); sleep 60
    done
    keep "$1.done" "$(now)"; say "step $1 done"
  fi
  if [ "${UNTIL:-}" = "$1" ]; then say "stopping after $1 (UNTIL)"; exit 0; fi
}

# ---- the steps
s_tools() {
  local f ok=0
  for f in "$TAXIS_VK_BIN" "$MAKER_TOOL" "$PROVE_TOOL" "$TAXIS_TOOL" "$GATE_HOST" "$GATE_ELF" "$CHECK_ELF" "$EXPORT_TOOL" "$POOLNONCE_TOOL"; do
    if [ -f "$f" ]; then echo "$(sha256sum "$f" | cut -c1-64)  $f"; else echo "missing: $f"; ok=1; fi
  done
  for f in deployer house house-maker holder1 maker1 asker feeder; do
    if [ -f "$KEYS/sepolia-$f.key" ]; then echo "$f $(addr $f) $(cast balance --ether --rpc-url "$ETH_RPC_URL" "$(addr $f)" | cut -c1-8) ETH"; else echo "missing key file: sepolia-$f.key"; ok=1; fi
  done
  for f in groth16_circuit.bin groth16_pk.bin groth16_vk.bin; do
    [ -f "$HOME/.sp1/circuits/8023db1a697598a2-groth16-dev/$f" ] || { echo "missing: \$HOME/.sp1/circuits/8023db1a697598a2-groth16-dev/$f"; ok=1; }
  done
  echo "signet node: block $($BITCOIN_CLI getblockcount), payer wallet $($BITCOIN_CLI -rpcwallet="$PAYER_WALLET" getbalance) BTC"
  echo "cast $(cast --version | head -1); forge $(forge --version | head -1); node $(node --version)"
  echo "memory $(awk '/^MemTotal/{print int($2 / 1048576)}' /proc/meminfo) GB, $(nproc) threads; mode $MODE; size $SATS sats"
  return $ok
}

deploy_env() {
  set -a
  # shellcheck disable=SC1091
  . "$OPS/sepolia/deploy.env"; . "$OPS/sepolia/deploy-test-params.env"
  if [ "$MODE" = toy ]; then TAXIS_WORDS=$("$MAKER_TOOL" words --toy); fi
  set +a
}
# What forge planned and did not land is sent from forge's own record: the same bytes at the same nonce, so the same
# address, with a gas limit a node estimated. Sepolia charges for each byte of new code (the gate's creation takes
# about 63 million gas) and a public node may refuse an estimate above a cap of its own: each node is asked in turn.
deploy_finish() {
  local rec="$DEPLOY_DIR/broadcast/DeployTaxisSeatGate.s.sol/11155111/run-latest.json" n i name at nonce from input code seen gas u t out
  [ -s "$rec" ] || { echo "no record of the deploy at $rec: read $L/deploy.log and the deployer's nonce"; return 1; }
  n=$(python3 -c 'import json,sys; print(len(json.load(open(sys.argv[1]))["transactions"]))' "$rec") || return 1
  for ((i = 0; i < n; i++)); do
    input=$RT/deploy/input-$i.hex
    read -r name at nonce from < <(python3 -c 'import json,sys
t=json.load(open(sys.argv[1]))["transactions"][int(sys.argv[2])]
assert t["transactionType"]=="CREATE"
open(sys.argv[3],"w").write(t["transaction"]["input"])
print(t["contractName"],t["contractAddress"],int(t["transaction"]["nonce"],16),t["transaction"]["from"])' "$rec" "$i" "$input")
    [ -n "${from:-}" ] || { echo "the record's transaction $i could not be read"; return 1; }
    code=$(cast code --rpc-url "$ETH_RPC_URL" "$at" 2>/dev/null) || { echo "the node did not answer"; return 1; }
    if [ "${#code}" -gt 2 ]; then echo "$name is at $at"; continue; fi
    seen=$(cast nonce --rpc-url "$ETH_RPC_URL" "$from") || return 1
    [ "$seen" = "$nonce" ] || { echo "$name was planned at nonce $nonce and the deployer is at $seen with no code at $at: that address is lost, deploy again in a new run folder"; return 1; }
    gas=
    for ((t = 0; t < 12 && ${#gas} == 0; t++)); do
      for u in "$ETH_RPC_URL" ${EST_RPCS:-}; do
        gas=$(cast estimate --rpc-url "$u" --from "$from" --create "$(cat "$input")" 2>/dev/null) && [[ "$gas" =~ ^[0-9]+$ ]] && break
        gas=
      done
      [ -n "$gas" ] || sleep 10
    done
    [ -n "$gas" ] || { echo "no node gave a gas estimate for $name"; return 1; }
    echo "\$ cast send --nonce $nonce --gas-limit $((gas + gas / 20)) --create <the $name creation of $rec>   (estimate $gas)"
    out=$(cast send --rpc-url "$ETH_RPC_URL" --private-key "$(cat "$KEYS/sepolia-deployer.key")" --nonce "$nonce" \
      --gas-limit $((gas + gas / 20)) --json --create "$(cat "$input")" 2>&1) || { echo "$out" | cut -c1-300; return 1; }
    echo "$out" | python3 -c 'import json,sys
r=json.load(sys.stdin); print("tx",r["transactionHash"],"block",int(r["blockNumber"],16),"gas",int(r["gasUsed"],16),"status",r["status"],"at",r["contractAddress"])
sys.exit(0 if r["status"] in ("0x1",1,"1") and r["contractAddress"].lower()==sys.argv[1].lower() else 1)' "$at" |
      tee -a "$L/deploy-finish.txt" || { echo "$name did not land at $at"; return 1; }
    [ "${PIPESTATUS[1]}" = 0 ] || { echo "$name did not land at $at"; return 1; }
  done
}
s_deploy() {
  have GATE && return 0
  local quiet='^Warning\|^ *|\|^ *-->\|^$\|\^\^\|promoted to keyword\|can be restricted\|^ *= \|^ *//\|^note\|^warning\|^ *[0-9]* *|'
  if ! have deploy.started; then
    ( cd "$DEPLOY_DIR" && deploy_env && echo "TAXIS_WORDS=$TAXIS_WORDS" &&
      forge script script/DeployTaxisSeatGate.s.sol:DeployTaxisSeatGate --rpc-url "$ETH_RPC_URL" ) > "$L/deploy-dryrun.log" 2>&1
    grep -q '^Script ran successfully' "$L/deploy-dryrun.log" || { grep -v "$quiet" "$L/deploy-dryrun.log" | tail -20; echo "the dry run did not pass"; return 1; }
    grep -v "$quiet" "$L/deploy-dryrun.log" | sed -n '/== Logs ==/,$p' | cut -c1-200
    keep deploy.started "$(now)"
    echo "\$ (in $DEPLOY_DIR, with deploy.env and deploy-test-params.env) forge script script/DeployTaxisSeatGate.s.sol:DeployTaxisSeatGate --rpc-url \$ETH_RPC_URL --broadcast --skip-simulation --slow --private-key <deployer key file>"
    ( cd "$DEPLOY_DIR" && deploy_env &&
      forge script script/DeployTaxisSeatGate.s.sol:DeployTaxisSeatGate --rpc-url "$ETH_RPC_URL" --broadcast --skip-simulation --slow \
        --private-key "$(cat "$KEYS/sepolia-deployer.key")" ) > "$L/deploy.log" 2>&1
    echo "forge exit $?"
    grep -v "$quiet" "$L/deploy.log" | grep -i 'ONCHAIN\|saved to\|error\|revert' | cut -c1-200
  fi
  if ! grep -q 'ONCHAIN EXECUTION COMPLETE & SUCCESSFUL' "$L/deploy.log"; then
    echo "forge did not land every transaction (started $(val deploy.started)): finishing from its record"
    deploy_finish || return 1
  fi
  local gate code; gate=$(awk '/^  taxis gate /{print $3}' "$L/deploy.log" | tail -1)
  [[ "$gate" =~ ^0x[0-9a-fA-F]{40}$ ]] || { echo "no gate address in $L/deploy.log"; return 1; }
  code=$(cast code --rpc-url "$ETH_RPC_URL" "$gate") && [ "${#code}" -gt 2 ] || { echo "no code at $gate"; return 1; }
  cp "$DEPLOY_DIR/broadcast/DeployTaxisSeatGate.s.sol/11155111/run-latest.json" "$L/deploy-broadcast.json" 2>/dev/null
  keep GATE "$gate"
  echo "gate $gate"
}
chain_names() {
  GATE=$(val GATE); export GATE
  DRAW=$(w "$GATE" "DRAW()(address)"); LOCKS=$(w "$GATE" "locks()(address)"); NFTC=$(w "$GATE" "lock()(address)")
  VAULT=$(w "$GATE" "vault()(address)"); TOKEN=$(w "$GATE" "feeToken()(address)"); CLASS=$(w "$GATE" "CLASS()(uint256)")
  keep DRAW "$DRAW"
  [ -n "$DRAW" ] && [ -n "$VAULT" ] && [ -n "$CLASS" ]
}

p_acts() { same "$(w "$DRAW" "actsFor(address)(address)" "$1")" "$2"; }
p_named() { same "$(w "$DRAW" "holderOf(address)(address)" "$1")" "$2"; }
p_armed() { local a; a=$(c "$DRAW" "armed(address)(uint256,uint256,bool)" "$1" | awk '{print $1}' | tr '\n' ' '); set -- $a; [ $(( $1 - $2 )) -ge 1 ]; }
s_optin() {
  local house hm h1 m1
  house=$(addr house); hm=$(addr house-maker); h1=$(addr holder1); m1=$(addr maker1)
  echo "draw $DRAW: epoch $(w "$DRAW" "epoch()(uint256)"), $(w "$DRAW" "SPAN()(uint256)") blocks an epoch; header prefix $(c "$GATE" "headerPrefix()(bytes)")"
  ensure 4 40 p_acts "$hm" "$house" -- as house-maker "$OPS/maker-serve.sh" "$house" || return 1
  ensure 4 40 p_named "$hm" "$house" -- as house "$OPS/holder-enlist.sh" "$hm" || return 1
  ensure 4 40 p_acts "$m1" "$h1" -- as maker1 "$OPS/maker-serve.sh" "$h1" || return 1
  ensure 4 40 p_named "$m1" "$h1" -- as holder1 "$OPS/holder-enlist.sh" "$m1" || return 1
  ensure 4 40 p_armed "$hm" -- as house-maker "$OPS/maker-arm.sh" 2 "$RT/seeds-house-maker" || return 1
  ensure 4 40 p_armed "$m1" -- as maker1 "$OPS/maker-arm.sh" 2 "$RT/seeds-maker1" || return 1
}

p_asked() { c "$DRAW" "queueOf(uint256)(address[])" "$1" | grep -qi "${2#0x}"; }
# asked in that epoch or, when the epoch turned while the asking was on its way, in the next
p_asked_near() { p_asked "$1" "$2" || p_asked "$(($1 + 1))" "$2"; }
lock_state() { c "$DRAW" "lockOf(bytes32)(uint8,uint256,uint256,address,bytes32)" "$1" | sed -n 1p; }
# ask in an epoch with room, then keep and draw inside the next one; an asking that was not drawn in its epoch is
# left to `reclaim` and asked again (three rounds at most)
s_ask_draw() {
  local asker span e left first last b round out seed drawn
  asker=$(addr asker); span=$(w "$DRAW" "SPAN()(uint256)")
  for round in 1 2 3; do
    if ! have ASK_EPOCH; then
      while :; do
        b=$(blk); e=$((b / span)); left=$(( (e + 1) * span - b ))
        p_asked "$e" "$asker" && break
        if [ "$left" -lt 30 ]; then echo "epoch $e has $left blocks left: asking in the next one"; sleep $((left * 12 + 30)); continue; fi
        ensure 4 40 p_asked_near "$e" "$asker" -- as asker "$OPS/ask.sh" || return 1
        p_asked "$e" "$asker" || e=$((e + 1))
        break
      done
      keep ASK_EPOCH "$e"
    fi
    e=$(val ASK_EPOCH); first=$(( (e + 1) * span + 65 )); last=$(( (e + 2) * span - 1 ))
    if have SEED.maybe && [ "$(lock_state "$(val SEED.maybe)")" != 0 ]; then keep SEED "$(val SEED.maybe)"; fi
    have SEED && break
    say "asked in epoch $e: the draw is from block $first to block $last"
    until b=$(blk) && [ "$b" -ge "$first" ]; do sleep 30; done
    if [ "$b" -gt $((last - 4)) ]; then
      say "the epoch of the draw went by (block $b > $last - 4): the asking of epoch $e lapsed (reclaim($e, <place>) returns its deposit); asking again"
      rm -f "$S/ASK_EPOCH" "$S/SEED.maybe"; continue
    fi
    ensure 5 20 p_kept "$((e + 1))" -- as deployer "$OPS/keep.sh" || return 1
    out=$(c "$DRAW" "draw()(bytes32,bool)") || return 1
    seed=$(sed -n 1p <<<"$out"); drawn=$(sed -n 2p <<<"$out")
    [ "$drawn" = true ] || { echo "the draw would give no lock (too few makers ready): $out"; return 1; }
    keep SEED.maybe "$seed"
    ensure 4 20 p_drawn "$seed" -- as deployer "$OPS/draw.sh" || return 1
    keep SEED "$seed"; break
  done
  have SEED || return 1
  seed=$(val SEED)
  same "$(c "$DRAW" "lockOf(bytes32)(uint8,uint256,uint256,address,bytes32)" "$seed" | sed -n 4p)" "$asker" || { echo "the lock $seed is not this asker's"; return 1; }
  as asker "$OPS/lock-state.sh" "$seed"
  local at; at=$(c "$DRAW" "lockOf(bytes32)(uint8,uint256,uint256,address,bytes32)" "$seed" | sed -n 3p | awk '{print $1}')
  keep DRAWN_AT "$at"
  say "lock $seed drawn at block $at: shares by block $((at + $(w "$DRAW" "SHARE_BLOCKS()(uint256)"))), vouches by block $((at + $(w "$DRAW" "LIST_BLOCKS()(uint256)")))"
}
p_kept() { [ "$(w "$DRAW" "randOf(uint256)(bytes32)" "$1")" != "$ZERO32" ]; }
p_drawn() { [ "$(lock_state "$1")" = 1 ]; }

# the two makers, by account name: slot_of_who <name> prints its slot in the lock
MAKERS_WHO="house-maker maker1"
slot_of_who() {
  local want i=0 m; want=$(addr "$1")
  for m in $(c "$DRAW" "membersOf(bytes32)(address[],address[],bytes32[])" "$(val SEED)" | sed -n 1p | tr -d '[],'); do
    same "$m" "$want" && { echo $i; return 0; }; i=$((i + 1))
  done
  return 1
}
s_make() {
  local who d
  for who in $MAKERS_WHO; do
    d=$F/$who
    if [ -f "$d/checked.bin" ] && { [ -f "$d/job.bin" ] || [ -f "$d/proof.bin" ]; }; then echo "$who: made already"; continue; fi
    rm -rf "$d"
    wait_mem 95 || { echo "95 GB of memory did not come free in two hours"; return 1; }
    echo "[as $who]"
    heavy "make-$who" env KEY_FILE="$KEYS/sepolia-$who.key" GATE="$GATE" "$OPS/maker-make.sh" "$(val SEED)" "$RT/seeds-$who" "$d" || { tail -n 5 "$L/make-$who.log" | cut -c1-300; return 1; }
    cat "$L/make-$who.log" | cut -c1-300
    [ -f "$d/checked.bin" ] && [ -f "$d/job.bin" ] || return 1
  done
}
s_prove() {
  local who d try ok
  for who in $MAKERS_WHO; do
    d=$F/$who
    if [ -f "$d/proof.bin" ] && [ "$(wc -c < "$d/proof.bin")" = 512 ] && [ ! -e "$d/job.bin" ]; then echo "$who: proved already"; continue; fi
    [ -f "$d/job.bin" ] || { echo "$d/job.bin is not there"; return 1; }
    ok=
    for try in 1 2 3; do
      rm -f "$d/proof.bin"
      wait_mem 100 || { echo "100 GB of memory did not come free in two hours"; return 1; }
      echo "[as $who] try $try"
      if heavy "prove-$who-$try" env -u RUST_MIN_STACK KEY_FILE="$KEYS/sepolia-$who.key" GATE="$GATE" "$OPS/maker-prove.sh" "$d" "$CHECK_ELF"; then ok=1; tail -n 3 "$L/prove-$who-$try.log" | cut -c1-300; break; fi
      tail -n 6 "$L/prove-$who-$try.log" | cut -c1-300
    done
    [ -n "$ok" ] || return 1
  done
}
# Match maker-send.sh and TaxisSeatGate.shareChecked. A note for different
# files cannot be used by our checkers, even when it occupies the right slot.
share_note() {
  local data
  data=$(python3 -I -c '
import hashlib, pathlib, sys
folder = pathlib.Path(sys.argv[1])
checked = (folder / "checked.bin").read_bytes()
proof = (folder / "proof.bin").read_bytes()
if len(checked) != 1041 or len(proof) != 512:
    sys.exit("unexpected checked share or proof length")
print("0x" + checked.hex() + hashlib.sha256(proof).hexdigest())
' "$1") || return 1
  cast keccak "$data"
}
# ensure treats a false check as permission to send. Only a confirmed zero
# means absent. Stop on uncertainty, including while polling after a send.
p_note() {
  local note
  note=$(c "$DRAW" "noteOf(bytes32,uint256)(bytes32)" "$1" "$2") || fail "cannot read share slot $2"
  [[ "$note" =~ ^0x[0-9a-fA-F]{64}$ ]] || fail "invalid note for share slot $2"
  [ "$note" = "$ZERO32" ] && return 1
  same "$note" "$3" || fail "share slot $2 does not match the maker's files"
}
# lib.sh prints the receipt before maker-send.sh reads the note. A stale
# read can fail that script after mining. Poll the slot without resending.
send_share() {
  local out rc=0
  out=$(as "$@") || rc=$?
  printf '%s\n' "$out"
  [ "$rc" = 0 ] || grep -Eq '^tx 0x[0-9a-fA-F]{64} block ' <<<"$out"
}
s_send() {
  local who slot left seed expected
  seed=$(val SEED) && [[ "$seed" =~ ^0x[0-9a-fA-F]{64}$ ]] || fail "invalid draw seed"
  pub_up
  left=$(( $(val DRAWN_AT) + $(w "$DRAW" "SHARE_BLOCKS()(uint256)") - $(blk) ))
  say "the shares are due in $left blocks"
  for who in $MAKERS_WHO; do
    slot=$(slot_of_who "$who") || return 1
    curl -sS -f -o /dev/null "http://127.0.0.1:$PUB_PORT/$who/checked.bin" || { echo "the files of $who are not served"; return 1; }
    expected=$(share_note "$F/$who") && [[ "$expected" =~ ^0x[0-9a-fA-F]{64}$ && "$expected" != "$ZERO32" ]] ||
      fail "cannot compute the expected share note for $who"
    ensure 4 40 p_note "$seed" "$slot" "$expected" -- send_share "$who" "$OPS/maker-send.sh" "$seed" "$F/$who" "http://127.0.0.1:$PUB_PORT/$who" ||
      fail "share slot $slot unconfirmed: check the submission before resuming"
  done
}
# p_vouched <share's slot> <voucher's slot>
# vouch_resend <voucher> <the check's log>: the vouch a finished check printed, sent by the voucher's account
vouch_resend() {
  local args; args=$(sed -n "s/^vouch: cast send [^ ]* '[^']*' //p" "$2" | tail -1)
  [[ "$args" =~ ^0x[0-9a-f]{64}\ [0-9]+\ 0x[0-9a-f]{64}$ ]] || return 1
  echo "\$ [as $1] cast send $DRAW 'vouch(bytes32,uint256,bytes32)' $args"
  # shellcheck disable=SC2086
  local out rc
  out=$(cast send --rpc-url "$ETH_RPC_URL" --private-key "$(cat "$KEYS/sepolia-$1.key")" "$DRAW" "vouch(bytes32,uint256,bytes32)" $args 2>&1); rc=$?
  grep -E '^(status|transactionHash|blockNumber) |rror' <<<"$out" | tr -s ' ' | cut -c1-200
  return $rc
}
p_vouched() { local v; v=$(w "$DRAW" "vouchesOf(bytes32,uint256)(uint256)" "$(val SEED)" "$1"); [ $(( (v >> $2) & 1 )) = 1 ]; }
s_vouch() {
  local who other slot oslot d
  pub_up
  for who in $MAKERS_WHO; do
    for other in $MAKERS_WHO; do
      [ "$other" = "$who" ] && continue
      slot=$(slot_of_who "$who") || return 1; oslot=$(slot_of_who "$other") || return 1
      p_vouched "$slot" "$oslot" && { echo "slot $slot ($who) is vouched for by slot $oslot ($other) already"; continue; }
      d=$RT/fetched/$other-reads-slot$slot
      rm -rf "$d"    # fetched whole each time: the fetch resumes a part file, which this file server cannot serve
      as "$other" "$OPS/checker-fetch.sh" "$(val SEED)" "$slot" "$d" || return 1
      cmp "$d/share.lock" "$F/$who/share.lock" && echo "the fetched file is the maker's file, byte for byte"
      wait_mem 95 || return 1
      echo "[as $other] checks slot $slot and vouches"
      heavy "check-slot$slot-by-$other" env KEY_FILE="$KEYS/sepolia-$other.key" GATE="$GATE" "$OPS/checker-check.sh" "$(val SEED)" "$slot" "$d" send
      cut -c1-300 "$L/check-slot$slot-by-$other.log" | tail -n 8
      if ! settle 120 p_vouched "$slot" "$oslot"; then
        # the check passed and printed its vouch, and the send did not land: only the send is done again
        grep -q '^vouch: cast send' "$L/check-slot$slot-by-$other.log" || { echo "the check of slot $slot by $other did not pass: no vouch"; return 1; }
        ensure 4 40 p_vouched "$slot" "$oslot" -- vouch_resend "$other" "$L/check-slot$slot-by-$other.log" || { echo "no vouch for slot $slot by slot $oslot on chain"; return 1; }
      fi
      rm -rf "$d"    # the checker's copy: a file under these words is 9.7 GB, and the disk holds few of them
    done
  done
  [ "$(w "$DRAW" "complete(bytes32)(bool)" "$(val SEED)")" = true ]
}
p_listed() { [ "$(w "$GATE" "outputKeyOf(bytes32)(bytes32)" "$(val SEED)")" != "$ZERO32" ]; }
s_list() {
  ensure 4 40 p_listed -- as deployer "$OPS/list.sh" "$(val SEED)" || return 1
  keep OKEY "$(w "$GATE" "outputKeyOf(bytes32)(bytes32)" "$(val SEED)")"
  as asker "$OPS/lock-state.sh" "$(val SEED)"
}
p_reserved() { ! same "$(w "$GATE" "reservationOf(bytes32)(address,uint64,bytes32)" "$(val OKEY)")" "$ZERO20"; }
s_reserve() {
  local at fin
  ensure 4 40 p_reserved -- as asker "$OPS/reserve.sh" "$(val OKEY)" "$SATS" || return 1
  have RESERVED_SEEN || keep RESERVED_SEEN "$(blk)"
  at=$(val RESERVED_SEEN)
  say "reserved (seen at block $at): paying once that block is finalized"
  while :; do
    fin=$(cast block finalized -f number --rpc-url "$ETH_RPC_URL" 2>/dev/null) || fin=0
    [[ "$fin" =~ ^[0-9]+$ ]] && [ "$fin" -ge "$at" ] && break
    sleep 45
  done
  say "block $at is finalized (finalized block $fin)"
  as asker "$OPS/pay-info.sh" "$(val OKEY)" tb
}
payer_cli() { echo "$BITCOIN_CLI -rpcwallet=$PAYER_WALLET"; }
payer_address() { $(payer_cli) getaddressesbylabel rehearsal | sed -n 's/^ *"\([a-z0-9]*\)": *{.*/\1/p' | head -1; }
# a send of this wallet to <address>, if there is one: its txid
sent_to() { $1 listtransactions "*" 400 | python3 -I -c 'import json,sys
t=[x["txid"] for x in json.load(sys.stdin) if x.get("category")=="send" and (len(sys.argv)<2 or x.get("address")==sys.argv[1])]
print(t[-1] if t else "")' ${2:+"$2"}; }
s_pay() {
  local lockaddr txid out
  have TXID && return 0
  lockaddr=$(node "$OPS/btc.mjs" address "$(val OKEY)" tb) || return 1
  keep LOCK_ADDRESS "$lockaddr"
  txid=$(sent_to "$(payer_cli)" "$lockaddr") || return 1
  if [ -z "$txid" ]; then
    out=$(BITCOIN_CLI="$(payer_cli)" CHANGE_ADDRESS="$(payer_address)" FEE_RATE=2 as asker "$OPS/pay-bitcoind.sh" "$(val OKEY)" tb) || { echo "$out"; return 1; }
    echo "$out"; txid=$(awk '/^txid/{print $2}' <<<"$out")
  else
    echo "the wallet has paid $lockaddr already"
  fi
  [[ "$txid" =~ ^[0-9a-f]{64}$ ]] || return 1
  keep TXID "$txid"; keep PAID_AT "$(date -u +%s)"
  echo "payment $txid to $lockaddr"
}
# Zero means "not issued". A failed read must never look like an issuance.
issued_id() {
  local key id
  key=$(val OKEY) || return 1
  id=$(c "$GATE" "nftOf(bytes32)(uint256)" "$key") || return 1
  id=${id%% *} # cast annotates large integers
  [[ "$id" =~ ^(0|[1-9][0-9]*)$ ]] || return 1
  echo "$id"
}
# the payment's id as the gate makes it: keccak256(abi.encode(txid in Bitcoin's internal byte order, vout))
pay_id() {
  local internal encoded
  [[ "$1" =~ ^[0-9a-f]{64}$ && "$2" =~ ^[0-9]+$ ]] || return 1
  internal=$(printf '%s' "$1" | fold -w2 | tac | tr -d '\n')
  [[ "$internal" =~ ^[0-9a-f]{64}$ ]] || return 1
  encoded=$(cast abi-encode 'f(bytes32,uint256)' "0x$internal" "$2") || return 1
  [[ "$encoded" =~ ^0x[0-9a-f]{128}$ ]] || return 1
  cast keccak "$encoded"
}
# A PAYID can be saved from show.sh's proof output before the gate accepts it.
# Only a full zero tuple means absent. Never turn a failed read into permission to send.
# As in reconcile_issue, read static ABI words without cast's decimal annotations.
show_state() {
  local payment key txid raw fields since hash vout expected relay current
  SHOW_STATE=unknown
  if [ "$#" = 1 ]; then payment=$1; else payment=$(val PAYID) || return 1; fi
  key=$(val OKEY) && txid=$(val TXID) || return 1
  [[ "$payment" =~ ^0x[0-9a-f]{64}$ && "$txid" =~ ^[0-9a-f]{64}$ && "$key" =~ ^0x[0-9a-fA-F]{64}$ ]] || return 1
  raw=$(c "$GATE" "pendingOf(bytes32)" "$payment") || return 1
  [[ ${#raw} -eq 642 && "$raw" =~ ^0x[0-9a-fA-F]+$ ]] || { echo "invalid pendingOf response"; return 1; }
  if [[ "$raw" =~ ^0x0+$ ]]; then SHOW_STATE=absent; return 0; fi
  fields=$(python3 -I -c '
import re, sys
raw, txid, key, sats = sys.argv[1:]
to, at, height, since, vout, amount, output, block, _, tx = re.findall(".{64}", raw[2:].lower())
if not (0 < int(to,16) < 2**160 and 0 < int(at,16) < 2**48 and int(height,16) < 2**64
        and 0 < int(since,16) < 2**64 and int(vout,16) < 2**32 and 0 < int(amount,16) == int(sats) < 2**64
        and int(block,16) and int(output,16) and "0x"+output == key.lower() and bytes.fromhex(tx)[::-1].hex() == txid):
    sys.exit("pending payment does not match this run")
print("0x"+since, "0x"+block, int(vout,16))
' "$raw" "$txid" "$key" "$SATS") || return 1
  read -r since hash vout <<<"$fields" || return 1
  expected=$(pay_id "$txid" "$vout") || return 1
  [ "$expected" = "$payment" ] || { echo "pending outpoint disagrees with PAYID"; return 1; }
  relay=$(c "$LOCKS" "relay()(address)") || return 1
  [[ "$relay" =~ ^0x[0-9a-fA-F]{40}$ && "$relay" != "$ZERO20" ]] && same "$relay" "$RELAY" || {
    echo "cannot confirm the locks relay"; return 1;
  }
  current=$(c "$relay" "canonicalSince(bytes32)" "$hash") || return 1
  [[ "$current" =~ ^0x[0-9a-fA-F]{64}$ ]] || { echo "invalid canonicalSince response"; return 1; }
  # A block that returned to the relay has a different date too.
  same "$current" "$since" || fail "Interrupted: relay date changed for $payment. Check the original outpoint and gate history before recovery. Do not pay again."
  SHOW_STATE=pending
}
s_show() {
  local i out vout id
  for ((i = 0; i < 480; i++)); do
    id=$(issued_id) || return 1
    if [ "$id" != 0 ]; then echo "issued already"; return 0; fi
    if have PAYID; then
      show_state || return 1
      [ "$SHOW_STATE" = pending ] && return 0
    fi
    out=$(as deployer "$OPS/show.sh" "$(val OKEY)" "$(val TXID)" 2>&1)
    vout=$(sed -n 's/^payment in block [0-9]*, place [0-9]*, output \([0-9]*\),.*/\1/p' <<<"$out")
    if [ -n "$vout" ]; then
      save_payment "$(val TXID)" "$vout" || return 1
      echo "$out" | cut -c1-300
      for _ in 1 2 3 4 5 6; do
        show_state || return 1
        [ "$SHOW_STATE" = pending ] && { say "shown: payment id $(val PAYID)"; return 0; }
        sleep 10
      done
    fi
    [ $((i % 10)) = 0 ] && say "not shown yet (relay tip $(w "$RELAY" "tipHeight()(uint256)"), signet $($BITCOIN_CLI getblockcount)): $(tail -n 2 <<<"$out" | tr '\n' ' ' | cut -c1-200)"
    sleep 60
  done
  echo "the payment could not be shown in eight hours"; return 1
}
save_payment() {
  local payment
  payment=$(pay_id "$1" "$2") || return 1
  [[ "$payment" =~ ^0x[0-9a-f]{64}$ ]] || return 1
  if have PAYID; then
    [ "$(val PAYID)" = "$payment" ] || { echo "saved PAYID disagrees with the payment" >&2; return 1; }
  else
    keep PAYID "$payment" || return 1
  fi
}

# Anyone can finalize while the driver is down. The lock keeps its record
# even after burn. Read its eight static ABI words without cast's annotations.
reconcile_issue() {
  local id=$1 raw txid seed key vout expected
  [ "$id" != 0 ] || return 1
  if have NFT && [ "$(val NFT)" != "$id" ]; then echo "saved NFT disagrees with the gate" >&2; return 1; fi
  txid=$(val TXID) && seed=$(val SEED) && key=$(val OKEY) || return 1
  raw=$(c "$NFTC" "record(uint256)" "$id") || return 1
  vout=$(python3 -I -c '
import re, sys
raw, txid, seed, key, sats, cls = sys.argv[1:]
if not re.fullmatch("0x[0-9a-fA-F]{512}", raw) or not re.fullmatch("[0-9a-f]{64}", txid):
    sys.exit("invalid receipt or funding transaction")
tx, out, amount, _, lock_seed, output, _, kind = re.findall(".{64}", raw[2:].lower())
if (bytes.fromhex(tx)[::-1].hex() != txid or int(out, 16) >= 2**32
        or not 0 < int(amount, 16) == int(sats) < 2**64 or int(kind, 16) != int(cls)
        or "0x" + lock_seed != seed.lower() or "0x" + output != key.lower()
        or not int(lock_seed, 16) or not int(output, 16)):
    sys.exit("issued receipt does not match this run")
print(int(out, 16))
' "$raw" "$txid" "$seed" "$key" "$SATS" "$CLASS") || return 1
  # The NFT id also binds the output index to this network.
  expected=$(c "$NFTC" "idOf(bytes32,uint32)(uint256)" "${raw:0:66}" "$vout") || return 1
  [ "${expected%% *}" = "$id" ] || { echo "receipt outpoint does not match NFT $id" >&2; return 1; }
  save_payment "$txid" "$vout" || return 1
  have NFT || keep NFT "$id"
}

s_finalize() {
  local i out id payment
  for ((i = 0; i < 480; i++)); do
    id=$(issued_id) || return 1
    if [ "$id" != 0 ]; then
      reconcile_issue "$id" || return 1
      say "issued: NFT $id, payment $(val PAYID)"
      return 0
    fi
    payment=$(val PAYID) || { echo "missing PAYID after showing, check the original payment"; return 1; }
    show_state "$payment" || return 1
    if [ "$SHOW_STATE" = absent ]; then
      # Someone could have issued between the two reads. Reconcile before stopping.
      id=$(issued_id) || return 1
      if [ "$id" != 0 ]; then reconcile_issue "$id"; return $?; fi
      echo "No pending payment or NFT after showing. Check RPC sync and Shown/Expired history. Do not pay again."
      return 1
    fi
    # Simulate first. Waits, quarantine, depth and capacity can all change between polls.
    if out=$(cast call --rpc-url "$ETH_RPC_URL" "$GATE" "finalize(bytes32)" "$payment" 2>/dev/null); then
      [ "$out" = 0x ] || { echo "invalid finalize simulation response"; return 1; }
      out=$(as deployer "$OPS/finalize.sh" "$payment" 2>&1)
    else
      out="simulation refused or RPC unavailable, no submission. Rechecking the payment."
    fi
    [ $((i % 10)) = 0 ] && say "finalize: $(tail -n 3 <<<"$out" | tr '\n' ' ' | cut -c1-240)"
    sleep 45
  done
  echo "the NFT was not issued in six hours"; return 1
}
p_owner() { same "$(w "$NFTC" "ownerOf(uint256)(address)" "$(val NFT)")" "$1"; }
p_erc20() { [ "$(w "$(val ERC20)" "balanceOf(address)(uint256)" "$1")" -ge "$SATS" ]; }
p_units() { [ "$(w "$VAULT" "balanceOf(address,uint256)(uint256)" "$1" "$CLASS")" -ge "$SATS" ]; }
s_vault() {
  local asker; asker=$(addr asker)
  once vault-deposit p_owner "$VAULT" -- as asker "$OPS/vault-deposit.sh" "$(val NFT)" || return 1
  keep ERC20 "$(w "$VAULT" "wrapper(uint256)(address)" "$CLASS")"
  once vault-wrap p_erc20 "$asker" -- as asker "$OPS/vault-wrap.sh" "$SATS" || return 1
  have ERC20_BALANCE || keep ERC20_BALANCE "$(w "$(val ERC20)" "balanceOf(address)(uint256)" "$asker") of $(val ERC20) ($(c "$(val ERC20)" "symbol()(string)")) held by $asker at block $(blk)"
  say "the asker holds the ERC-20: $(val ERC20_BALANCE)"
  once vault-unwrap p_units "$asker" -- as asker "$OPS/vault-unwrap.sh" "$SATS" || return 1
  once vault-withdraw p_owner "$asker" -- as asker "$OPS/vault-withdraw.sh" "$(val NFT)" || return 1
}
p_burned() { [ "$(w "$GATE" "redeemKeyOf(bytes32)(bytes32)" "$(val SEED)")" != "$ZERO32" ]; }
s_burn() {
  ensure 3 40 p_burned -- as asker "$OPS/redeem-commit.sh" "$(val NFT)" "$G/redeem.secret" send || return 1
  [ -f "$G/redeem.secret" ] || { echo "the lock is burned and $G/redeem.secret is not there"; return 1; }
  have BURN_SEEN || keep BURN_SEEN "$(blk)"
  say "burned: the gate holds the key $(w "$GATE" "redeemKeyOf(bytes32)(bytes32)" "$(val SEED)") (seen at block $(val BURN_SEEN))"
}
s_inputs() {
  local i cons rc
  [ -f "$G/burn.inputs" ] && return 0
  for ((i = 0; i < 45; i++)); do
    for cons in $CONS_RPCS; do
      echo "\$ taxis-gate-host inputs --elf <the Sepolia ELF> --consensus-rpc $cons --execution-rpc $ETH_RPC_URL --pool $GATE --seed $(val SEED) --key <secret file> --save $G/burn.inputs"
      ( cd "$G" && "$GATE_HOST" inputs --elf "$GATE_ELF" --consensus-rpc "$cons" --execution-rpc "$ETH_RPC_URL" --pool "$GATE" --seed "$(val SEED)" --key "$G/redeem.secret" --save "$G/burn.inputs" ) > "$L/gate-inputs.log" 2>&1
      rc=$?
      cut -c1-300 "$L/gate-inputs.log" | tail -n 6
      [ $rc = 0 ] && [ -f "$G/burn.inputs" ] && { say "inputs saved with $cons: $(wc -c < "$G/burn.inputs") bytes"; return 0; }
    done
    say "the inputs could not be saved yet (the burn's block must be finalized): again in two minutes"
    sleep 120
  done
  echo "the inputs could not be saved in ninety minutes"; return 1
}
s_execute() {
  heavy gate-execute "$GATE_HOST" execute --elf "$GATE_ELF" --load "$G/burn.inputs" --key "$G/redeem.secret" || { tail -n 5 "$L/gate-execute.log" | cut -c1-300; return 1; }
  grep '^EXECUTE' "$L/gate-execute.log" | cut -c1-300
  keep CYCLES "$(sed -n 's/^EXECUTE exit=0 cycles=\([0-9]*\).*/\1/p' "$L/gate-execute.log")"
}
s_gate_proof() {
  local header nonce n=0 wk core rec envs
  [ -f "$G/gate-groth16.proof.json" ] && grep -qs '^PROVED groth16' "$L"/gate-proof-*.log && return 0
  header=$(c "$GATE" "header(bytes32)(bytes)" "$(val SEED)") || return 1
  "$POOLNONCE_TOOL" "$header" > "$G/poolnonce.out" || return 1
  cat "$G/poolnonce.out"
  nonce=$(awk '/^NONCE/{print $2}' "$G/poolnonce.out")
  for wk in $PROOF_WORKERS; do
    n=$((n + 1)); rm -f "$G/gate-groth16.proof.json"
    envs=(env -u RUST_MIN_STACK SP1_CIRCUIT_MODE=dev)
    if [ "$wk" != - ]; then core=${wk%,*}; rec=${wk#*,}; envs+=(SP1_WORKER_NUM_CORE_WORKERS="$core" SP1_WORKER_NUM_RECURSION_PROVER_WORKERS="$rec"); fi
    wait_mem 100 || { echo "100 GB of memory did not come free in two hours"; return 1; }
    say "gate proof, try $n: workers $wk; $(awk '/^MemAvailable/{print int($2 / 1048576)}' /proc/meminfo) GB available; cycles $(val CYCLES)"
    if ( cd "$G" && heavy "gate-proof-$n" "${envs[@]}" "$GATE_HOST" groth16 --elf "$GATE_ELF" --load "$G/burn.inputs" --key "$G/redeem.secret" --nonce "$nonce" --other-groth16-key ) \
       && [ -f "$G/gate-groth16.proof.json" ] && grep -q '^PROVED groth16' "$L/gate-proof-$n.log"; then
      grep -v '^\s*$' "$L/gate-proof-$n.log" | cut -c1-300 | tail -n 5; return 0
    fi
    grep -v '^\s*$' "$L/gate-proof-$n.log" | cut -c1-300 | tail -n 8
  done
  echo "the gate proof was not made with any of the worker settings ($PROOF_WORKERS): the peaks are in $L/gate-proof-*.time and .mem"; return 1
}
s_export() {
  ( cd "$G" && python3 -I -c '
import json
g = json.load(open("gate-groth16.proof.json"))["proof"]["Groth16"]
json.dump({"public_inputs": g["public_inputs"]}, open("public_inputs.json", "w"), indent=1)
open("raw.hex", "w").write(g["raw_proof"])
print("public inputs", g["public_inputs"])' && "$EXPORT_TOOL" "$TAXIS_VK_BIN" raw.hex > export-proof.txt ) || return 1
  echo "export-proof.txt: $(wc -l < "$G/export-proof.txt") lines"
  [ -s "$G/export-proof.txt" ]
}
s_open() {
  local who slot d files=() okey
  [ "$MODE" = toy ] && { echo "mode toy: the files are encrypted to the test statement, and no gate proof opens them. The run ends here."; keep DONE "toy mode: ended after the gate proof at $(now)"; feeder_down; pub_down; exit 0; }
  pub_up; okey=$(val OKEY)
  if [ -s "$RT/redeem/slot0/share.lock.key" ]; then
    echo "opened already: $RT/redeem/slot0/share.lock.key is there"; keep KEY_FILE_OF_LOCK "$RT/redeem/slot0/share.lock.key"; return 0
  fi
  for who in $MAKERS_WHO; do
    slot=$(slot_of_who "$who") || return 1
    d=$RT/redeem/slot$slot
    rm -rf "$d"
    as asker "$OPS/checker-fetch.sh" "$(val SEED)" "$slot" "$d" || return 1
    as asker "$OPS/open-prep.sh" "$(val SEED)" "$slot" "$d/checked.bin" "$d/share.lock" || return 1
    files[$slot]=$d/share.lock
  done
  wait_mem 100 || return 1
  heavy open "$TAXIS_TOOL" open --output-key "${okey#0x}" --vk-bin "$TAXIS_VK_BIN" "$G/export-proof.txt" "$G/gate-groth16.proof.json" "${files[@]}"
  cut -c1-300 "$L/open.log" | tail -n 12
  [ -s "${files[0]}.key" ] || return 1
  keep KEY_FILE_OF_LOCK "${files[0]}.key"
  echo "the lock's key is in ${files[0]}.key (mode $(stat -c %a "${files[0]}.key"), $(wc -c < "${files[0]}.key") bytes; never printed)"
}
# A wallet send is only a candidate. Match its inputs against the payment shown in
# step 13, including the output index. Use one verbose reply for both facts.
# Return 2 for a missing RPC reply or a transaction still waiting for a block.
check_spend() {
  local wallet=$1 txid funding payment reply fields conf height vout id
  txid=$(val SPEND_TXID) && funding=$(val TXID) && payment=$(val PAYID) || return 1
  [[ "$txid" =~ ^[0-9a-f]{64}$ && "$funding" =~ ^[0-9a-f]{64}$ && "$payment" =~ ^0x[0-9a-f]{64}$ ]] || return 1
  reply=$($BITCOIN_CLI -rpcwallet="$wallet" gettransaction "$txid" false true) || return 2
  fields=$(python3 -I -c '
import json, sys
tx = json.load(sys.stdin)
decoded = tx["decoded"]
if tx["txid"] != sys.argv[1] or decoded["txid"] != sys.argv[1]:
    sys.exit("unexpected spend transaction")
conf = tx["confirmations"]
height = tx.get("blockheight", 0)
if type(conf) is not int or conf < 0 or type(height) is not int or (conf and height <= 0):
    sys.exit("conflicted spend or invalid confirmation data")
if not isinstance(decoded["vin"], list):
    sys.exit("invalid spend inputs")
outputs = [i["vout"] for i in decoded["vin"] if i["txid"] == sys.argv[2]]
if not outputs or any(type(n) is not int or not 0 <= n < 2**32 for n in outputs):
    sys.exit("spend does not reference the funding transaction")
print(conf, height, *outputs)
' "$txid" "$funding" <<<"$reply") || return 1
  # The parser emits decimal integers only.
  set -- $fields
  conf=$1; height=$2; shift 2
  for vout in "$@"; do
    id=$(pay_id "$funding" "$vout") || return 1
    if [ "$id" = "$payment" ]; then
      [ "$conf" -ge 1 ] || return 2
      say "spend $txid confirmed in block $height ($conf confirmation(s)), input $funding:$vout"
      return 0
    fi
  done
  echo "spend $txid does not consume the payment shown to the gate" >&2
  return 1
}

wait_spend() {
  local i
  for ((i = 0; i < 360; i++)); do
    check_spend "$1" && return 0
    [ "$?" = 2 ] || return 1
    sleep 60
  done
  echo "could not confirm the lock's spend in six hours"
  return 1
}

s_spend() {
  local wallet cli out got dest txid since loaded
  cli=$BITCOIN_CLI; wallet=rt-lock-$(val SEED | cut -c3-10)
  [[ "$(val TXID)" =~ ^[0-9a-f]{64}$ && "$(val PAYID)" =~ ^0x[0-9a-f]{64}$ ]] || {
    echo "missing or invalid payment record from steps 12 and 13" >&2; return 1
  }
  if have SPEND_TXID; then
    # An interruption after unload can precede the step marker. The payer
    # receives the sweep and can check it without reopening the lock wallet.
    loaded=$($cli listwallets) || return 1
    loaded=$(python3 -I -c 'import json,sys
wallets=json.load(sys.stdin)
if not isinstance(wallets,list): sys.exit(1)
print(int(sys.argv[1] in wallets))' "$wallet" <<<"$loaded") || return 1
    if [ "$loaded" = 0 ]; then wait_spend "$PAYER_WALLET"; return $?; fi
  fi
  since=$(( $(val PAID_AT 2>/dev/null || date -u +%s) - 7200 ))
  out=$(KIND=tr BITCOIN_CLI="$cli" "$OPS/sepolia/signet-wallet.sh" "$(val KEY_FILE_OF_LOCK)" "$wallet" "$since" 2>&1) || { echo "$out"; return 1; }
  echo "$out"
  got=$(awk '/^address/{print $2}' <<<"$out")
  [ "$got" = "$(val LOCK_ADDRESS)" ] || { echo "the wallet made from the opened key has the address $got, and the lock's is $(val LOCK_ADDRESS)"; return 1; }
  say "the opened key's taproot address is the lock's address: $got"
  if ! have SPEND_TXID; then
    txid=$(sent_to "$cli -rpcwallet=$wallet") || return 1
    if [ -z "$txid" ]; then
      dest=$(payer_address); [ -n "$dest" ] || return 1
      out=$(BITCOIN_CLI="$cli" "$OPS/spend-bitcoind.sh" "$wallet" "$dest" 2 2>&1) || { echo "$out"; return 1; }
      echo "$out"; txid=$(awk '/^txid/{print $2}' <<<"$out")
    fi
    [[ "$txid" =~ ^[0-9a-f]{64}$ ]] || return 1
    keep SPEND_TXID "$txid" || fail "could not save spend $txid; reconcile wallet history before restarting"
  fi
  wait_spend "$wallet" || return 1
  $cli unloadwallet "$wallet" > /dev/null 2>&1 && echo "wallet $wallet unloaded (its folder holds the spent lock's key: delete it)"
}

# ---- the run
say "run starts: config $cfg, mode $MODE, pid $$"
adopt
step 00-tools s_tools
step 01-deploy s_deploy
chain_names || fail "the gate's contracts could not be read"
have 14-finalize.done || feeder_up
step 03-optin s_optin
step 04-ask-draw s_ask_draw
step 06-make s_make
step 07-prove s_prove
step 08-send s_send
step 09-vouch s_vouch
step 10-list s_list
step 11-reserve s_reserve
step 12-pay s_pay
step 13-show s_show
if have 14-finalize.done; then
  STEP=14-finalize
  issued=$(issued_id) && reconcile_issue "$issued" || fail "cannot reconcile the issued NFT with the funding payment"
fi
step 14-finalize s_finalize
feeder_down
step 15-vault s_vault
step 16-burn s_burn
step 17-inputs s_inputs
step 18-execute s_execute
step 19-gate-proof s_gate_proof
step 20-export s_export
step 21-open s_open
# A stop after the step marker but before DONE leaves only a read to repeat.
if have 22-spend.done; then
  STEP=22-spend
  check_spend "$PAYER_WALLET" || fail "cannot reconfirm the saved spend against the funding output"
fi
step 22-spend s_spend
pub_down
keep DONE "ended well at $(now): lock $(val SEED), paid in $(val TXID), ERC-20 $(val ERC20), burned, opened, spent in $(val SPEND_TXID)"
say "DONE: $(val DONE)"
