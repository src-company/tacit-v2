"""Check a txBTC maker archive against a separately trusted SHA-256 pin. Offline only."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import sys
import tempfile

FORMAT = "taxis-mainnet-maker-files-v1"
GATE = "0x7fd879902e2948a64a63d27d80f1102765cce1c0"
SIZES = {"checked.bin": 1041, "proof.bin": 512, "share.lock": 31440932032}
MAX_MANIFEST = 16384
NAME = "manifest.json"


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def encode(doc):
    return (json.dumps(doc, sort_keys=True, separators=(",", ":"), allow_nan=False) + "\n").encode("ascii")


def validate(doc):
    require(type(doc) is dict and set(doc) == {
        "format", "chain", "gate", "block", "block_hash", "nft", "seed", "output_key", "slots"
    }, "invalid manifest fields")
    require(doc["format"] == FORMAT and type(doc["chain"]) is int and doc["chain"] == 1
            and doc["gate"] == GATE, "wrong version or deployment")
    require(type(doc["block"]) is int and 0 < doc["block"] < 2**64, "invalid checkpoint")
    require(isinstance(doc["nft"], str) and re.fullmatch(r"0|[1-9][0-9]{0,77}", doc["nft"])
            and int(doc["nft"]) < 2**256, "invalid NFT id")

    def hex_field(value, length=64):
        require(isinstance(value, str) and re.fullmatch("0x[0-9a-f]{%d}" % length, value)
                and int(value, 16), "invalid hex field")

    for key in ("block_hash", "seed", "output_key"):
        hex_field(doc[key])
    slots = doc["slots"]
    require(type(slots) is list and 2 <= len(slots) <= 6, "unsupported maker count")
    for item in slots:
        require(type(item) is dict and set(item) == {"maker", "commitment", "note", "point", "sha256"},
                "invalid slot fields")
        hex_field(item["maker"], 40)
        hex_field(item["commitment"])
        hex_field(item["note"])
        hex_field(item["point"], 66)
        require(item["point"][2:4] in ("02", "03"), "invalid point prefix")
        hashes = item["sha256"]
        require(type(hashes) is dict and hashes.keys() == SIZES.keys(), "invalid file list")
        for digest in hashes.values():
            require(isinstance(digest, str) and re.fullmatch("[0-9a-f]{64}", digest), "invalid digest")
    require(len({s["maker"] for s in slots}) == len(slots)
            and len({s["point"][4:] for s in slots}) == len(slots), "duplicate maker or point")


def stamp(path, directory=False):
    s = path.lstat()
    require(stat.S_ISDIR(s.st_mode) if directory else stat.S_ISREG(s.st_mode) and s.st_nlink == 1,
            f"unexpected file type or link at {path.name!r}")
    return s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns


def check_entries(folder, expected, label):
    actual = set(os.listdir(folder))
    if actual != expected:
        problems = []
        for kind, names in (("missing", expected - actual), ("unexpected", actual - expected)):
            if names:
                problems.append(kind + " " + ", ".join(ascii(n) for n in sorted(names)[:5]))
        if NAME in actual - expected and label == "archive":
            problems.append("preserve pinned archives. After an interrupted export, move the "
                            "unconfirmed manifest outside the archive and rerun the full check")
        raise ValueError(label + ": " + ". ".join(problems))


def inventory(root, count, *, manifest):
    result = {root: stamp(root, True)}
    expected = {str(i) for i in range(count)}
    if manifest:
        expected.add(NAME)
        result[root/NAME] = stamp(root/NAME)
    check_entries(root, expected, "archive")
    for i in range(count):
        folder = root/str(i)
        result[folder] = stamp(folder, True)
        check_entries(folder, set(SIZES), f"slot {i}")
        for name, size in SIZES.items():
            path = folder/name
            result[path] = stamp(path)
            require(result[path][2] == size, f"slot {i} wrong {name} size")
    return result


def prepare_export(root, count):
    require(2 <= count <= 6, "unsupported maker count")
    inventory(root, count, manifest=False)
    # Test actual create/write/flush/cleanup permissions before expensive checks.
    # A later write can still fail. Take the directory snapshot after the probe.
    try:
        with tempfile.NamedTemporaryFile(dir=root, prefix=".archive-probe-") as probe:
            probe.write(bytes(MAX_MANIFEST))
            probe.flush()
            os.fsync(probe.fileno())
    except OSError as error:
        raise OSError(f"archive write probe failed before full checks: {error}") from error
    return inventory(root, count, manifest=False)


def write_manifest(root, doc, original):
    validate(doc)
    require(inventory(root, len(doc["slots"]), manifest=False) == original, "archive changed")
    data = encode(doc)
    require(len(data) <= MAX_MANIFEST, "oversized manifest")
    # Exclusive creation. An interrupted write has no issued pin.
    try:
        with (root/NAME).open("xb") as out:
            if out.write(data) != len(data):
                raise OSError("short manifest write")
            out.flush()
            os.fsync(out.fileno())
    except FileExistsError:
        raise ValueError("manifest.json appeared during export. Existing file preserved") from None
    except OSError as error:
        raise OSError(f"manifest.json write failed. No pin issued. See interrupted export "
                      f"recovery in MAKER-ARCHIVE.md. {error}") from error
    return hashlib.sha256(data).hexdigest()


def verify(root, pin):
    require(re.fullmatch("[0-9a-f]{64}", pin), "expected a lowercase SHA-256 pin")
    stamp(root, True)
    path = root/NAME
    initial = stamp(path)
    require(initial[2] <= MAX_MANIFEST, "oversized manifest")
    raw = path.read_bytes()
    require(hashlib.sha256(raw).hexdigest() == pin, "manifest pin mismatch")
    doc = json.loads(raw.decode("ascii"))
    validate(doc)
    require(encode(doc) == raw, "noncanonical or duplicate JSON fields")
    slots = doc["slots"]
    before = inventory(root, len(slots), manifest=True)
    require(before[path] == initial, "manifest changed")
    # Complete all small checks before streaming any multi-GB file.
    for name, size in SIZES.items():
        for i, item in enumerate(slots):
            path = root/str(i)/name
            digest = hashlib.sha256()
            with path.open("rb") as stream:
                if name == "checked.bin":
                    data = stream.read(size)
                    require("0x" + data[:33].hex() == item["point"] and
                            data[97:129].hex() == item["sha256"]["share.lock"],
                            f"slot {i} metadata mismatch")
                    digest.update(data)
                else:
                    for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                        digest.update(chunk)
                require(stream.tell() == size, f"slot {i} incomplete {name}")
            require(digest.hexdigest() == item["sha256"][name], f"slot {i} {name} digest mismatch")
    require(before == inventory(root, len(slots), manifest=True), "archive changed during verification")
    return len(slots)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--pin", required=True, help="manifest SHA-256 retained separately at export")
    args = parser.parse_args()
    try:
        count = verify(args.directory, args.pin)
    except (OSError, ValueError, RecursionError) as error:
        sys.exit(f"Archive NOT verified: {error}")
    print(f"All {count} maker sets match the supplied pin. No chain, proof or redemption check performed.")
