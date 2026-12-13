# Dustbunny

Finds files your PC does not need, and removes them — to the Recycle Bin, not into the void.

Windows-only, written in Rust, MIT licensed.

## Status

v0.1. Scanning is verified against a real 917k-file tree (20.5 GB found on the
author's machine). Deletion is covered by unit tests that move a file to the
Recycle Bin and write the batch log; the full GUI clean run has not been
exercised end-to-end yet, so treat this as early software.

## What it does

- Windows temporary files
- Recycle Bin contents
- Browser caches (Chrome, Edge, Brave, Firefox)
- Leftover Windows update files
- Crash reports
- Developer caches (`node_modules`, `.gradle`, …) — **off by default**, because removing them makes those projects slow to start once

## What it does not do

- No RAM "booster". Windows already manages memory; forcing page-outs makes the machine slower.
- No registry cleaning. No measured benefit, real breakage risk.
- No deleting your files. Paths under Documents, Desktop, Pictures, Videos, Music and OneDrive are refused even if a rule matched them.
- No telemetry, no network calls at all.

## Run it

```
cargo run --release -p dustbunny
```

Or build once and copy the exe (`target/release/dustbunny.exe`) anywhere.

## Safety model

- Scanning is read-only. Deletion only accepts items matched by a rule in `rules/default.toml`.
- There is no "delete this path I clicked" action anywhere in the app.
- Everything goes to the Recycle Bin first. The result screen links straight to it.
- Each batch is logged to `%LOCALAPPDATA%\Dustbunny\batches\<timestamp>.json`.
- Junctions and reparse points are skipped, so `C:\Users\All Users` cannot cause a loop.
- Folders that need administrator rights are counted and reported, not treated as errors.

## Extending the rules

Copy `rules/default.toml` to `%LOCALAPPDATA%\Dustbunny\rules.toml` and add entries; they are merged with the built-in ones. No rebuild needed.

```toml
[[rule]]
id = "my-cache"
label = "My app cache"
note = "Rebuilt automatically."
tier = "safe"          # safe | caution | never
default_checked = true
kind = "children"      # delete everything inside the listed paths
paths = ["%LOCALAPPDATA%\\MyApp\\cache"]
```

`kind = "named"` instead finds directories by name under `roots`:
`names = ["node_modules"]`, `roots = ["%USERPROFILE%"]`.

## Layout

```
core/   scanning, rules, safety checks, action log — no UI types
gui/    eframe app, five screens
rules/  default.toml
```

## Known limits

- Sizes are logical file lengths, so they are an estimate: hardlinks can be counted twice (mainly in `C:\Windows`, which is never scanned) and NTFS compression and cluster slack are ignored.
- Unsigned executable: expect a SmartScreen prompt on first run.
- Developer-cache scanning walks your user profile, which takes a while on a full drive.

## License

MIT — see `LICENSE`.
