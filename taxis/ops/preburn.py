"""Read-only mainnet maker-file check. No download, secret, proof generation or burn."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys

GATE = "0x7FD879902e2948A64a63D27d80f1102765ccE1c0"
DRAW = "0x4FBAB10A5101c055b67FaB90d8098E875450869a"
NFT = "0xE09D4A69928b3CF70dC8809a062215b1864E90A4"
ROOT = Path(__file__).resolve().parents[2]
VK = ROOT / "tools/bridge/ceremony/groth16_vk.bin"
VK_HASH = "bee8798789a88ad622117d9732f976b22cb4518ca2effcbbdc3a447648c0d850"
TOOL = ROOT / "taxis/target/release/taxis"
ZERO = "0x" + "00" * 32


def require(condition, message):
    if not condition:
        raise ValueError(message)


def word(value, size=32):
    require(isinstance(value, str) and re.fullmatch(r"0x[\da-fA-F]{%d}" % (size * 2), value)
            and int(value, 16), "invalid or zero chain value")
    return value.lower()


def run(*args):
    # Keep RPC diagnostics (which can contain a provider URL) out of reports.
    result = subprocess.run(args, capture_output=True, text=True, errors="replace")
    if result.returncode and args[:2] == (TOOL, "check-share"):
        code = result.returncode
        reason = f"signal {-code}" if code < 0 else f"exit {code}"
        detail = result.stderr.strip()
        url = os.getenv("ETH_RPC_URL")
        if url:
            detail = detail.replace(url, "[RPC URL]")
        raise ValueError(f"check-share failed ({reason})" + (f": {detail[-1024:]!r}" if detail else ""))
    require(result.returncode == 0, f"{args[1]} failed")
    return result.stdout.strip()


def block(tag):
    data = json.loads(run("cast", "block", str(tag), "--json"))
    number = int(str(data["number"]), 0)
    require(number > 0 and (tag == "finalized" or number == tag), "unexpected block")
    return number, word(data["hash"])


def call(height, contract, signature, returns, *args):
    raw = run("cast", "call", "--block", str(height), contract, signature, *map(str, args))
    require(re.fullmatch(r"0x[0-9a-fA-F]+", raw), f"empty or malformed {signature}")
    return json.loads(run("cast", "decode-abi", "--json", f"f()({returns})", raw))


def snapshot(files):
    stamps = []
    errors = []
    for path, length in files.items():
        try:
            s = path.lstat()
        except OSError:
            errors.append(f"missing or inaccessible {path}")
            continue
        if not stat.S_ISREG(s.st_mode) or not s.st_size or (length is not None and s.st_size != length):
            errors.append(f"invalid {path}")
        stamps.append((s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns))
    require(not errors, "; ".join(errors))
    return stamps


def verify(token, root, *, archive=False):
    require(0 <= token < 2**256, "invalid token id")
    require(run("cast", "chain-id") == "1", "expected Ethereum mainnet")
    height, digest = block("finalized")

    def read(contract, signature, returns, *args):
        return call(height, contract, signature, returns, *args)

    def single(*args):
        value, = read(*args)
        return value

    owner = word(single(NFT, "ownerOf(uint256)", "address", token), 20)
    _, _, _, _, seed, key, _, _ = read(
        NFT, "record(uint256)", "bytes32,uint32,uint64,uint64,bytes32,bytes32,bytes32,uint256", token)
    seed = word(seed)
    require(word(single(GATE, "outputKeyOf(bytes32)", "bytes32", seed)) == word(key), "wrong output")
    require(single(GATE, "redeemKeyOf(bytes32)", "bytes32", seed) == ZERO, "already released")
    state, _, _, _, beacon = read(DRAW, "lockOf(bytes32)", "uint8,uint256,uint256,address,bytes32", seed)
    require(int(state) == 2, "draw is not listed")
    beacon = word(beacon)
    makers, holders, commitments = read(DRAW, "membersOf(bytes32)", "address[],address[],bytes32[]", seed)
    n = len(makers)
    require(n > 0 and n == len(holders) == len(commitments)
            == int(single(DRAW, "countOf(bytes32)", "uint256", seed))
            == int(single(GATE, "shareCount(bytes32)", "uint256", seed)), "incomplete maker roster")
    require(len({word(m, 20) for m in makers}) == n, "duplicate maker")
    header = single(GATE, "header(bytes32)", "bytes", seed)
    require(re.fullmatch(r"0x(?:[a-fA-F0-9]{2})+", header), "bad header")
    vkey = word(single(DRAW, "CHECK_VKEY()", "bytes32"))
    print(f"Mainnet block {height} {digest} NFT {token} owner {owner} seed {seed} makers {n}")
    files = {VK: None}
    jobs = []
    for i in range(n):
        folder = root / str(i)
        require(not folder.is_symlink(), f"slot {i} directory is a symlink")
        checked, proof, lock = (folder / name for name in ("checked.bin", "proof.bin", "share.lock"))
        files.update({checked: 1041, proof: 512, lock: None})
        note = word(single(DRAW, "noteOf(bytes32,uint256)", "bytes32", seed, i))
        x, prefix = read(GATE, "shares(bytes32,uint256)", "bytes32,uint8", seed, i)
        require(int(prefix) in (2, 3), f"slot {i} missing gate point")
        point = bytes([int(prefix)]) + bytes.fromhex(word(x)[2:])
        jobs.append((word(makers[i], 20), word(commitments[i]), note, point, checked, proof, lock))
    require(len({job[3][1:] for job in jobs}) == n, "duplicate share")
    if archive:
        import maker_archive
        original = maker_archive.prepare_export(root, n)
        slots = []
    before = snapshot(files)
    require(hashlib.sha256(VK.read_bytes()).hexdigest() == VK_HASH, "unexpected sealed key")
    # TaxisSeatGate.shareChecked commits to checked || SHA256(proof).
    # Reject wrong small files across *all* slots before reading any large lock.
    for i, (_, _, note, point, checked, proof, _) in enumerate(jobs):
        metadata = checked.read_bytes()
        require(metadata[:33] == point, f"slot {i} gate point mismatch")
        packed = metadata + hashlib.sha256(proof.read_bytes()).digest()
        require(run("cast", "keccak", "0x" + packed.hex()) == note,
                f"slot {i} checked.bin or proof.bin does not match the on-chain note")
        if archive:
            # Checked::to_bytes stores SHA256(share.lock) after point and signature.
            # Only export after the production checker verifies the complete file.
            slots.append(dict(maker=jobs[i][0], commitment=jobs[i][1], note=note,
                              point="0x" + point.hex(), sha256={
                                  "checked.bin": hashlib.sha256(metadata).hexdigest(),
                                  "proof.bin": packed[-32:].hex(),
                                  "share.lock": metadata[97:129].hex()}))
    for i, (maker, commitment, note, _, checked, proof, lock) in enumerate(jobs):
        print(f"Checking slot {i} maker {maker} in {checked.parent}", flush=True)
        answer = run(TOOL, "check-share", "--vk-bin", VK, "--check-vkey", vkey,
                     "--pool-header", header, "--slot", str(i), "--maker", maker,
                     "--beacon", beacon, "--commitment", commitment, checked, proof, lock)
        require(answer.split() == [seed, str(i), note], f"slot {i} checker result mismatch")
    require(block(height) == (height, digest), "checkpoint changed")
    require(snapshot(files) == before, "files changed during verification")
    if archive:
        doc = dict(format=maker_archive.FORMAT, chain=1, gate=GATE.lower(), block=height,
                   block_hash=digest, nft=str(token), seed=seed, output_key=word(key), slots=slots)
        pin = maker_archive.write_manifest(root, doc, original)
        print(f"Keep separately. Manifest SHA-256 {pin}")
    print(f"Maker files verified for all {n} slots at block {height}. "
          "No conclusion about burn eligibility, key deletion, opening or payout.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("token", type=int, help="decimal lock NFT id")
    parser.add_argument("directory", type=Path, help="local directories 0/, 1/, ...")
    parser.add_argument("--archive", action="store_true",
                        help="write manifest.json in a clean maker directory after all checks pass")
    args = parser.parse_args()
    try:
        require(os.getenv("ETH_RPC_URL"), "set ETH_RPC_URL")
        verify(args.token, args.directory.absolute(), archive=args.archive)
    except (ValueError, TypeError, KeyError, OSError, IndexError, OverflowError) as error:
        sys.exit(f"Maker files NOT verified: {error}")


if __name__ == "__main__":
    main()
