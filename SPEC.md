# Dustbunny — Spec

Windows-only disk cleaner for non-technical users. Rust, GUI (`eframe`/`egui`).
Open source, MIT, UI defaults to English (i18n-ready).

Not a RAM booster. Not a registry cleaner. Not a file manager.

---

## Scope

- Platform: Windows 10/11 only
- Reusable `core` crate (scan/rules/safety/log) + thin `gui` crate
- Scan targets:
  - Default: user profile `C:\Users\<name>`
  - Optional: a specific volume, or all fixed volumes ("Check another drive" after first scan)

## UX flow (5 screens, no mandatory setup)

```
Home → [Scan] → "8.4 GB can be cleaned" + [Clean] [See details]
     → Confirmation (consequences stated)
     → Done + [Restore]
```

Home screen:
```
[ Check this PC ]            <- single primary button
Last checked: 3 days ago
Free space: 118 GB of 355 GB
```

Result screen shows one number, not a checklist. Details are opt-in.

Done screen:
```
Done. 8.4 GB freed.
Free space now: 126 GB
[ Restore files ]   [ Done ]
```

## Cleanup categories

Checked by default:
- Windows temporary files
- Recycle Bin
- Browser caches (per browser)
- Leftover update files (`C:\Windows\SoftwareDistribution\Download`)

Unchecked by default, explicit warning label:
- Developer caches (`node_modules`, `target/`, `.gradle`, `.pub-cache`, pip/npm cache)
  Label: "If removed, your projects will load slower once"

Never touched:
- `C:\Windows\WinSxS`, `C:\Windows\System32`, `Program Files`
- `Documents`, `Desktop`, `Pictures`
- Registry, pagefile
- Any user file outside the rule set

## Safety rules

- Analysis mode is read-only. Deletion only for rule-matched items.
- No "delete arbitrary path" action anywhere in the app.
- Deletion goes to Recycle Bin (`trash` crate). Permanent delete is a setting, off by default.
- Per-batch JSON action log enables the Restore button.
- Confirmation states consequences plainly, e.g. "Temporary files will be removed. Your photos, documents and apps are not affected. Files go to Recycle Bin first and can be restored."
- Skip all reparse points (`FILE_ATTRIBUTE_REPARSE_POINT`) — junctions like `C:\Users\All Users` cause loops and double counting.
- Long paths: `\\?\` prefix or `longPathAware` manifest.
- Permission denied is not an error: count it, report "3 folders skipped (need administrator)" with an optional "Retry as admin" (UAC relaunch).
- Files locked/vanished between scan and delete: skip and continue, never abort.
- `core` is tested against a fixture tree: junctions, long paths, hardlinks, denied folders, zero-byte files, sparse files.

## UI rules

- One primary button per screen.
- No jargon in user-facing text. `%TEMP%` → "Windows temporary files", `AppData` → "app data", paths shown small and grey, clickable to open folder.
- Numbers get a human comparison: "8.4 GB — about 2,000 photos".
- Estimates use time, not just a bar: "about 2 minutes".
- Empty and error states are written, not blank: "Your PC is already clean." / "3 folders skipped (need administrator)."
- No auto-checked item whose consequence the user cannot understand.
- Forbidden words in UI: registry, optimize, booster, super, deep, pro, "100% safe".

## Technical decisions

- Crates: `trash` (safe delete), `sysinfo` (not used — `GetDiskFreeSpaceExW` via `kernel32` is enough), `eframe`/`egui` (GUI, `glow` backend), `serde`/`toml` (rules)
- Walking is plain `std::fs::read_dir` recursion: `jwalk` silently skips paths over 260 chars, std converts them to `\\?\`. Single-threaded; a 917k-entry temp tree scans in ~69 s.
- Per-entry size uses `DirEntry::metadata()` (no extra syscall), not `fs::symlink_metadata`
- Scan streams results; progress with cancel button
- Sizes: allocated size via `GetFileInformationByHandleEx` where practical; label results "estimated" if using logical length
- Scan result cache: `%LOCALAPPDATA%\Dustbunny\scan.json` — reopening is instant
- Rules in TOML so users can extend without recompiling

## Repo layout

```
dustbunny/
  core/     scan, rules (TOML), safety checks, action log
  gui/      eframe app: render + buttons only
  rules/    default.toml
```

## Distribution

- Single unsigned exe → expect SmartScreen/AV warnings. Mitigate: open source, reproducible build, SHA256 in releases.
- No `upx` packing (major AV red flag).
- `SECURITY.md`: no telemetry, no network calls, no uploaded file data.

## Not in v1

Treemap, duplicate finder, MFT fast scan, WSL vhdx, scheduled cleaning, registry cleaning, Android.

## Android (deferred)

Not a port. Android scoped storage blocks third-party cache deletion, and Google Play rejects `MANAGE_EXTERNAL_STORAGE` for "cleaner" apps. If ever built, it is a storage-insight app, not a cleaner. Keeping `core` UI-free is the only preparation needed now.
