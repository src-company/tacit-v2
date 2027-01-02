"""Offline orchestration tests. The simulated checker never verifies a real proof."""
import contextlib
import hashlib
import io
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import preburn as p


def h(n):
    return f"0x{n:064x}"


def address(n):
    return f"0x{n:040x}"


# Fixed keccak256 vectors for the fixture metadata followed by SHA256(proof).
NOTES = ["0x3bf7d87267f4e74204a6a3388e393a48823014210f009127969774afa58e84c9",
         "0xed6416a118f8909fd9c6495dabc5aa2317b8f53fe1f9a280e4c0fd26aa6b72c2"]


class Files(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.checked = []
        self.chain_id = "1"
        self.hashes = {}
        self.data = {
            "ownerOf": [address(1)], "record": [h(1), 0, 1, 1, h(2), h(3), h(4), 1],
            "outputKeyOf": [h(3)], "redeemKeyOf": [p.ZERO],
            "lockOf": [2, 1, 2, address(2), h(5)],
            "membersOf": [[address(3), address(4)], [address(5), address(6)], [h(6), h(7)]],
            "countOf": [2], "shareCount": [2], "header": ["0x1234"], "CHECK_VKEY": [h(8)],
            "noteOf0": [NOTES[0]], "noteOf1": [NOTES[1]], "shares0": [h(11), 2], "shares1": [h(12), 3],
        }
        for i in range(2):
            folder = self.root / str(i)
            folder.mkdir()
            (folder / "checked.bin").write_bytes(bytes([2+i]) + (11+i).to_bytes(32, "big") + bytes(1008))
            (folder / "proof.bin").write_bytes(bytes(512))
            (folder / "share.lock").write_bytes(b"fixture")
            packed = (folder / "checked.bin").read_bytes() + hashlib.sha256(bytes(512)).digest()
            self.hashes["0x" + packed.hex()] = NOTES[i]
        self.digest = h(13)
        self.answer = None

    def chain(self, height, contract, sig, returns, *args):
        self.assertEqual(height, 42)
        name = sig.split("(")[0]
        expected = p.NFT if name in ("ownerOf", "record") else (
            p.GATE if name in ("outputKeyOf", "redeemKeyOf", "shareCount", "header", "shares") else p.DRAW)
        self.assertEqual(contract, expected)
        if expected == p.NFT:
            self.assertEqual(args, (77,))
        elif name != "CHECK_VKEY":
            self.assertEqual(args[0], h(2))
        if name in ("shares", "noteOf"):
            name += str(args[1])
        return self.data[name]

    def command(self, tool, cmd, *args):
        if tool == "cast":
            if cmd == "chain-id":
                return self.chain_id
            if cmd == "keccak":
                return self.hashes.get(args[0], h(100))
            self.assertEqual(cmd, "block")
            return json.dumps({"number": "0x2a", "hash": self.digest})
        self.assertEqual((tool, cmd), (p.TOOL, "check-share"))
        i = len(self.checked)
        self.checked.append(i)
        folder = self.root / str(i)
        self.assertEqual(args, ("--vk-bin", p.VK, "--check-vkey", h(8), "--pool-header", "0x1234",
                                "--slot", str(i), "--maker", address(3+i), "--beacon", h(5),
                                "--commitment", h(6+i), folder/"checked.bin", folder/"proof.bin", folder/"share.lock"))
        if self.answer and i == 1:
            return self.answer()
        return f"{h(2)} {i} {NOTES[i]}"

    def verify(self):
        self.checked.clear()
        self.output = io.StringIO()
        with patch.object(p, "call", self.chain), patch.object(p, "run", self.command), contextlib.redirect_stdout(self.output):
            p.verify(77, self.root)

    def reject(self):
        with self.assertRaises(ValueError):
            self.verify()
        self.assertNotIn("Maker files verified", self.output.getvalue())

    def test_all_slots(self):
        self.verify()
        self.assertEqual(self.checked, [0, 1])
        self.assertIn("verified for all 2", self.output.getvalue())

    def test_bad_chain(self):
        for key, value in [
            ("header", ["0x1"]),
            ("membersOf", [[address(3)] * 2, [address(5), address(6)], [h(6), h(7)]]),
            ("ownerOf", [address(0)]), ("outputKeyOf", [h(99)]), ("redeemKeyOf", [h(1)]),
            ("lockOf", [1, 1, 2, address(2), h(5)]), ("countOf", [1]), ("shareCount", [3]),
            ("membersOf", [[], [], []]), ("noteOf1", [p.ZERO]), ("shares1", [h(11), 3]),
            ("shares0", [h(11), 3]), ("CHECK_VKEY", [p.ZERO]),
        ]:
            with self.subTest(key=key), patch.dict(self.data, {key: value}):
                self.reject()
                self.assertFalse(self.checked)

    def test_invalid_point_prefix(self):
        self.data["shares1"] = [h(12), 4]
        with self.assertRaisesRegex(ValueError, "slot 1 missing gate point"):
            self.verify()

    def test_duplicate_share(self):
        self.data["shares1"] = [h(11), 3]
        with self.assertRaisesRegex(ValueError, "duplicate share"):
            self.verify()

    def test_bad_files(self):
        for name in ("share.lock", "checked.bin", "proof.bin"):
            path = self.root / "1" / name
            original = path.read_bytes()
            path.unlink()
            self.reject()
            path.symlink_to(self.root / "0" / name)
            self.reject()
            path.unlink()
            path.write_bytes(b"")
            self.reject()
            self.assertFalse(self.checked)
            path.write_bytes(original)

    def test_late_small_file_failure_before_any_full_check(self):
        for name in ("checked.bin", "proof.bin"):
            path = self.root / "1" / name
            original = path.read_bytes()
            path.write_bytes(original[:-1] + b"\x01")
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "slot 1 .*on-chain note"):
                self.verify()
            self.assertFalse(self.checked)
            path.write_bytes(original)

    def test_slot_directory_link(self):
        (self.root / "1").rename(self.root / "copy")
        (self.root / "1").symlink_to(self.root / "copy")
        self.reject()

    def test_chain_id(self):
        self.chain_id = "11155111"
        self.reject()

    def test_key_pin(self):
        with patch.object(p, "VK_HASH", "00" * 32):
            self.reject()
            self.assertFalse(self.checked)

    def test_block_number_and_rpc_format(self):
        with patch.object(p, "run", return_value=json.dumps({"number": 43, "hash": h(1)})):
            with self.assertRaisesRegex(ValueError, "unexpected block"):
                p.block(42)
        with patch.object(p, "run", return_value="0x"):
            with self.assertRaisesRegex(ValueError, "malformed"):
                p.call(42, p.NFT, "ownerOf(uint256)", "address", 77)

    def test_invalid_id(self):
        for token in (-1, 2**256):
            with patch.object(p, "run") as cmd, self.assertRaisesRegex(ValueError, "invalid token"):
                p.verify(token, self.root)
            cmd.assert_not_called()

    def test_missing_rpc(self):
        with patch.dict(p.os.environ, {"ETH_RPC_URL": ""}), patch.object(p.sys, "argv", ["preburn", "1", "."]), \
                patch.object(p, "verify"), self.assertRaisesRegex(SystemExit, "set ETH_RPC_URL"):
            p.main()

    def test_command_diagnostics(self):
        url = "https://example.invalid/private"
        for tool, cmd, code, expected in [
            ("cast", "call", 1, "call failed"),
            (p.TOOL, "check-share", 1, "exit 1"),
            (p.TOOL, "check-share", -9, "signal 9"),
        ]:
            result = subprocess.CompletedProcess([], code, "plausible stdout", "bad proof " + url)
            with patch.dict(p.os.environ, {"ETH_RPC_URL": url}), patch.object(p.subprocess, "run", return_value=result), \
                    self.assertRaisesRegex(ValueError, expected) as error:
                p.run(tool, cmd)
            self.assertNotIn(url, str(error.exception))
            self.assertEqual("bad proof" in str(error.exception), tool == p.TOOL)

    def test_wrong_result(self):
        for answer in (" ", f"{h(1)} 1 {NOTES[1]}", f"{h(2)} 0 {NOTES[1]}", f"{h(2)} 1 {NOTES[0]}"):
            self.answer = lambda: answer
            self.reject()

    def test_checker_failure(self):
        def fail():
            raise ValueError("check-share failed")
        self.answer = fail
        self.reject()

    def test_changed_files(self):
        def change():
            (self.root / "0/share.lock").write_bytes(b"changed!")
            return f"{h(2)} 1 {NOTES[1]}"
        self.answer = change
        self.reject()

    def test_reorg(self):
        def change():
            self.digest = h(14)
            return f"{h(2)} 1 {NOTES[1]}"
        self.answer = change
        self.reject()

    @unittest.skipUnless(shutil.which("cast"), "requires Foundry")
    def test_cast_offline(self):
        original = p.run

        def encode(value):
            if isinstance(value, list):
                return "[" + ",".join(value) + "]"
            return str(value)

        def fake_rpc(tool, cmd, *args):
            if cmd in ("decode-abi", "keccak"):
                return original(tool, cmd, *args)
            if cmd != "call":
                return self.command(tool, cmd, *args)
            _, height, contract, sig, *params = args
            types = self.types
            values = self.chain(int(height), contract, sig, types, *(int(x) if x.isdecimal() else x for x in params))
            return original("cast", "abi-encode", f"f({types})", *map(encode, values))

        original_call = p.call

        def route(height, contract, sig, types, *args):
            self.types = types
            return original_call(height, contract, sig, types, *args)

        with patch.object(p, "run", fake_rpc), patch.object(p, "call", route):
            p.verify(77, self.root)
        self.assertEqual(self.checked, [0, 1])


if __name__ == "__main__":
    unittest.main()
