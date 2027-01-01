<div align="center">

<img src="assets/droppy.svg" width="96" alt="droppy logo">

# droppy

**A lightweight Rust Wayland chat overlay for multiple AI backends**

![droppy expanded overlay](docs/assets/expanded.png)

Press **Super + I** to open a compact desktop chat. Ask questions, attach a screenshot, or approve tool calls — all from a fast `tiny-skia` layer-shell overlay with a companion **droppy-settings** GUI (`gpui-kit`).

[![Rust](https://img.shields.io/badge/Rust-2024-000000?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Wayland](https://img.shields.io/badge/Wayland-layer--shell-FFB13B?style=flat-square&logo=wayland&logoColor=black)](https://wayland.freedesktop.org)
[![Hyprland](https://img.shields.io/badge/Hyprland-compositor-58E1FF?style=flat-square)](https://hyprland.org)

</div>

---

## Performance

Measured on Linux (`x86_64`, release build):

| Metric | Value |
| --- | ---: |
| Overlay binary (stripped) | **3.4 MiB** |
| Cold `--status` | **~1.1 ms** |
| Settled frame | **~222 µs** |
| Caret-only blink frame | **~1.4 µs** |
| 12-turn transcript scroll | **~279 µs** |

---

## Features

- **Wayland overlay** — `zwlr_layer_shell_v1` panel with Hyprland focus-grab click-outside dismissal, pointer/keyboard input, and `Super + I` toggle.
- **Multi-provider backends** — **AGY** (ACP stdio, default, supports images & approvals), **Pi** (isolated RPC, supports images), **OpenCode**, **Codex**, **Claude** (streaming CLI JSON, text-only), **Ollama**, **OpenAI-compatible**, and **Anthropic** (HTTP SSE via `curl`, supports images).
- **Companion settings app** — Standalone `droppy-settings` GUI (`Ctrl + ,` or `droppy --settings`) with live preview, provider setup, OS keyring UI, quick prompts, and diagnostics.
- **Privacy-aware screen capture** — Manual by default (`screen_capture = "manual"`), with focused-output, window, or region capture (`zwlr_screencopy_manager_v1`, `grim`/`slurp` fallback), Hyprland private-window checks, and a removable thumbnail chip.
- **Rich transcript** — Markdown rendering, fenced code blocks with **Copy**, clickable HTTPS links, error **Details**, prompt history, and draft undo/redo.
- **Command approvals** — Ask first by default, optional AGY sandbox, rejected `terminal/*` RPC calls (`-32601`), session-scoped **Always allow** grants, OS keyring storage via `secret-tool`, and `curl -q -g -K -` with HTTPS enforcement for remote endpoints.

---

## Quick Start

### Prerequisites

- Linux with **Wayland** (**Hyprland** recommended; required for focus-grab and private-window checks).
- **Rust** toolchain (edition 2024).
- **Settings GUI build libs:** `pkg-config`, `libxcb1-dev`, `libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libwayland-dev`, `libvulkan-dev`, `libfontconfig1-dev`, `libfreetype-dev`, `libssl-dev`.
- **Optional tools** (install only what you use): `agy`, `pi`, `opencode`, `codex`, `claude`, `curl`, `secret-tool` (`libsecret`), `wl-clipboard`, `xdg-open`, `grim`, `slurp`, `notify-send`.

### Build & Install

```bash
git clone https://github.com/10KRITESH/droppy.git
cd droppy

# Build both binaries
cargo build --release --locked
cargo build --release --locked --manifest-path settings/Cargo.toml

# Install into ~/.local (droppy, droppy-settings, toggle symlink, agent definition, .desktop files, icon)
./scripts/install.sh
```

Bind in Hyprland:

```ini
bind = SUPER, I, exec, ~/.local/bin/droppy --toggle
```

### Uninstall

```bash
droppy --quit
./scripts/uninstall.sh
```

User config (`~/.config/droppy`) and state (`~/.local/state/droppy`) are preserved.

---

## Reading and quoting replies

Replies default to one or two sentences or a few bullets. Ask for more detail when needed. The view stays in place as replies grow. Enable **Auto-scroll while streaming** to follow the last line.

Drag over text in a reply, including earlier messages, to select it. Drag past the top or bottom to scroll. **Ask** attaches the selection as a quote (up to 16 KiB) and keeps your current draft. Type a question and press Enter to send. Click **×** to remove the quote. Press Escape to clear an active selection.

## Configuration

Edit settings visually with `droppy --settings` (`Ctrl + ,`), or modify `~/.config/droppy/config.toml`:

```toml
auto_scroll = false            # opt in to following the latest line
auto_approve_default = false
sandbox_default = false         # AGY, applied to new chats
screen_capture = "manual"      # "auto" | "window" | "manual"
camera_mode = "full"           # "full" | "window" | "region"
escape_mode = "cancel"         # "cancel" | "hide"

[provider]
active = "agy"                 # "agy" | "pi" | "opencode" | "codex" | "claude" | "ollama" | "openai-compat" | "anthropic"
# endpoint = "http://127.0.0.1:11434"
# model = ""
# key_name = "openai"          # OS keyring entry name only — never store raw keys here
env_fallback = false
```

Invalid or unreadable configs fall back to safe mode (disabling automatic capture and auto-approval).

---

## CLI & IPC

| Command | Effect |
| --- | --- |
| `droppy` / `droppy --toggle` | Toggle the overlay open or hidden |
| `droppy --with-screen` | Open or recapture with focused-output screenshot |
| `droppy --region` | Open or recapture with interactive region selection |
| `droppy --status` | Print live JSON status |
| `droppy --settings` | Launch `droppy-settings` |
| `droppy --reload` | Reload `config.toml` in the running instance |
| `droppy --revoke-grants` | Revoke session-scoped **Always allow** grants |
| `droppy --cancel-task` | Cancel the active turn |
| `droppy --quit` | Stop the overlay and active backend process |
| `droppy --key-status` | Check keyring entry (`{"ok", "configured", "status"}` or `{"ok": false, "configured": false, "status", "message"}`) |
| `droppy --key-store` / `--key-clear` | Save or remove an API key via `secret-tool` (JSON on stdin, `{"ok", "message"}` on stdout) |
| `droppy --ollama-models` / `--test-provider` | Probe Ollama models or test a provider config |

*(Replies larger than 64 KiB / 1024 lines fall back to a plain preview without Markdown copy pills; replies exceeding 1 MiB abort the turn. Selected models persist in `~/.local/state/droppy/model.json`. Opt-in `env_fallback` reads only the active provider's standard API-key env var when keyring lookup is absent. Development builds and `--features devtools` also include `--preview <dir>` and `--bench`.)*

---

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Super + I` / outside click | Toggle or hide overlay |
| `Enter` / `Shift + Enter` | Send / newline |
| `Ctrl + ,` | Open `droppy-settings` |
| `Ctrl + M` | Open model & reasoning picker |
| `Ctrl + P` | Open saved quick prompts |
| `Ctrl + Shift + S` / `R` / `X` | Full capture / region capture / dismiss screenshot |
| Drag across a reply | Highlight text, then choose **Copy** or **Ask** |
| `Ctrl + C` / `Ctrl + Shift + C` | Copy selection / copy the whole latest reply |
| `Ctrl + X` / `Ctrl + V` | Cut / paste in the composer |
| `Ctrl + Z` / `Shift + Z` | Undo / redo draft |
| `↑` / `↓` at row edge | Browse prompt history |
| `Page Up` / `Page Down` / wheel | Scroll transcript |
| `Tab` / `Shift + Tab` | Navigate approval bar when active |
| `Esc` | Close picker or hide overlay |
| `Ctrl + N` | Start a new chat |
| `Ctrl + Q` | Quit |

---

## Security Notes

- **Ask first is the default.** Ordinary AGY chats start without OS sandboxing. Command approval prompts still apply. Use **Settings → Privacy → Sandbox new AGY chats** to change the default, or the padlock for the current chat. A settings reload preserves the current chat. Press Ctrl+N to use the saved default. Auto-approval, screenshot submission and invalid configuration require sandboxing. After a protected turn, sandboxing stays on for that chat. `droppy --status` reports the AGY sandbox choice separately from `auto_approve`.
- **Sandbox checks.** Droppy verifies `--sandbox` availability via `agy acp --help` before launching with sandboxing and rejects client `terminal/*` RPC calls (`-32601`). Manual disabling of `--sandbox` is blocked whenever auto-approval is on, a screenshot is attached, or a conversation has already started. One-time **Allow** / **Deny** strictly send `allow_once` / `reject_once`; **Always allow** is scoped to the exact tool name and canonical input for the current session.
- **Approval details** truncate upstream payloads with exact char counts, use `… [more]` for local expandable overflow (`Page Up`/`Page Down` when multi-page), and preserve multiline review boundaries.
- **Pi** runs isolated (`--no-tools`, `--no-extensions`, `--no-mcp`, `--no-skills`, `--no-context-files`, `--no-approve`, `current_dir("/")`).
- **OpenCode, Codex, and Claude** never receive auto-approve flags.
- **Remote HTTP endpoints** must use `https://`; API keys are stored in the OS keyring via `secret-tool`.
- **Screenshots** stay in memory only and are cleared after submit or dismissal. Full and window captures require Hyprland window checks; region capture is explicit.

See [SECURITY.md](SECURITY.md) for details and reporting.

---

## Project Layout

```text
droppy/
├── .agents/agents/droppy-chat.md   # AGY agent prompt & tool list
├── src/                            # Wayland overlay crate (droppy)
│   ├── agy/                        # ACP stdio client & protocol
│   ├── backend/                    # HTTP SSE (curl) & CLI/Pi backends
│   ├── capture/                    # screencopy, grim/slurp & privacy checks
│   ├── render/                     # tiny-skia renderer, caches, tokens & widgets
│   └── wayland/                    # layer-shell loop, dispatch, input & view
├── settings/                       # Companion GPUI crate (droppy-settings)
├── packaging/                      # PKGBUILD & .desktop entries
├── scripts/                        # install.sh & uninstall.sh
├── docs/assets/                    # Preview screenshots
├── .github/                        # CI, release workflow & issue templates
├── CHANGELOG.md
├── CONTRIBUTING.md
└── SECURITY.md
```

---

## Development

```bash
# Overlay
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
XDG_CONFIG_HOME=/tmp/droppy-cfg XDG_CACHE_HOME=/tmp/droppy-cache XDG_STATE_HOME=/dev/null DROPPY_DIR="$PWD" cargo test --locked

# Settings GUI
cargo fmt --manifest-path settings/Cargo.toml --check
cargo clippy --manifest-path settings/Cargo.toml --locked --all-targets --features driver -- -D warnings
cargo test --manifest-path settings/Cargo.toml --locked --features driver
```

## Compatibility

- **Hyprland (Wayland):** Primary supported environment.
- **Sway / wlroots / KDE Plasma (Wayland):** Untested; degraded (no focus-grab click-outside or `hyprctl` privacy checks).
- **GNOME Shell (Mutter) & X11:** Unsupported for the overlay (`zwlr_layer_shell_v1` required).

## License

This repository does not currently include a license file.

---

<div align="center">

**Built by [Kritesh Goud](https://github.com/10KRITESH)**

</div>
