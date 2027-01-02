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
- **Multi-provider backends** — **AGY** (ACP stdio, default, supports images & approvals), **Pi** (RPC, images and optional reviewed project tools), **OpenCode**, **Codex**, **Claude** (streaming CLI JSON, text-only), **Ollama**, **OpenAI-compatible**, and **Anthropic** (HTTP SSE via `curl`, supports images).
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

## Pi with local Ollama models

In **Settings → Providers → Pi**, choose **Ollama**, select an installed model and click **Apply**. Use **Refresh** after adding models. **Pi default** returns to Pi’s own provider configuration. Both modes use the same tool controls. Web access works independently of a project folder.

The local mode uses a private temporary Pi model registry and the Ollama service at `127.0.0.1:11434`. It leaves Pi’s global settings and credentials alone. Use a locally stored model. The **Check** button verifies Pi and the installed model list. It does not send a prompt.

- Pi budgets 4K tokens for an ordinary model. **Create 8K**, **Create 16K** or **Create 32K** immediately adds a separate Ollama model profile sharing the source weights. The profile stays in Ollama even if you discard the Settings draft. Larger contexts can increase memory use. Check the loaded context with `ollama ps`.
- **Thinking** requests reasoning on compatible models. Thinking consumes part of the reply limit. Lower temperature for more consistent answers. Top P narrows the range of tokens the model can choose.
- Changes take effect on a new Pi session. Applying changes can reset conversation history.

### Switching local Pi models

Use **Ctrl + M** or click the model name. Choose an installed Ollama model, then **Fast** or **Think**. Changing either starts a fresh Pi session. The selection survives hiding and reopening the overlay until you quit or change the local model preferences in Settings. It leaves the saved AGY catalog and model unchanged.

### Working on a project with Pi

Click **Tools** in the expanded header or press **Ctrl+T**. Open **Folder**, navigate with the arrow keys and Enter, then choose **Use folder** for files and offline commands or **Files only** for listing, reading and searching. **Terminal**, **File changes**, **Desktop** and **Web** are independent switches. **Disconnect** removes the folder and file changes. Pick a narrow project directory without secrets. Tool results go to your selected model, which can be remote with Pi default.

Droppy recognizes common requests such as “run ls” and “find my resume” locally. When access is missing it offers a review before submission. Choose **Send draft** to continue or Esc to keep editing. For other wording open **Ctrl+T** directly. Changes take effect immediately, reset Pi’s backend conversation and survive hiding the panel. **Ctrl+N** starts a new chat with the saved defaults. **--revoke-grants** also restores those defaults. **--status** lists the enabled Pi tool names without disclosing the directory.

For persistent defaults use **Providers → Pi → Project tools** and **Apply**. Turn off **Terminal** to set `pi_files_only = true`. Existing project configurations keep terminal support. **Check** verifies the directory and dependencies.

Every action requires a separate approval. Click the request or press Page Down to inspect it before choosing Allow or Deny. Commands run offline with a read-only project mount. Commands such as `curl` cannot access the web and builds that write to the project may fail. **File changes** enables separate create and unique-text replacement tools. It never gives the shell write access.

Project mode requires Linux with Bubblewrap user namespaces, Node.js, ripgrep and util-linux installed under /usr/bin. Use a current Pi with RPC extension dialogs and the no-builtin-tools flag. Tested with Pi 1.12.0. Run `node --test scripts/test-pi-tools.mjs` to exercise the sandbox against temporary files.

### Pi desktop and research tools

Press **Ctrl+T** and enable **Desktop** for one chat, or set a default in **Settings → Providers → Pi**. Desktop starts off. Review the request before approving it, especially if you use a hosted Pi model.

| Try asking | Required access | What happens after approval |
| --- | --- | --- |
| “Check RAM usage” | Desktop | Samples CPU and RAM and queries NVIDIA usage when available. |
| “What Linux kernel am I running?” | Desktop | Reads distribution, kernel, CPU and uptime. |
| “List windows” | Desktop | Lists mapped Hyprland app classes without window titles. |
| “Open the editor” | Desktop | Requests a fixed desktop entry via gtk-launch. Options are Mousepad, Nautilus, Firefox and GNOME Calculator when installed. |
| “Read my clipboard” | Desktop | Sends up to 8 KiB of clipboard text to the model. Larger input is rejected. |
| “Take a screenshot” | Desktop | Select a region with the pointer or press Esc to cancel. The selected image goes directly to the model. Region selection skips window exclusions. |
| “Find files named notes” | Folder | Searches filenames without following symlinks. Skips .git and node_modules, with limits of 20 levels, 20,000 entries and 80 matches. |
| “Show Git status and diff” | Folder | Reads branch status and tracked changes against HEAD through separate reviewed tools. |
| “Open notes.txt” | Folder and Desktop | Opens a local Zenity text preview of the first 12 KiB. Close it to continue. |
| “Search the web for Rust documentation” | Web | Combines Bing web results, DuckDuckGo Instant Answers and Wikipedia. Returns up to eight ranked links and snippets. |

Web results are cached in memory for two minutes in the current Pi session. Repeated searches still require approval. A page request can list up to three URLs for one review. Each page is bounded to 256 KiB and a 15-second network deadline. PDF extraction requires Bubblewrap, prlimit and pdftotext and reads up to eight pages. Private addresses are blocked, including on redirects.

A denial ends tool use for the current turn. A new question can request access again. The per-turn limit is 24 tool calls. To check a local model's routing with Pi, set **DROPPY_EVAL_MODEL** to an installed local Ollama tag and run `cargo test --locked local_tool_routing -- --ignored --nocapture`. This opt-in test sends synthetic prompts to the local model. It allows only a fixture file read and system information, and denies search and shell execution.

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
| `Ctrl + M` | Open model & reasoning picker (AGY or local Pi) |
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
