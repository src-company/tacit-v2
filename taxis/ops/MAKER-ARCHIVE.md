# Portable txBTC maker files, version 1

This is a directory of public encrypted maker files for one mainnet lock. A holder can
keep copies on separate media, replace damaged files from other sources and check
the restored bytes offline. It is specific to one NFT. Fungible units may redeem for
a different NFT, so confirm the actual receipt before relying on a backup.

## Create a trusted reference

Use the mainnet prerequisites in the [redeemer guide](README.md#redeemer).
Use trusted tools outside the archive. Work in a private, stable local directory
with no other writers. Populate numbered folders from any source, including
different sources for different slots. Copy only the three named files per slot.
Never copy an entire maker workspace or unpack an untrusted archive over existing files.

From taxis/ops, run the following in place of the normal pre-burn check.

    python3 -B preburn.py NFT_ID DIRECTORY --archive

This step uses the configured Ethereum RPC, cast and the production checker.
The RPC can associate your request with the receipt. Confirm the expected network,
NFT and lock against independent records. There is no automatic download.
After all slots pass at one finalized checkpoint, the command creates manifest.json
exclusively and prints its SHA-256 fingerprint. It does not duplicate the large files.
Allow about 63 GB for two makers or 94.5 GB for three per copy.

**Save the fingerprint separately** with the intended receipt and checkpoint.
Keep it in a trusted record independent of the backup. A fingerprint supplied
by the same untrusted source as the files proves nothing about their origin.
Before the expensive checks, export creates, flushes and removes a temporary
16 KiB write probe. Free space and permissions can still change later.
The offline verifier never creates this probe.

### Interrupted export recovery

Only accept a completed export with a separately recorded fingerprint.
If the write failed or the fingerprint was never recorded, even a complete-looking
manifest.json is unconfirmed. Preserve any known good archive. Once you have
identified the unconfirmed manifest, move just that file outside the directory
and rerun the full export in place. No need to copy or download the locks again.
If a crash left a .archive-probe-* file, inspect it and move it aside too.
Never generate a replacement pin by hashing an unconfirmed manifest.

On macOS, Finder may add .DS_Store or AppleDouble files such as ._share.lock.
The checker lists up to five unexpected names per error and refuses extra files.
Inspect them and move unrelated metadata outside the archive before retrying.
Avoid opening the directory in Finder during verification.

## Restore and verify offline

Copy the manifest and the exact numbered folders to a fresh local directory.
Files from a mirror can replace missing copies in the corresponding slots.
Use the original fingerprint and a trusted copy of maker_archive.py outside that directory.
The verifier uses Python 3.10+ with only the standard library. It needs no RPC,
wallet, checker binary, or writable archive.

    python3 -I -B maker_archive.py DIRECTORY --pin SHA256_FROM_EXPORT

Exit 0 means every file matches the supplied reference. Any error or interruption
leaves the set unverified. Check each restored copy. Recheck after any change.
If you lost the fingerprint, establish a new reference through the full check
while it is still possible. Do not trust a newly calculated fingerprint alone.

Keep a separate working copy for redemption. The opening tools write sidecars
and eventually a private key beside the lock files. Never put those outputs,
maker job files, seed material, wallet data, RPC credentials or burn secrets into
this archive. The exact file list helps detect mistakes but cannot detect arbitrary
secrets hidden inside files. Avoid publishing personal archive inventories or logs.
A receipt identifier can reveal interest in a particular lock.

## Format

The root contains only manifest.json and decimal folders 0 through N−1 with no
leading zeros. Each folder contains exactly these regular, singly linked files.
Symlink entries are rejected. Version 1 supports 2–6 makers and only this full-size
profile. Other generations and reduced test locks require separate review.

| Name | Bytes | Contents |
| --- | ---: | --- |
| checked.bin | 1,041 | Checked share metadata |
| proof.bin | 512 | Public maker proof |
| share.lock | 31,440,932,032 | Encrypted share |

The manifest is ASCII JSON up to 16,384 bytes, sorted by key recursively, compact
(no spaces), with one final LF. Duplicate keys and extra fields are forbidden.
The external pin is lowercase SHA-256 hex of these exact bytes, without a prefix.
All addresses and chain words below are lowercase hex with a 0x prefix.

| Required root field | Value |
| --- | --- |
| format | taxis-mainnet-maker-files-v1 |
| chain | Integer 1 |
| gate | 0x7fd879902e2948a64a63d27d80f1102765cce1c0 |
| block, block_hash | Positive uint64 height and nonzero 32-byte finalized block hash |
| nft | Canonical unsigned decimal uint256 string for the gate's lock NFT |
| seed, output_key | Nonzero 32-byte public draw seed and output key |
| slots | Array in on-chain slot order. Array index is the directory number. |

Each slot has exactly five fields. The maker address is 20 bytes. The commitment
and note are nonzero 32-byte words. The point is the 33-byte compressed gate point
(prefix 02 or 03). Makers and point x coordinates must be unique. The sha256
object maps the three exact filenames to lowercase SHA-256 hex without a prefix.
No paths, URLs or provenance claims are accepted from the manifest.

During export, the chain note binds checked.bin and the SHA-256 of proof.bin.
The [Checked encoding](../src/checked.rs) stores the point at bytes [0,33) and
the SHA-256 of share.lock at [97,129). The full checker verifies the proof and
reads the encrypted file against the claim before export. Offline verification
checks the external pin, structure, point, embedded digest and actual file hashes,
streaming large files one at a time. It relies on the trusted export for the roster,
chain fields, notes and proof results. File metadata checks detect ordinary changes
during verification. Use a trusted filesystem, not a concurrently mutable remote mount.

This preserves maker files only. It cannot establish current ownership, ongoing
availability, maker key deletion, proof generation, future chain history access,
successful opening or settlement. Keep the separate private recovery material
required by the redemption guide. A successful comparison never authorizes a burn.

Run the offline tests with `python3 -B -m unittest test_preburn test_maker_archive`.
The tests use synthetic short locks and simulated checker results.
