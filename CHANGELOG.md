# Changelog

All notable changes to Droppy are documented in this file.

## Unreleased

### Security
- Hardened `curl` invocation with `-q` (disable `~/.curlrc`), `-g` (disable URL globbing), loopback `--noproxy "*"`, per-request random status markers, and API-key redaction in error responses.
- Enforced sandbox requirement with auto-approval in both toggle orders and revoked active `always_allow` sessions on invalid config reload.
- Isolated Pi RPC runs (`--no-extensions`, `--no-skills`, `--no-context-files`, `current_dir("/")`).
- Sanitized approval prompt titles and details against control and Unicode bidi override/isolate characters.
- Trimmed tool names in `describe_tool()`, flagged non-string `CommandLine`, surfaced `manage_task` `Input`, and showed `rawInput` previews on conflicts.
- Hardened `is_safe_url` via shared `web_host` validation; tightened `find_binary()` and `diagnostics::resolve_executable` against relative/user-dir `PATH` shadowing; checked executable bit on `~/.local/bin/agy`.
- Applied `desktop_filter_env` to `notify-send`, `slurp`, `grim`, and `hyprctl`.
- Added `zeroize` to `droppy-settings` for keyring secret handling and removed dead `zero_bytes`.
- Fixed `ignore_windows` 64-entry validation to strip built-in protected rules first.

### Performance & Reliability
- Reduced `droppy-settings` release binary from **66.9 MB** → **31.3 MiB (−50.8%)** via `opt-level = "s"`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"` (app crate at `opt-level = 3`).
- Improved overlay frame times with deadline-driven streaming throttling, partial buffer damage, composer caching, and independent caret/waiting layers.
- Added bounded subprocess I/O and PNG dimension/memory limits in `droppy-settings`.
- Fixed `refresh_diagnostics` and `check_key_status` dropped re-checks, empty quick-picker scroll trap, `read_log_tail` mid-UTF-8 seek, `detect_hypr_blur` false positives (with brace tracking), and duplicate Markdown truncation notices.
- Added `AxisValue120` hi-res scrolling, `AxisStop` reset, and `BTN_MIDDLE` paste in Wayland pointer dispatch.

### UI, UX & Accessibility
- Theme-derived caret (`s.blue`) and orb gradient (removing hardcoded blue/magenta accents), calm amber dot during approval, bordered pill on code-block `Copy`, and distinct coral-red error ink.
- Raised reply/error copy targets to `24×24` with a 9px gap before `Details` and code `Copy` height to `24px`.
- Added WCAG 2.1 `relative_luminance` / `contrast_ratio` / `ensure_contrast` helpers and raised muted placeholder/footer/elapsed alphas.
- Added `ApprovalDetail` to the `Tab` focus cycle, hid inert `PgUp/PgDn` on single-page approvals, guarded `ctrl` shortcuts with `!alt && !logo`, and respected reduced motion for caret blinking.
- Added `droppy-settings` preset/quick-prompt edit & reorder (`↑`/`↓`/`Edit`), `Redo` (`Ctrl+Shift+Z`/`Ctrl+Y`), `Enter` submit, wallpaper selector (`Dusk`/`Ocean`/`Warm`), `Fix in Providers` footer link, active profile card highlight, two-step confirmations (`Clear logs`/`Clear model`/`Clear key`), `config.toml.bak` backup, XDG-aware diagnostic paths, disambiguating accessible labels, and footer truncation.

### Build, Testing & Packaging
- Declared MSRVs (`1.91` root / `1.95` settings), added `rust-toolchain.toml`, `deny.toml`, CI `security` + offscreen `--preview` jobs, tag-triggered `release.yml`, `packaging/PKGBUILD`, validated `.desktop` entries, and `scripts/{install,uninstall}.sh`.
- Added `proptest` (dev-only) suites and expanded GPUI `driver` integration tests (root: **180 → 234** passing; settings: **18 → 32** passing).
- Added `CONTRIBUTING.md`, `SECURITY.md`, `CHANGELOG.md`, GitHub issue templates, and refreshed neutral screenshots under `docs/assets/`.

## 0.1.0
- Initial Wayland layer-shell overlay (`droppy` / `toggle`) and companion GPUI settings app (`droppy-settings`).
