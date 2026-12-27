# Dropy

Press **Super + I** for the Rust chat overlay. Press **Enter** to send and **Shift + Enter** for a line break. Click the arrow to send or the square to stop. Scroll through replies with the wheel, touchpad, or Page Up and Page Down. Details shows the full error when a turn fails.

**Click the model name or the orb, or press Ctrl + M**, to open the model picker between turns. Select a model, then a reasoning level. The picker runs `agy models` on demand using exact variant IDs. Refresh shows live progress (`Refreshing…`). Selections persist in `~/.local/state/dropy/model.json`.

## Screen awareness

When opened, Dropy captures the screen **before** showing its overlay (using native `zwlr_screencopy_manager_v1`, with automatic `grim` fallback) and keeps the downscaled JPEG q80 image in memory until submission or dismissal. Submitted images go to AGY, whose own retention settings apply. A removable thumbnail chip appears above the composer with the active window title.

- Screenshots are **one-shot** per open and clear automatically after your first submitted message.
- Click the chip (or press **Ctrl + Shift + X**, or **Backspace** on an empty draft) to drop it before sending.
- Press **Ctrl + Shift + S** to recapture the screen or **Ctrl + Shift + R** for interactive region capture (`slurp`).
- Full-screen and window capture require Hyprland window information. Dropy checks before and after capture and skips the attachment if any visible window on any display matches the ignore list, the focused window or monitor changes, or the checks fail. Older compositors without visibility information may cause extra skips. Window mode requires valid geometry.
- Region selection is explicit and bypasses the window filter. Check the selected area before sending. Use manual mode for sensitive desktops because window titles and visibility checks cannot detect every private pixel.
- Image bytes are never counted toward Dropy's local context rollover limits.

## Configuration

Optional `~/.config/dropy/config.toml`:

```toml
auto_approve_default = false
screen_capture = "auto" # "auto" | "window" | "manual"
max_image_width = 1280
ignore_windows = ["keepassxc", "1password", "bitwarden", "seahorse", "private browsing", "incognito"]
```

Missing settings use the defaults above. Invalid or unreadable configuration, including unknown keys, disables automatic capture and auto-approval. Custom ignore patterns extend the built-in list.

Diagnostic events (no prompts, replies, or screenshots) are written to a capped rotating log at `~/.local/state/dropy/dropy.log`.

## Session controls & shortcuts

| Input | Effect |
| --- | --- |
| Super + I or outside click | Toggle or hide the UI. Submitted work keeps running. |
| Enter / Shift + Enter | Send (or retry on error) / insert a line break. |
| Ctrl + C / Ctrl + Shift + C | Copy selection (or latest answer) / always copy latest answer. |
| Ctrl + X / Ctrl + V | Cut / paste via `wl-copy` and `wl-paste`. |
| Ctrl + Z / Ctrl + Shift + Z | Undo / redo in the draft input. |
| Ctrl + Left/Right, Ctrl + Backspace/W/Delete | Word navigation and word deletion. |
| Ctrl + Shift + S / Ctrl + Shift + R / Ctrl + Shift + X | Recapture screen / region capture / dismiss attached screenshot. |
| Esc | Close the model menu, otherwise stop the current local request and hide. |
| Ctrl + N | Stop the local request and start a clean conversation. |
| Ctrl + Q or × | Quit both Dropy and the local AGY client. |
| `~/personal_apps/dropy/toggle --with-screen` | Open with full-screen capture via Unix socket IPC. |
| `~/personal_apps/dropy/toggle --region` | Open with `slurp` region capture via Unix socket IPC. |
| `~/personal_apps/dropy/toggle --status` | Print live JSON status from the running instance. |
| `~/personal_apps/dropy/toggle --quit` | Quit even when hidden. |

Dropy requires a private, user-owned runtime directory. Single-instance IPC runs over a private `0o600` Unix domain socket (`$XDG_RUNTIME_DIR/dropy.sock`) guarded by `$XDG_RUNTIME_DIR/dropy.lock` so stale sockets self-heal cleanly.

## Safe mode & auto-approval

**Safe mode is enabled by default.** Click the **Safe mode** / **Auto-approve** badge in the header between turns to toggle `--dangerously-skip-permissions` for the current session (restarts AGY while keeping Dropy's conversation ID). You can change the startup default with `auto_approve_default` in `~/.config/dropy/config.toml`.

## Runtime and privacy

Use an AGY version with ACP image input, session resume and model selection. Dropy checks ~/.local/bin/agy and then PATH. Install the agent definition alongside the executable or set DROPY_DIR to the installation root. Both approval modes use the AGY terminal sandbox. Dropy cancels interactive permission requests it cannot display.

After 32 completed turns or 96 KiB of conversation text, Dropy starts a new session with short quoted excerpts of the last three user requests. Model output cannot trigger rollover through a handoff tag. Responses stop with a visible notice at 1 MiB.

Absolute XDG_CONFIG_HOME, XDG_STATE_HOME and XDG_CACHE_HOME override the home directory defaults. Dropy optionally reads ryoku/colors.json from the cache directory and ryoku/shell.json from the configuration directory. Fontconfig supplies fallback fonts when the preferred local fonts are absent.

## Code layout

- The Wayland loop owns surfaces, scheduling, and IPC. Its dispatch module translates compositor events, input handles shortcuts and pointer actions, and the platform-independent app module manages AGY turns and model discovery.
- The renderer owns pixel conversion and damage tracking. Draft layout, transcript layout, widgets, and shell drawing live in separate modules.
- Capture checks the desktop through the privacy module and shares one box filter between native and PNG image paths.
- The model picker parses AGY catalog IDs and delegates state reads and atomic writes to the storage module. Preview and benchmark commands live in devtools.

## Build and verification

```sh
cargo fmt --check
cargo clippy --offline --all-targets -- -D warnings
cargo test --release --offline
cargo build --release --offline
install -m755 target/release/dropy .toggle-new
mv -f .toggle-new toggle
./toggle --bench
./toggle --preview "$(mktemp -d)"
```

The renderer uses Rust, Wayland layer shell, Hyprland focus-grab, `zwlr_screencopy_manager_v1`, `tiny-skia`, cached glyph alpha masks, Inter + JetBrains Mono (lazy-loaded), and `libxkbcommon`. Code blocks render in monospace with a clickable **Copy** button; `http(s)://` links open via `xdg-open` while `file://` URLs and raw HTML tags are stripped.
