"""Small local substitutes only. No RPC, production proof, wallet or download."""
import contextlib
import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
import unittest
from unittest.mock import patch

import maker_archive as archive
import preburn
import test_preburn as fixtures


class Archive(unittest.TestCase):
    def setUp(self):
        self.fake = f = fixtures.Files()
        self.addCleanup(f.doCleanups)
        f.setUp()
        self.root = f.root
        self.manifest = f.root/archive.NAME
        self.assertEqual(archive.SIZES["share.lock"], 31440932032)
        sizes = patch.dict(archive.SIZES, {"share.lock": 1048581})
        sizes.start()
        self.addCleanup(sizes.stop)
        for i in range(2):
            folder = f.root/str(i)
            lock = bytes([i+1]) * archive.SIZES["share.lock"]
            (folder/"share.lock").write_bytes(lock)
            metadata = bytearray((folder/"checked.bin").read_bytes())
            metadata[97:129] = hashlib.sha256(lock).digest()
            (folder/"checked.bin").write_bytes(metadata)
            f.hashes["0x"+(metadata+hashlib.sha256(bytes(512)).digest()).hex()] = fixtures.NOTES[i]

    def export(self):
        f = self.fake
        f.checked.clear()
        output = io.StringIO()
        with patch.object(preburn, "call", f.chain), patch.object(preburn, "run", f.command), contextlib.redirect_stdout(output):
            preburn.verify(77, self.root, archive=True)
        self.assertEqual(f.checked, [0, 1])
        pin = hashlib.sha256(self.manifest.read_bytes()).hexdigest()
        self.assertIn(pin, output.getvalue())
        return pin

    def test_portable(self):
        pin = self.export()
        doc = json.loads(self.manifest.read_bytes())
        self.assertEqual([s["note"] for s in doc["slots"]], fixtures.NOTES)
        self.assertEqual(doc["nft"], "77")
        self.assertNotIn(fixtures.address(1), self.manifest.read_text())
        self.assertNotIn(str(self.root), self.manifest.read_text())
        copy = self.root/"relocated"
        copy.mkdir()
        for i in ("0", "1"):
            shutil.copytree(self.root/i, copy/i)
        shutil.copyfile(self.manifest, copy/archive.NAME)
        with patch("subprocess.run", side_effect=AssertionError), patch("socket.socket", side_effect=AssertionError):
            self.assertEqual(archive.verify(copy, pin), 2)
        # Production CLI cannot accept the shortened test locks.
        r = subprocess.run([sys.executable, "-I", "-B", archive.__file__, str(copy), "--pin", pin],
                           capture_output=True, text=True)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("wrong share.lock size", r.stderr)

    def test_checker_failure(self):
        self.fake.answer = lambda: "wrong"
        with self.assertRaises(ValueError):
            self.export()
        self.assertFalse(self.manifest.exists())

    def test_no_overwrite(self):
        pin = self.export()
        with self.assertRaises(ValueError):
            self.export()
        self.assertEqual(archive.verify(self.root, pin), 2)

    def test_secrets_and_extras(self):
        for name in ("job.bin", "0/share.lock.key", "0/seed.path", ".DS_Store"):
            path = self.root/name
            path.touch()
            with self.assertRaises(ValueError):
                self.export()
            self.assertFalse(self.fake.checked)
            path.unlink()
        pin = self.export()
        (self.root/"1/share.lock.share").touch()
        with self.assertRaises(ValueError):
            archive.verify(self.root, pin)

    def test_altered_files(self):
        pin = self.export()
        for name in archive.SIZES:
            path = self.root/"1"/name
            original = path.read_bytes()
            for data in (original[:-1], original[:-1]+bytes([original[-1]^1])):
                path.write_bytes(data)
                with self.subTest(name=name), self.assertRaises(ValueError):
                    archive.verify(self.root, pin)
            path.write_bytes(original)

    def test_wrong_pin_and_replacement(self):
        pin = self.export()
        raw = self.manifest.read_bytes()
        with self.assertRaisesRegex(ValueError, "pin mismatch"):
            archive.verify(self.root, "0"*64)
        self.manifest.write_bytes(raw.replace(b'"77"', b'"78"'))
        with self.assertRaisesRegex(ValueError, "pin mismatch"):
            archive.verify(self.root, pin)

    def test_schema(self):
        self.export()
        raw = self.manifest.read_bytes()
        for bad in (raw[:-1], b'{"chain":1,'+raw[1:], raw.replace(b'"chain":1', b'"chain":true'),
                    raw.replace(b'"chain":1', b'"chain":2'), raw.replace(b'checked.bin', b'../file'),
                    raw.replace(b'"block":42', b'"block":0'), raw.replace(b'"format"', b'"url"'),
                    b"x"*(archive.MAX_MANIFEST+1)):
            self.manifest.write_bytes(bad)
            with self.assertRaises(ValueError):
                archive.verify(self.root, hashlib.sha256(bad).hexdigest())

    def test_slot_binding(self):
        self.export()
        for key in ("maker", "point", "digest", "order", "missing"):
            doc = json.loads(self.manifest.read_bytes())
            slots = doc["slots"]
            if key == "digest":
                slots[0]["sha256"]["share.lock"] = "ab"*32
            elif key == "order":
                slots.reverse()
            elif key == "missing":
                slots.pop()
            else:
                slots[1][key] = slots[0][key]
            bad = archive.encode(doc)
            self.manifest.write_bytes(bad)
            with self.subTest(key=key), self.assertRaises(ValueError):
                archive.verify(self.root, hashlib.sha256(bad).hexdigest())
            self.manifest.unlink()
            self.export()

    def test_links(self):
        pin = self.export()
        path = self.root/"1/proof.bin"
        path.unlink()
        path.symlink_to(self.root/"0/proof.bin")
        with self.assertRaises(ValueError):
            archive.verify(self.root, pin)
        path.unlink()
        os.link(self.root/"0/proof.bin", path)
        with self.assertRaises(ValueError):
            archive.verify(self.root, pin)

    def test_unwritable_before_checker(self):
        with patch.object(archive.tempfile, "NamedTemporaryFile", side_effect=PermissionError("denied")):
            with self.assertRaisesRegex(OSError, "write probe failed"):
                self.export()
        self.assertFalse(self.fake.checked)
        self.assertFalse(self.manifest.exists())

    def test_failed_probe_cleanup(self):
        with patch.object(os, "fsync", side_effect=OSError("disk full")):
            with self.assertRaisesRegex(OSError, "write probe failed"):
                self.export()
        self.assertFalse(self.fake.checked)
        self.assertEqual(set(os.listdir(self.root)), {"0", "1"})

    def test_interrupted_retry(self):
        with patch.object(os, "fsync", side_effect=[None, OSError("disk full")]):
            with self.assertRaisesRegex(OSError, "No pin issued"):
                self.export()
        self.assertTrue(self.manifest.exists())
        self.manifest.write_bytes(b"{")
        with self.assertRaisesRegex(ValueError, "manifest.json.*interrupted export"):
            self.export()
        self.assertEqual(self.manifest.read_bytes(), b"{")
        self.assertFalse(self.fake.checked)
        self.manifest.unlink()  # discard only the unconfirmed synthetic test manifest
        pin = self.export()
        with patch.object(archive.tempfile, "NamedTemporaryFile", side_effect=AssertionError):
            self.assertEqual(archive.verify(self.root, pin), 2)

    def test_named_metadata(self):
        for name in (".DS_Store", "1/._share.lock", "1/unexpected\nname"):
            path = self.root/name
            path.touch()
            with self.assertRaises(ValueError) as caught:
                self.export()
            self.assertIn(ascii(path.name), str(caught.exception))
            self.assertFalse(self.fake.checked)
            path.unlink()

    def test_changed_before_export(self):
        self.export()
        doc = json.loads(self.manifest.read_bytes())
        self.manifest.unlink()
        original = archive.prepare_export(self.root, 2)
        os.utime(self.root/"0/proof.bin", (1, 1))
        with self.assertRaisesRegex(ValueError, "archive changed"):
            archive.write_manifest(self.root, doc, original)
        self.assertFalse(self.manifest.exists())

    def test_exclusive_creation_race(self):
        self.export()
        doc = json.loads(self.manifest.read_bytes())
        self.manifest.unlink()
        original = archive.prepare_export(self.root, 2)
        inventory = archive.inventory

        def race(*args, **kw):
            result = inventory(*args, **kw)
            self.manifest.write_bytes(b"other export")
            return result

        with patch.object(archive, "inventory", race), self.assertRaisesRegex(ValueError, "preserved"):
            archive.write_manifest(self.root, doc, original)
        self.assertEqual(self.manifest.read_bytes(), b"other export")

    def test_count_bounds(self):
        self.export()
        doc = json.loads(self.manifest.read_bytes())
        slots = doc["slots"]
        for i in range(2, 7):
            slots.append(dict(slots[0], maker=fixtures.address(10+i), point="0x02"+f"{20+i:064x}"))
        for n in (0, 1, 7):
            with self.assertRaisesRegex(ValueError, "maker count"):
                archive.validate(dict(doc, slots=slots[:n]))
        archive.validate(dict(doc, slots=slots[:6]))

    def test_embedded_fields(self):
        self.export()
        raw = self.manifest.read_bytes()
        for change in ("point", "digest"):
            doc = json.loads(raw)
            slot = doc["slots"][1]
            if change == "point":
                slot["point"] = "0x02" + slot["point"][4:]
            else:
                slot["sha256"]["share.lock"] = "aa"*32
            altered = archive.encode(doc)
            self.manifest.write_bytes(altered)
            with self.assertRaisesRegex(ValueError, "slot 1 metadata mismatch"):
                archive.verify(self.root, hashlib.sha256(altered).hexdigest())

    def test_symlinked_root_before_manifest_read(self):
        pin = self.export()
        with tempfile.TemporaryDirectory() as directory:
            alias = Path(directory)/"alias"
            alias.symlink_to(self.root, target_is_directory=True)
            with patch.object(type(alias), "read_bytes", side_effect=AssertionError):
                with self.assertRaisesRegex(ValueError, "link"):
                    archive.verify(alias, pin)
            with self.assertRaisesRegex(ValueError, "link"):
                archive.prepare_export(alias, 2)

    def test_mutation_during_read(self):
        pin = self.export()
        original = archive.inventory
        def changed(*args, **kw):
            result = original(*args, **kw)
            os.utime(self.root/"0/proof.bin", (1, 1))
            return result
        with patch.object(archive, "inventory", changed), self.assertRaisesRegex(ValueError, "changed"):
            archive.verify(self.root, pin)


if __name__ == "__main__":
    unittest.main()
