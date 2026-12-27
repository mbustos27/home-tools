# Drive Flipper

Certify a used SSD or HDD so it can be resold with proof. It reads the drive's SMART health, reads every byte of the surface (read-only), wipes it with a verified overwrite, and writes a certificate as JSON plus a printable HTML card, tied together by a SHA-256 hash. A small read-only window lists every drive tested.

Local tool, Windows, Rust (GNU toolchain). Nothing is uploaded anywhere.

## Safety rules

These are the rules the wipe follows. Each one has a test (`src/safety.rs`, `tests/cli.rs`); none can be switched off with a flag, and there is no `--force`.

1. **Never the system or boot disk.** Windows' `IsSystem` / `IsBoot` flags; a disk whose flags are missing counts as system.
2. **Never a disk with a BitLocker volume.** Any volume on the disk that is not `FullyDecrypted` (encrypted, encrypting, decrypting, unknown) is a refusal. If BitLocker cannot be checked (not an admin terminal), the wipe refuses. A BitLocker volume that cannot be placed on any disk blocks every wipe. A disk Windows keeps **offline or read-only** (often a clone whose disk signature collides) is refused, because its volumes and BitLocker state cannot be seen.
3. **Never a protected drive.** The protect list is checked by the serial the drive reports through SMART (never the drive letter, never the dock's adapter serial, which is the same for every bay). Both sources are checked every time:
   - `protect.txt` in the records folder (`serial <SERIAL>` / `model <MODEL>` lines; a typo is an error, not a skipped line),
   - the live drive list at `~/.jbod-suite/DEVICES.md` (every row with a serial; a row marked Failing with no serial protects its model),
   - built in: **Example SSD 1TB** (the failing drive; never reconnect it).
   If the protect list cannot be read, the wipe refuses.
4. **Never a drive whose identity is unclear:** no SMART serial, the same serial on two attached disks, Windows' facts missing, or the serial you typed is not what the disk reports.
5. **Never the disk this program or its records are on.**
6. **Preview by default.** Without `--apply` nothing is written. With `--apply` you must type the serial back exactly (case matters); anything else, or closed input, stops it.
7. **Everything again after the prompt, identity again after opening.** After you type the serial, every rule above is checked again from fresh facts, and the disk's number, name and volumes must be unchanged. Then the disk is opened for writing and SMART is read again: the model and serial must match and SMART's capacity, the opened disk's size and Windows' size must all agree, or it stops before the first write. Every volume on the disk is then locked and dismounted; if one cannot be locked (a program has files open), it stops.

The surface read opens the disk with **read access only**, so it cannot write even through a bug. It is still preview-by-default (`--apply` to start) because it runs for hours.

## The commands

The drive commands need an **admin terminal**: smartctl and raw disk access cannot open disks otherwise.

```
drive-flipper scan                              # attached disks by SMART model and serial, with SYSTEM / PROTECTED tags
drive-flipper smart --disk N | --serial S       # read and save SMART (read-only)
drive-flipper selftest --serial S [--apply]     # start the drive's extended self-test
drive-flipper readpass --serial S [--first-gb N] [--apply]
drive-flipper wipe --serial S [--apply]         # preview, or erase after typing the serial
drive-flipper certify --serial S                # certificate.json / .sha256 / .html
drive-flipper verify PATH                       # check a certificate folder or certificate.json
drive-flipper protect [seed [--apply]]          # show the list, or add DEVICES.md's drives to protect.txt
drive-flipper ui [--port 8778]                  # read-only window at http://127.0.0.1:8778/
```

Every surface read and wipe is kept as its own record (`runs/`), never overwritten. The card shows the worst: a read that found unreadable data, or a wipe that found defects, always wins over a later clean or partial run, and the card says how many runs there were.

A full certification, in order: `scan` → `selftest --apply` (wait for it) → `readpass --apply` → `wipe --apply` → `smart` (fresh numbers after the tests) → `certify`. The card notes it when SMART was read before the read pass or wipe finished.

Records live in `%LOCALAPPDATA%\drive-flipper\drives\<SERIAL>\` (or `DRIVE_FLIPPER_HOME`). smartctl is found through `DRIVE_FLIPPER_SMARTCTL`, PATH, `C:\Program Files\smartmontools\bin`.

## What the wipe does

One pass of a pseudo-random pattern over every byte, flushed, then a second pass that reads every byte back and compares it (NIST SP 800-88 "Clear"). The pattern comes from a seed and each byte's position, so the read-back proves the writes reached the disk: a drive that drops writes or returns zeros fails. Write errors and mismatches are recorded and fail the drive.

Not in 0.1: firmware erase (ATA Secure Erase, NVMe Format/Sanitize). It is detected and printed on the card, but not sent: most USB bridges cannot pass it, and a firmware command never exercised on real hardware does not belong in a tool that writes to disks. On an SSD an overwrite cannot reach the spare flash; the card says so.

## The grade

Printed on every card with the rules beside it (`src/grade.rs`):

- **Fail** if any: SMART health failed or unreadable; any pending or uncorrectable sector; NVMe media errors, a critical warning, or spare below threshold; the newest finished self-test failed; the surface read found unreadable data; 90%+ of rated life used; the wipe found write errors or mismatches.
- **C** if any: 11+ reallocated sectors; 70-89% life used; over 50,000 power-on hours; more than 10 slow spots; the surface read stopped early.
- **B** if any: 1-10 reallocated; 30-69% life used; 25,000-50,000 hours; 1-10 slow spots; hours or every defect counter not reported; no complete surface read.
- **A**: none of the above. An A needs a clean full surface read.

## Checking a certificate

The card shows the SHA-256 of `certificate.json`. A buyer runs `certutil -hashfile certificate.json SHA256` (Windows) or `shasum -a 256 certificate.json` and compares; `drive-flipper verify` does the same, checks the `.sha256` file, and rebuilds the card from the JSON to confirm the HTML was not edited (grade, numbers, text). A match proves the JSON was not changed after the hash was published (on a listing or the drive's label). It is **not a signature**: whoever holds the JSON could make a new one with a new hash, so publish the hash somewhere the buyer sees before the sale.

## Building and testing

```
cargo build --release
cargo test
cargo clippy --all-targets
```

PATH needs `~/.cargo/bin` and the WinLibs `mingw64\bin`. Pure logic (`smart`, `grade`, `readpass`, `runner`, `wipe`, `safety`, `protect`, `cert`, `ui` routing) is tested with fake smartctl JSON in `tests/fixtures` and a fake in-memory disk with bad spots, dropped writes and an unplug; `tests/server.rs` drives the window over real HTTP; `tests/cli.rs` runs the program on commands that never touch a disk.

## Known limits

- An error that looks like an unplug is believed only if the drive also cannot read sector 0; otherwise it is recorded as a bad spot.
- A read on a dying drive can block inside the Windows driver for a long time; there is no timeout on a single raw read. Slow pieces (over 1.5 s per 8 MiB) are counted.
- Drives behind USB bridges that do not pass SMART cannot be identified, so they cannot be wiped.
- A disk must be told apart by SMART serial; a bridge that reports the same fake serial for every bay is refused.
