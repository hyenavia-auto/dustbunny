# Security

Dustbunny deletes files. That makes its threat model unusually simple to state.

## Guarantees

- **No network access.** The binary contains no HTTP client and makes no outbound connections.
- **No telemetry.** Nothing is uploaded, ever.
- **No arbitrary deletion.** File removal only accepts paths produced by a rule in `rules/default.toml`.
  There is no UI path, CLI flag or config option that deletes a path the user picks by hand.
- **Recycle Bin first.** Removal goes through the Windows shell Recycle Bin unless the user
  explicitly enables permanent deletion.
- **Guarded paths.** Anything under `C:\Windows` (except `Temp` and `SoftwareDistribution\Download`),
  `C:\Program Files`, `C:\ProgramData\Microsoft`, and the user's Documents/Desktop/Pictures/Videos/
  Music/OneDrive folders is refused even if a rule matches it.

## Reporting a problem

Open an issue with: the rule `id`, the path, and what happened. If a rule can be made to delete
something it should not, that is a security bug — report it privately first.

## Bypassing guardrails is a bug, not a feature

Pull requests that add "delete any path" behaviour, elevate to administrator without asking,
or remove the Recycle Bin step will be declined.
