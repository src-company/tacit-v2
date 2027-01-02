"""Run the actual rehearsal driver from issuance or step 22 with offline command fixtures."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

DRIVER = Path(__file__).with_name("redeem-test.sh").resolve()
FUND = bytes(range(32)).hex()
SPEND = "ab" * 32
WALLET = "rt-lock-12345678"

# Never source a run config or use a node, key, or wallet. Only local cast
# encoding and hashing use the real tool. Skip unrelated steps.
CONFIG = r"""
OPS=$RT
BITCOIN_CLI=fixture
ETH_RPC_URL=unused
PAYER_WALLET=payer
KEEPALIVE=$RT/keepalive
KEYS=$RT
RELAY=0x1111111111111111111111111111111111111111
setsid() { return 0; }
flock() { return 0; }
sleep() { if [ "$1" = 240 ]; then exit 0; fi; }
cast() {
  case "$1" in
    call)
      case "$5" in
        nftOf*) cat "$RT/issued" ;;
        pendingOf*)
          [ "$5" = 'pendingOf(bytes32)' ] || exit 91
          [ "$6" = "$(cat "$RT/state/PAYID")" ] || exit 91
          if [ -f "$RT/race" ]; then echo 101 > "$RT/issued"; fi
          cat "$RT/pending" ;;
        relay*) echo "$RELAY" ;;
        canonicalSince*)
          [ "$4" = "$RELAY" ] && [ "$6" = "0x$(printf '%064x' 11)" ] || exit 91
          cat "$RT/since" ;;
        finalize*)
          echo simulate >> "$RT/actions"
          if [ -f "$RT/wait" ]; then
            cat "$RT/wait" >&2
            mv "$RT/wait" "$RT/waited"
            return 1
          fi
          if [ -e "$RT/bad-simulation" ]; then echo 0x00; else echo 0x; fi ;;
        record*) cat "$RT/record" ;;
        idOf*) [ "$7" = 7 ] && echo "101 [1.01e2]" ;;
        *) echo 1 ;;
      esac ;;
    block-number) echo 1 ;;
    abi-encode|keccak) command cast "$@" ;;
    *) exit 91 ;;
  esac
}
# macOS has no tac by default.
tac() { python3 -I -c 'import sys; sys.stdout.writelines(reversed(sys.stdin.readlines()))'; }
fixture() {
  echo "$*" >> "$RT/calls"
  case "$1" in
    listwallets) cat "$RT/wallets"; return ;;
    unloadwallet) return 0 ;;
  esac
  case "$2" in
    listtransactions) cat "$RT/history" ;;
    getaddressesbylabel) echo '"fixture": {' ;;
    gettransaction)
      [ "$3 $4 $5" = "$SPEND false true" ] || exit 92
      if [ -e "$RT/first" ]; then
        mv "$RT/first" "$RT/used"
        [ -s "$RT/used" ] || return 1
        cat "$RT/used"
      else
        cat "$RT/reply"
      fi ;;
    *) exit 93 ;;
  esac
}
"""


class Spend(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.state = self.root / "state"
        self.state.mkdir()
        for line in DRIVER.read_text().splitlines():
            if line.startswith("step ") and not line.startswith("step 22-"):
                (self.state / (line.split()[1] + ".done")).touch()
        (self.root / "config").write_text(CONFIG)
        for script, result in [("sepolia/signet-wallet.sh", "address mock"),
                               ("spend-bitcoind.sh", "txid " + SPEND)]:
            f = self.root / script
            f.parent.mkdir(exist_ok=True)
            f.write_text('#!/bin/sh\necho "$0" >> "$RT/calls"\necho "' + result + '"\n')
            f.chmod(0o700)
        self.write("wallets", [WALLET])
        self.write("history", [])
        self.vin = [{"txid": FUND, "vout": 7}]
        self.reply = dict(txid=SPEND, confirmations=1, blockheight=42,
                          decoded=dict(txid=SPEND, vin=self.vin))
        # Compute the gate ID independently of the driver's pay_id function.
        data = bytes.fromhex(FUND)[::-1] + (7).to_bytes(32, "big")
        payment = subprocess.check_output(["cast", "keccak", "0x" + data.hex()], text=True).strip()
        self.payment = payment
        seed, key = "12345678" * 8, "ab" * 32
        self.words = [bytes.fromhex(FUND)[::-1].hex(), f"{7:064x}", f"{10000:064x}",
                      f"{42:064x}", seed, key, "cd" * 32, f"{1:064x}"]
        (self.root / "issued").write_text("101 [1.01e2]")
        self.pending = [f"{n:064x}" for n in [1, 2, 50, 4, 7, 10000]] + [
            key, f"{11:064x}", "0"*64, self.words[0]]
        (self.root / "pending").write_text("0x" + "".join(self.pending))
        (self.root / "since").write_text(f"0x{4:064x}")
        self.actions = self.root / "actions"
        self.actions.touch()
        self.record()
        for name, value in dict(TXID=FUND, PAYID=payment, SEED="0x" + seed, ERC20="token",
                                GATE="gate", OKEY="0x" + key, NFT="101",
                                LOCK_ADDRESS="mock", KEY_FILE_OF_LOCK="unused").items():
            (self.state / name).write_text(value)

    def record(self):
        (self.root / "record").write_text("0x" + "".join(self.words))

    def write(self, name, value):
        (self.root / name).write_text(json.dumps(value))

    def saved(self, marker=False):
        (self.state / "SPEND_TXID").write_text(SPEND)
        if marker:
            (self.state / "22-spend.done").touch()

    def run_driver(self, success, sends=0):
        self.write("reply", self.reply)
        (self.root / "calls").write_text("")
        result = subprocess.run(["bash", str(DRIVER), str(self.root / "config")],
                                cwd=self.root, timeout=20, capture_output=True,
                                env=dict(PATH=os.environ["PATH"], RT=str(self.root), SPEND=SPEND))
        log = (self.root / "logs/driver.log").read_text()
        calls = (self.root / "calls").read_text()
        self.assertEqual(calls.count("spend-bitcoind.sh"), sends, log)
        self.assertEqual(result.returncode, 0 if success else 1, log)
        self.assertEqual((self.state / "DONE").exists(), success, log)
        self.assertEqual((self.state / "FAILED").exists(), not success, log)
        return calls

    def test_new_spend_waits_for_confirmation(self):
        self.write("first", dict(self.reply, confirmations=0))
        calls = self.run_driver(True, sends=1)
        self.assertEqual(calls.count("gettransaction"), 2)
        self.assertEqual((self.state / "SPEND_TXID").read_text().strip(), SPEND)

    def test_history_wrong_output(self):
        self.write("history", [dict(category="send", txid=SPEND)])
        self.vin[0]["vout"] = 0
        self.run_driver(False)

    def test_saved_other_transaction(self):
        self.saved()
        self.vin[0]["txid"] = "cd" * 32
        self.run_driver(False)

    def test_saved_multiple_inputs_and_transient_rpc_error(self):
        self.saved()
        self.vin.insert(0, dict(txid=FUND, vout=0))
        (self.root / "first").touch()
        calls = self.run_driver(True)
        self.assertEqual(calls.count("gettransaction"), 2)

    def test_after_unload(self):
        self.saved()
        self.write("wallets", [])
        calls = self.run_driver(True)
        self.assertIn("-rpcwallet=payer gettransaction", calls)
        self.assertNotIn("signet-wallet", calls)

    def test_after_step_marker(self):
        self.saved(marker=True)
        calls = self.run_driver(True)
        self.assertEqual(calls.splitlines(), [f"-rpcwallet=payer gettransaction {SPEND} false true"])

    def test_marker_without_id(self):
        (self.state / "22-spend.done").touch()
        self.assertEqual(self.run_driver(False), "")

    def test_marker_requires_confirmation(self):
        self.saved(marker=True)
        self.reply["confirmations"] = 0
        self.run_driver(False)

    def test_conflicted(self):
        self.saved()
        self.reply["confirmations"] = -1
        self.run_driver(False)

    def test_wrong_decoded_id(self):
        self.saved(marker=True)
        self.reply["decoded"]["txid"] = "cd" * 32
        self.run_driver(False)

    def test_marker_wrong_output(self):
        self.saved(marker=True)
        self.vin[0]["vout"] = 6
        self.run_driver(False)

    def test_marker_missing_reply(self):
        self.saved(marker=True)
        (self.root / "first").touch()
        self.run_driver(False)

    def test_saved_missing_inputs(self):
        self.saved()
        self.reply.pop("decoded")
        self.run_driver(False)

    def test_history_exact_match(self):
        self.write("history", [dict(category="send", txid=SPEND)])
        self.run_driver(True)

    def test_failed_spend_id_write_stops_without_retry(self):
        (self.state / "SPEND_TXID.tmp").mkdir()
        self.run_driver(False, sends=1)

    def resume_show(self):
        for name in ("13-show.done", "14-finalize.done", "PAYID", "NFT"):
            (self.state / name).unlink()

    def test_issued_while_down(self):
        self.resume_show()
        self.saved()
        self.run_driver(True)
        self.assertEqual((self.state / "PAYID").read_text().strip(), self.payment)
        self.assertEqual((self.state / "NFT").read_text().strip(), "101")

    def test_normal_show_and_finalize(self):
        self.resume_show()
        (self.root / "issued").write_text("0")
        for name, body in [
            ("show", 'echo "payment in block 50, place 1, output 7, 10000 sats; relay tip 55"'),
            ("finalize", 'echo 101 > "$RT/issued"'),
        ]:
            f = self.root / (name + ".sh")
            f.write_text("#!/bin/sh\n" + body + "\n")
            f.chmod(0o700)
        self.saved()
        self.run_driver(True)
        self.assertEqual((self.state / "PAYID").read_text().strip(), self.payment)

    def pending_run(self, marker=True):
        (self.state / "14-finalize.done").unlink()
        (self.state / "NFT").unlink()
        if not marker:
            (self.state / "13-show.done").unlink()
        (self.root / "issued").write_text("0")
        self.saved()
        for name in ("show", "finalize"):
            f = self.root / (name + ".sh")
            f.write_text(f'#!/bin/sh\necho {name} >> "$RT/actions"\necho 101 > "$RT/issued"\n')
            f.chmod(0o700)

    def stopped(self):
        self.assertEqual(self.run_driver(False), "")
        self.assertEqual(self.actions.read_text(), "")
        self.assertEqual((self.state / "TXID").read_text(), FUND)
        self.assertEqual((self.state / "PAYID").read_text(), self.payment)
        self.assertFalse((self.state / "14-finalize.done").exists())

    def test_interrupted_after_marker_and_recovered_externally(self):
        self.pending_run()
        (self.root / "since").write_text("0x" + "0"*64)
        self.stopped()
        self.assertIn("Interrupted", (self.state / "FAILED").read_text())
        self.assertTrue((self.state / "13-show.done").exists())
        # The same payment was shown again, with a new canonical date.
        self.pending[3] = f"{8:064x}"
        (self.root / "since").write_text("0x" + self.pending[3])
        (self.root / "pending").write_text("0x" + "".join(self.pending))
        (self.state / "FAILED").unlink()
        self.run_driver(True)
        self.assertEqual(self.actions.read_text().splitlines(), ["simulate", "finalize"])

    def test_returned_block_before_marker(self):
        self.pending_run(marker=False)
        (self.root / "since").write_text(f"0x{8:064x}")
        self.stopped()
        self.assertIn("Interrupted", (self.state / "FAILED").read_text())
        self.assertFalse((self.state / "13-show.done").exists())

    def test_absent_after_marker(self):
        self.pending_run()
        (self.root / "pending").write_text("0x" + "0"*640)
        self.stopped()
        self.assertIn("No pending payment", (self.root / "logs/driver.log").read_text())

    def test_issued_between_reads(self):
        self.pending_run()
        (self.root / "race").touch()
        (self.root / "pending").write_text("0x" + "0"*640)
        self.run_driver(True)
        # The second issuance read must catch the race within this attempt.
        self.assertNotIn("step 14-finalize (try", (self.root / "logs/driver.log").read_text())
        self.assertEqual(self.actions.read_text(), "")
        self.assertEqual((self.state / "NFT").read_text().strip(), "101")

    def test_failed_pending_read_before_marker(self):
        self.pending_run(marker=False)
        (self.root / "pending").unlink()
        self.stopped()

    def test_malformed_pending_before_marker(self):
        self.pending_run(marker=False)
        (self.root / "pending").write_text("0x00")
        self.stopped()

    def test_bad_relay_read(self):
        self.pending_run()
        (self.root / "since").write_text("")
        self.stopped()
        self.assertNotIn("Interrupted", (self.state / "FAILED").read_text())

    def test_wrong_pending_outpoint(self):
        self.pending_run()
        self.pending[4] = f"{8:064x}"
        (self.root / "pending").write_text("0x" + "".join(self.pending))
        self.stopped()

    def test_normal_wait_before_issue(self):
        self.pending_run(marker=False)
        (self.root / "wait").write_text("TooSoon")
        self.run_driver(True)
        self.assertEqual(self.actions.read_text().splitlines(), ["simulate", "simulate", "finalize"])

    def test_candidate_before_marker_can_still_be_shown(self):
        self.pending_run(marker=False)
        (self.root / "pending").rename(self.root / "accepted")
        (self.root / "pending").write_text("0x" + "0"*640)
        (self.root / "show.sh").write_text(
            '#!/bin/sh\n[ "$2" = "' + FUND + '" ] || exit 1\n'
            'echo show >> "$RT/actions"\nmv "$RT/accepted" "$RT/pending"\n'
            'echo "payment in block 50, place 1, output 7, 10000 sats; relay tip 55"\n')
        self.run_driver(True)
        self.assertEqual(self.actions.read_text().splitlines(), ["show", "simulate", "finalize"])

    def test_malformed_simulation_never_submits(self):
        self.pending_run()
        (self.root / "bad-simulation").touch()
        self.run_driver(False)
        self.assertEqual(self.actions.read_text().splitlines(), ["simulate"]*3)
        self.assertFalse((self.state / "14-finalize.done").exists())

    def test_wrong_pending_identity(self):
        self.pending_run()
        for index in (0, 3, 5, 6, 7, 9):
            with self.subTest(index=index):
                words = self.pending.copy()
                words[index] = "0"*64 if index in (0, 3, 7) else f"{19:064x}"
                (self.root / "pending").write_text("0x" + "".join(words))
                self.stopped()
                (self.state / "FAILED").unlink()

    def test_empty_finalization_read(self):
        self.resume_show()
        (self.state / "13-show.done").touch()
        (self.root / "issued").write_text("")
        self.assertEqual(self.run_driver(False), "")
        self.assertFalse((self.state / "14-finalize.done").exists())
        self.assertFalse((self.state / "NFT").exists())

    def test_failed_issuance_read(self):
        self.resume_show()
        (self.root / "issued").unlink()
        self.assertEqual(self.run_driver(False), "")
        for name in ("13-show.done", "14-finalize.done", "NFT", "PAYID"):
            self.assertFalse((self.state / name).exists())

    def test_missing_payment_after_burn(self):
        (self.state / "PAYID").unlink()
        self.saved(marker=True)
        self.run_driver(True)
        self.assertEqual((self.state / "PAYID").read_text().strip(), self.payment)

    def test_conflicting_payment(self):
        bad = "0x" + "ff" * 32
        (self.state / "PAYID").write_text(bad)
        self.assertEqual(self.run_driver(False), "")
        self.assertEqual((self.state / "PAYID").read_text(), bad)

    def test_conflicting_nft(self):
        (self.state / "NFT").write_text("102")
        self.assertEqual(self.run_driver(False), "")

    def test_wrong_receipt(self):
        (self.state / "PAYID").unlink()
        for i in (0, 1, 2, 4, 5, 7):
            with self.subTest(word=i):
                old = self.words[i]
                self.words[i] = f"{9:064x}"
                self.record()
                self.assertEqual(self.run_driver(False), "")
                self.assertFalse((self.state / "PAYID").exists())
                (self.state / "FAILED").unlink()
                self.words[i] = old

    def test_failed_payment_write(self):
        self.resume_show()
        (self.state / "PAYID.tmp").mkdir()
        self.assertEqual(self.run_driver(False), "")
        self.assertFalse((self.state / "14-finalize.done").exists())

    def test_missing_payment_and_incomplete_record(self):
        (self.root / "record").write_text("0x00")
        (self.state / "PAYID").unlink()
        self.assertEqual(self.run_driver(False), "")


if __name__ == "__main__":
    unittest.main()
