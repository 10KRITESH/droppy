# Dropy

Press **Super + I** for the Rust chat overlay. Press **Enter** to send and **Shift + Enter** for a line break. Click the arrow to send or the square to stop. Scroll through replies with the wheel, touchpad, or Page Up and Page Down. Details shows the full error when a turn fails.

**Click the model name or the orb, or press Ctrl + M**, to open the model picker between turns. Select a model, then a reasoning level. The picker runs `agy models` on demand using exact variant IDs. Refresh shows live progress (`Refreshing…`). Selections persist in `~/.local/state/dropy/model.json`.

## Screen awareness

When opened, Dropy captures the screen **before** showing its overlay (using native `zwlr_screencopy_manager_v1`, with automatic `grim` fallback) and keeps the downscaled JPEG q80 image purely in memory — never written to disk. A removable thumbnail chip appears above the composer with the active window title.

- Screenshots are **one-shot** per open and clear automatically after your first submitted message.
- Click the chip (or press **Ctrl + Shift + X**, or **Backspace** on an empty draft) to drop it before sending.
- Press **Ctrl + Shift + S** to recapture the screen or **Ctrl + Shift + R** for interactive region capture (`slurp`).
- Active windows matching `ignore_windows` in `~/.config/dropy/config.toml` (password managers, private/incognito browsing) are skipped automatically.
- Image bytes are never counted toward Dropy's local context rollover limits.

## Configuration

Optional `~/.config/dropy/config.toml`:

```toml
auto_approve_default = false
screen_capture = "auto" # "auto" | "window" | "manual"
max_image_width = 1280
ignore_windows = ["keepassxc", "1password", "bitwarden", "seahorse", "private browsing", "incognito"]
```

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

Single-instance IPC runs over a private `0o600` Unix domain socket (`$XDG_RUNTIME_DIR/dropy.sock`) guarded by `$XDG_RUNTIME_DIR/dropy.lock` so stale sockets self-heal cleanly.

## Safe mode & auto-approval

**Safe mode is enabled by default.** Click the **Safe mode** / **Auto-approve** badge in the header between turns to toggle `--dangerously-skip-permissions` for the current session (restarts AGY while keeping Dropy's conversation ID). You can change the startup default with `auto_approve_default` in `~/.config/dropy/config.toml`.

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
