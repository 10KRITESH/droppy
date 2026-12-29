<div align="center">

<img src="assets/droppy.svg" width="96" alt="">

# droppy

**A Small Rust Wayland Chat Overlay for Multiple AI Backends**

Press **Super + I** to open a compact desktop chat. Ask questions, attach a screenshot, or use agent tools — all from a lightweight layer-shell overlay with a companion **droppy-settings** app and support for AGY ACP, OpenCode, Codex, Claude, Ollama, OpenAI-compatible, and Anthropic APIs.

[![Rust](https://img.shields.io/badge/Rust-2024-000000?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Wayland](https://img.shields.io/badge/Wayland-layer--shell-FFB13B?style=flat-square&logo=wayland&logoColor=black)](https://wayland.freedesktop.org)
[![Hyprland](https://img.shields.io/badge/Hyprland-compositor-58E1FF?style=flat-square)](https://hyprland.org)
[![AGY](https://img.shields.io/badge/AGY-ACP%20client-8E75B2?style=flat-square)](https://antigravity.google)

</div>

---

## 📸 How It Works

```
  Super + I / toggle CLI
         │
         ▼
  ┌─────────────────────────────────────────────────────────┐
  │              droppy — Wayland layer-shell                │
  │                                                         │
  │  1. Single-instance IPC via $XDG_RUNTIME_DIR/droppy.sock │
  │  2. Optional screen capture (wlr-screencopy / grim)     │
  │     with privacy checks and a removable thumbnail chip  │
  │  3. Composer: text draft + screenshot + model picker    │
  │  4. tiny-skia renderer → SHM buffers → damage + frames  │
  └───────────────────────────┬─────────────────────────────┘
                              │
         ┌────────────────────┼────────────────────┐
         ▼                    ▼                    ▼
  ┌──────────────┐   ┌─────────────────┐   ┌───────────────┐
  │   AGY ACP    │   │  Streaming CLIs │   │  HTTP SSE via │
  │ (default)    │   │                 │   │     curl      │
  │              │   │ • OpenCode      │   │               │
  │ JSON-RPC 2.0 │   │ • Codex         │   │ • Ollama      │
  │ over stdio,  │   │ • Claude        │   │ • OpenAI-     │
  │ tool calls,  │   │ (no auto-       │   │   compat      │
  │ permissions, │   │  approve flags) │   │ • Anthropic   │
  │ terminal/*   │   │                 │   │               │
  │ rejected     │   │                 │   │ OS keyring /  │
  │ (-32601)     │   │                 │   │ opt-in env    │
  └──────┬───────┘   └────────┬────────┘   └───────┬───────┘
         └────────────────────┼────────────────────┘
                              ▼
  ┌─────────────────────────────────────────────────────────┐
  │                     Transcript UI                       │
  │                                                         │
  │  • Markdown, inline code, fenced code blocks with Copy  │
  │  • Clickable HTTPS links, Details view for errors       │
  │  • Model + reasoning picker, session resume/rollover    │
  │  • Safe mode (default) or AGY Auto-approve              │
  │  • Companion GPUI settings app (droppy-settings)         │
  └─────────────────────────────────────────────────────────┘
```

---

## ✨ Features

| Feature | Description |
|---------|-------------|
| **Wayland Overlay** | Layer-shell panel with Hyprland focus-grab, pointer/keyboard input, and `Super + I` toggle |
| **Multi-Provider Backends** | **AGY** (ACP stdio, default), **OpenCode**, **Codex**, **Claude** (streaming CLI JSON), **Ollama**, **OpenAI-compatible**, and **Anthropic** (HTTP SSE via `curl`) |
| **Companion Settings App** | Standalone `droppy-settings` binary (`gpui-kit`) launched via `Ctrl + ,` or `./toggle --settings` |
| **Screenshot Button** | Camera button in the expanded composer captures according to `camera_mode` (`"full"` targeting the focused output by default, `"window"`, or `"region"`) |
| **Screen Awareness** | Manual capture by default (`screen_capture = "manual"`), with optional `"auto"` or `"window"` capture on open and a removable thumbnail chip |
| **Privacy Checks** | Skips full/window capture when visible windows match the ignore list, focus changes mid-capture, or checks fail |
| **Rich Transcript** | Markdown rendering, fenced code blocks with **Copy**, clickable HTTPS links, error Details, and scrolling |
| **Command Tools** | For AGY, the agent definition exposes `run_command`, file, task, and web tools; droppy passes `--sandbox` to `agy` (enforced by the external `agy` binary, not verified by droppy). OpenCode, Codex, and Claude never receive auto-approve flags. |
| **Tool Approvals** | In AGY Safe mode, displays an **Allow / Always allow / Deny** bar (compact 2 lines, click text area to expand up to 6 lines; **Always allow** hidden below `300px` bar width). Allow / Deny require `allow_once` / `reject_once`, and Always allow is scoped to the exact tool name and command/target/args for the current session |
| **ACP Terminals** | Does not advertise unsandboxed client `terminal/*` execution (incoming requests fail closed with `-32601`); AGY commands run via AGY's own `run_command` inside `--sandbox` |
| **Session Handling** | Local context rollover, 1 MiB reply cap, cancellation, and fresh sessions after errors or interruption |
| **Model & Quick Prompt Pickers** | Lists live AGY models on demand, persists selection, and supports reusable saved quick prompts (`Ctrl + P`) |
| **Privacy Hardening** | Private runtime socket/lockfile, capped logs and buffers, zeroized transient buffers, OS keyring via `secret-tool`, fail-closed config |

---

## 🛠️ Tech Stack

| Layer | Technology | Purpose |
|-------|-----------|---------|
| **Language** | Rust 2024 | Native binaries, no web runtime |
| **Wayland** | `wayland-client` + layer shell | Overlay surface, input regions, focus grab |
| **Compositor** | Hyprland | Focus detection, screen capture privacy checks |
| **Rendering** | `tiny-skia` + SHM buffers | Cached vector UI, text, markdown, damage tracking |
| **Settings UI** | `gpui-kit` (separate crate) | Standalone `droppy-settings` configuration GUI |
| **Text** | `xkbcommon`, `ttf-parser`, fontconfig fallback | Keyboard handling and glyph raster cache |
| **AI Backends** | AGY ACP, OpenCode, Codex, Claude, Ollama, OpenAI-compat, Anthropic | Streaming chat, tools (CLI/ACP), images (AGY & HTTP) |
| **HTTP / Keyring** | `curl -K -`, `secret-tool` (libsecret) | Bounded SSE streaming and OS keyring API key storage |
| **Capture** | `zwlr_screencopy_manager_v1`, `grim`, `slurp` | Focused output, window, and region screenshots |
| **Imaging** | `jpeg-encoder`, `png` | Downscaled JPEG attachments (configurable `jpeg_quality`) and thumbnails |
| **Config / State** | `serde`, `toml`, `toml_edit`, JSON | `config.toml` and `model.json` persistence |
| **IPC** | Unix domain socket + lockfile | Single-instance toggle, status, reload, quit commands |

---

## 🚀 Getting Started

### Prerequisites

- Linux with **Wayland** (Hyprland recommended; needed for focus detection and privacy checks)
- **Rust** toolchain (edition 2024)
- **Build libraries for `droppy-settings`** (if building the settings GUI): `pkg-config`, `libxcb1-dev`, `libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libwayland-dev`, `libvulkan-dev`, `libfontconfig1-dev`, `libfreetype-dev`, `libssl-dev`
- **Provider dependencies** (install only what you use):
  - **AGY** (default): `agy` at `~/.local/bin/agy` or on `PATH`, signed in, with ACP image input, resume, and model selection support (optional when using another provider)
  - **CLI providers**: `opencode`, `codex`, or `claude` on `~/.local/bin`, `~/.npm-global/bin`, or `PATH`
  - **HTTP providers** (Ollama, OpenAI-compatible, Anthropic): `curl`
  - **API key storage**: `secret-tool` (from `libsecret`) for storing/reading keys in the OS keyring
- Optional desktop tools: `wl-copy` / `wl-paste` (clipboard), `xdg-open` (links), `grim` / `slurp` (capture fallbacks)

### 1. Clone & Build

Build and install **both** the overlay (`toggle`) and the companion settings GUI (`droppy-settings`) side by side, since `--settings` and `Ctrl + ,` execute `droppy-settings` from the same directory as `toggle`:

```bash
git clone https://github.com/10KRITESH/dropy.git
cd dropy

# Overlay binary
cargo build --release
install -m755 target/release/droppy .toggle-new
mv -f .toggle-new toggle

# Settings GUI binary (separate crate)
cargo build --release --manifest-path settings/Cargo.toml
install -m755 settings/target/release/droppy-settings .droppy-settings-new
mv -f .droppy-settings-new droppy-settings
```

> **Offline builds:** Add `--offline` to `cargo` commands only when your Cargo registry is already cached locally.
>
> **Agent path:** When using AGY, droppy expects the installation root to be an absolute path containing `.agents/agents/droppy-chat.md`. By default it looks next to the executable; set `DROPPY_DIR` to override.

### 2. Configure (Optional)

You can configure droppy using `./toggle --settings` (`Ctrl + ,`), or edit `~/.config/droppy/config.toml` directly:

```toml
auto_approve_default = false
screen_capture = "manual"      # "auto" | "window" | "manual"
camera_mode = "full"           # "full" | "window" | "region"
capture_delay_ms = 0           # 0..=5000
jpeg_quality = 80              # 60..=95
max_image_width = 1280         # 640..=3840
escape_mode = "cancel"         # "cancel" | "hide"
permission_timeout_mins = 10   # 2..=30
ignore_windows = [
  "keepassxc",
  "1password",
  "bitwarden",
  "seahorse",
  "private browsing",
  "incognito",
]

[provider]
active = "agy"                 # "agy" | "opencode" | "codex" | "claude" | "ollama" | "openai-compat" | "anthropic"
# endpoint = "http://127.0.0.1:11434"
# model = ""
# key_name = "openai"          # keyring entry name only — never put raw API keys in config.toml
env_fallback = false
```

Missing settings use the defaults above. Additional boolean toggles (`start_expanded`, `new_chat_on_open`, `confirm_quit_active`, `prewarm_session`, `auto_scroll`, `show_tool_activity`, `notify_on_finish`, `notify_on_permission`, `warn_region_capture`, `show_attachment_size`), `[appearance]`, `[[presets]]`, and `[[quick_prompts]]` are supported and editable via `droppy-settings`.

`ignore_windows` entries extend the 6 protected built-in patterns above. Invalid or unreadable configuration, including unknown keys, puts droppy into safe mode and disables automatic capture and auto-approval. `ignore_windows` accepts at most 64 custom nonblank entries of up to 128 UTF-8 bytes each. An invalid reload also stops an elevated AGY client.

### 3. Run

```bash
./toggle
```

Bind `Super + I` in Hyprland (adjust the path to where you installed droppy):

```ini
bind = SUPER, I, exec, ~/personal_apps/dropy/toggle
```

- **Overlay:** press `Super + I` to open or hide it
- **Settings:** press `Ctrl + ,` or run `./toggle --settings`
- **Screenshots:** click the camera button in the expanded composer, `Ctrl + Shift + S`, or `Ctrl + Shift + R`
- **Quit:** `Ctrl + Q` or `./toggle --quit`

### 4. Upgrade

Stop the running overlay owner before replacing either binary:

```bash
./toggle --quit
git pull

cargo build --release
install -m755 target/release/droppy .toggle-new
mv -f .toggle-new toggle

cargo build --release --manifest-path settings/Cargo.toml
install -m755 settings/target/release/droppy-settings .droppy-settings-new
mv -f .droppy-settings-new droppy-settings
```

### 5. Uninstall

Stop the running instance, remove your Hyprland keybind, and delete the artifacts you no longer want:

```bash
./toggle --quit
rm -f toggle droppy-settings
rm -rf ~/.config/droppy
rm -rf ~/.local/state/droppy        # model.json, droppy.log, droppy.log.1
rm -f "${XDG_RUNTIME_DIR}/droppy.sock" "${XDG_RUNTIME_DIR}/droppy.lock"
```

- Remove the `bind = SUPER, I, exec, ...` line from your Hyprland config.
- Remove the repository directory (including `.agents/agents/droppy-chat.md`).
- **Optional OS keyring cleanup** (for any API keys you stored via droppy / `droppy-settings`):
  ```bash
  secret-tool clear service droppy key openai
  secret-tool clear service droppy key anthropic
  secret-tool clear service droppy key ollama
  ```
  (Replace the key name if you configured a custom `key_name`.)

---

## 📡 CLI & IPC Reference

IPC commands forward to the running instance over a private `0o600` Unix socket (`$XDG_RUNTIME_DIR/droppy.sock`), guarded by `$XDG_RUNTIME_DIR/droppy.lock`. `--settings`, `--ollama-models`, `--test-provider`, `--key-*`, `--preview`, and `--bench` run directly without starting the overlay.

| Command | Effect |
| --- | --- |
| `./toggle` / `./toggle --toggle` | Toggle the overlay open or hidden. Submitted work keeps running while hidden. |
| `./toggle --with-screen` | Open or recapture with a full capture of the focused output. Prints `{"status":"busy"}` and exits 0 if a capture is already active. Disabled when configuration is invalid. |
| `./toggle --region` | Open or recapture with interactive `slurp` region selection. Prints `{"status":"busy"}` and exits 0 if a capture is already active. |
| `./toggle --status` | Print live JSON status (see below), or `{"status":"not_running"}` when inactive. |
| `./toggle --settings` | Exec the sibling `droppy-settings` GUI binary. |
| `./toggle --reload` | Reload `config.toml` in the running instance. |
| `./toggle --revoke-grants` | Revoke all session-scoped **Always allow** permission grants. |
| `./toggle --cancel-task` | Cancel the active turn in the running instance. |
| `./toggle --ollama-models` | Read an optional JSON string endpoint from stdin and print `{"ok": ..., "models": [...]}`. |
| `./toggle --test-provider` | Read a `ProviderConfig` JSON object from stdin and test connectivity; prints `{"ok": ..., "message": ...}`. |
| `./toggle --key-status` | Read `{"key_name": "..."}` from stdin and print `{"configured": true\|false}`. |
| `./toggle --key-store` | Read `{"key_name": "...", "secret": "..."}` from stdin and save the secret to the OS keyring via `secret-tool`. |
| `./toggle --key-clear` | Read `{"key_name": "..."}` from stdin and remove the secret from the OS keyring via `secret-tool`. |
| `./toggle --quit` | Stop the running overlay and its active backend child process, even when hidden. |
| `./toggle --preview <directory>` | Render sample UI frames (`compact.png`, `models.png`, `composer.png`, `expanded.png`, `retry.png`, `rich.png`, `approval.png`) into the given directory. Set `DROPPY_PREVIEW_FRAMES=1` to render the full preview frame set. |
| `./toggle --bench` | Run renderer and layout micro-benchmarks. |

*(Internal flag: `--settings-preview` renders a single RGBA PNG to stdout from JSON on stdin for `droppy-settings`'s live preview.)*

### `--status` Example

```json
{
  "status": "running",
  "visible": true,
  "waiting": false,
  "provider": "agy",
  "model": "gemini-helium-high",
  "auto_approve": false,
  "active_grants": 0
}
```

---

## ⌨️ Controls & Shortcuts

| Input | Effect |
| --- | --- |
| Super + I or outside click | Toggle or hide the UI. Submitted work keeps running. |
| Enter / Shift + Enter | Send / insert a line break. After an error, Enter on an empty draft restores the question for review and keeps any newly attached screenshot. Press Enter again to send. |
| Ctrl + , | Open `droppy-settings`. |
| Ctrl + C / Ctrl + Shift + C | Copy selection (or latest non-error answer) / copy latest answer (including errors). Editing and copy shortcuts are disabled while the model picker is open. |
| Ctrl + X / Ctrl + V | Cut / paste via `wl-copy` and `wl-paste`. |
| Ctrl + Z / Ctrl + Shift + Z | Undo / redo in the draft input. |
| Ctrl + Left/Right, Ctrl + Backspace/W/Delete | Word navigation and word deletion. |
| Camera button / Ctrl + Shift + S / Ctrl + Shift + R / Ctrl + Shift + X | Camera (in expanded composer, uses `camera_mode`) / full capture / region capture / dismiss attached screenshot. |
| Ctrl + M or click Pip or the model name | Open the model picker between turns. |
| Ctrl + P | Open saved quick prompts. Click a row or press Enter to insert without sending. |
| ↑ / ↓ at the first / last draft row | Browse up to 50 submitted prompts in this chat. Down past the newest restores your draft. Ctrl + N clears history. |
| Copy icon | Copy a completed reply including Markdown, or the full error beside Details. A checkmark confirms success. |
| Up / Down / Left / Right / Tab | Move caret in draft, or navigate the model/quick-prompt picker when open (`Left`/`Right`/`Tab` switch family vs reasoning). |
| Wheel | Scroll the transcript, or step the model/quick-prompt picker when open. |
| Page Up / Page Down | Scroll the transcript. |
| Esc | Close the open picker; otherwise hide the overlay (and cancel the active request when `escape_mode = "cancel"`). |
| Ctrl + N | Stop the local request and start a clean conversation. |
| Ctrl + Q or × | Quit both droppy and the active backend process. |

**Permission bar (AGY):** when AGY requests permission for a tool, choose **Allow**, **Always allow**, or **Deny** above the composer. Click the approval text area to expand or collapse long commands (up to 6 lines); below `300px` bar width, **Always allow** is hidden to preserve space for **Allow** and **Deny**. One-time **Allow** and **Deny** strictly require `allow_once` / `reject_once` (never falling back to `allow_always` / `reject_always`). **Always allow** is scoped to the exact tool name and command/target/args for the current AGY session (not every future call of that tool), and resets on untrusted image turns, new chats, errors, restarts, or `./toggle --revoke-grants`. Denied or superseded requests are rejected without running the tool.

---

## 🖼️ Screen Awareness & Privacy

Capture is manual by default (`screen_capture = "manual"`). With automatic capture enabled, droppy captures the screen **before** showing its overlay (using native `zwlr_screencopy_manager_v1`, with automatic `grim` fallback) and keeps the downscaled JPEG image (quality set by `jpeg_quality`, default `80`, range `60..=95`) in memory until submission or dismissal. Submitted images go to the active provider, whose own retention settings apply.

- Image attachments are supported by **AGY**, **Ollama**, **OpenAI-compatible**, and **Anthropic**; CLI streaming providers (OpenCode, Codex, Claude) reject in-memory image attachments.
- Screenshots are **one-shot** per open and clear automatically after your first submitted message.
- Click the chip (or press **Ctrl + Shift + X**, or **Backspace** on an empty draft) to drop it before sending.
- Click the camera button in the expanded composer to capture using `camera_mode` (`"full"` focused output by default, `"window"`, or `"region"`), press **Ctrl + Shift + S** for a full capture of the focused output, or press **Ctrl + Shift + R** for interactive region capture (`slurp`).
- Full and window capture require Hyprland window information. droppy checks before and after capture and skips the attachment if any visible window on any display matches the ignore list, the focused window or monitor changes, or the checks fail. Older compositors without visibility information may cause extra skips. Window mode captures a composited rectangle and requires valid geometry. Because checks run outside the compositor, transient private windows between snapshots and layer-shell overlays (such as notification popups or `pinentry`) may still appear in the image.
- Region selection is explicit and bypasses the window filter. Check the selected area before sending. Use manual mode for sensitive desktops because window titles and visibility checks cannot detect every private pixel.
- Image bytes are never counted toward droppy's local context rollover limits.
- Diagnostic events (no prompts, replies, or screenshots) are written to a capped rotating log at `~/.local/state/droppy/droppy.log`.

---

## 🔒 Safe Mode & Auto-Approval

**Safe mode is enabled by default.** For AGY, droppy passes `--sandbox` in both modes (sandbox enforcement is handled by the external `agy` binary and is not verified by droppy). In Safe mode, tool calls that need approval display an **Allow / Always allow / Deny** bar above the composer; denied or superseded requests never run. One-time **Allow** and **Deny** strictly require `allow_once` / `reject_once` (never falling back to `allow_always` / `reject_always`). **Always allow** is scoped to the exact tool name and command/target/args for the current AGY session, and resets on untrusted image turns, new chats (Ctrl + N), context rollover, errors, restarts, or `./toggle --revoke-grants`.

Click the fully expanded **Safe mode** badge before the first message of a new text-only AGY chat to enable `--dangerously-skip-permissions` (**Auto-approve**). Click **Auto-approve** between turns to turn it off. Sending an image, pressing Ctrl + N, or reaching context rollover switches back to safe mode. Auto-approval allows AGY to act without asking. Use it only with trusted inputs. You can change the startup default with `auto_approve_default` in `~/.config/droppy/config.toml`.

OpenCode, Codex, and Claude streaming backends never pass auto-approve flags.

---

## 🧠 Runtime Behaviour

- **Agent definition (AGY):** droppy loads `.agents/agents/droppy-chat.md`, which defines the system prompt and tools (`read_file`, `write_file`, `edit_file`, `run_command`, `manage_task`, `search_web`).
- **Terminal requests (AGY):** droppy does not advertise unsandboxed ACP client `terminal/*` execution, and incoming `terminal/*` requests fail closed with JSON-RPC error `-32601`. Command tools run via AGY's own `run_command` inside `--sandbox` with approval prompts. Auto-approve passes `--dangerously-skip-permissions` and skips prompts.
- **Endpoints & API keys (HTTP):** Non-loopback endpoints must use `https://`; plain `http://` is permitted only for `127.0.0.1`, `localhost`, or `[::1]`. API keys are read from the OS keyring via `secret-tool` first, with optional fallback to `OPENAI_API_KEY` / `ANTHROPIC_API_KEY` only when `env_fallback = true`.
- **Session rollover:** After 32 completed turns or 96 KiB of conversation text (AGY), droppy starts a new session with short quoted excerpts of the last three user requests. Model output cannot trigger rollover through a handoff tag. Streaming CLI/HTTP history trims at 24 turns / 64 KiB.
- **Reply limits:** Responses stop at a UTF-8 boundary with a visible notice at 1 MiB. Messages exceeding the `64 KiB / 1024-line` rendered preview cap fall back to plain text (disabling Markdown formatting and **Copy** buttons). After a local stop, interrupted request or response cutoff, the next message starts a fresh session. Earlier messages may remain visible locally. Stopping the local client cannot confirm that remote work has stopped.
- **Paths & theming:** Absolute `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, and `XDG_CACHE_HOME` override the home directory defaults. droppy optionally reads `ryoku/colors.json` from the cache directory and `ryoku/shell.json` from the configuration directory. Fontconfig supplies fallback fonts when the preferred local fonts are absent. Model selection persists in `~/.local/state/droppy/model.json`.

---

## 📂 Project Structure

```
dropy/
├── .agents/
│   └── agents/
│       └── droppy-chat.md        # AGY agent definition: prompt + tool list
├── .github/
│   └── workflows/
│       └── check.yml            # CI checks for overlay and settings crates
├── settings/
│   ├── Cargo.toml               # Standalone droppy-settings crate (gpui-kit)
│   ├── Cargo.lock
│   └── src/
│       ├── main.rs              # Settings window, controls, undo/redo, actions
│       ├── appearance.rs        # Material/color/geometry controls
│       ├── diagnostics.rs       # Health checks, logs, config actions
│       ├── pages.rs             # Settings page layouts
│       ├── persistence.rs       # toml_edit atomic config.toml persistence
│       ├── preview.rs           # Live preview via droppy --settings-preview
│       ├── prompts.rs           # Quick prompt editor
│       ├── providers.rs         # Provider setup, test connection, keyring UI
│       ├── theme.rs             # Settings UI theme tokens
│       └── wallpaper.rs         # Preview wallpaper sampling
├── src/
│   ├── main.rs                  # CLI entry point & helper subcommands
│   ├── agy.rs                   # AGY process job, env allowlist, events
│   ├── agy/
│   │   └── protocol.rs          # ACP handshake, prompts, permissions, sessions
│   ├── backend/
│   │   ├── mod.rs               # Unified Session enum, StreamJob, key resolution
│   │   ├── cli.rs               # OpenCode, Codex, Claude streaming CLI backends
│   │   └── http.rs              # Ollama, OpenAI-compat, Anthropic curl SSE client
│   ├── keys.rs                  # OS keyring wrapper via libsecret secret-tool
│   ├── app.rs                   # Turn lifecycle, approvals, models, rollover
│   ├── wayland.rs               # Wayland globals, capture orchestration, loop
│   ├── wayland/
│   │   ├── dispatch.rs          # Wayland event dispatch
│   │   ├── input.rs             # Shortcuts, pointer hits, clicks
│   │   ├── runtime.rs           # Background ticks, frames, IPC handling
│   │   ├── view.rs              # Layer-shell surface, buffers, input region
│   │   └── tests.rs             # Wayland/app integration tests
│   ├── render/
│   │   ├── mod.rs               # Canvas, draw pipeline, damage tracking
│   │   ├── blocks.rs            # Transcript block layout
│   │   ├── measure.rs           # Streaming/transcript measure cache
│   │   ├── draft.rs             # Composer layout and caret
│   │   ├── transcript.rs        # Transcript painting and hit targets
│   │   ├── widgets.rs           # Header, menu, composer, approval bar
│   │   ├── shell.rs             # Overlay chrome and glass surface
│   │   └── orb.rs               # Animated busy indicator
│   ├── capture.rs               # Capture orchestration and outcomes
│   ├── capture/
│   │   ├── image.rs             # Downscale, configurable JPEG encode, thumbnail
│   │   └── privacy.rs           # Focus/window checks and ignore patterns
│   ├── ui.rs                    # UI state, bounds, hit testing, draft editing
│   ├── clipboard.rs             # Copy/paste jobs and URL opener
│   ├── config.rs                # config.toml loading and validation
│   ├── context.rs               # Conversation rollover context
│   ├── models.rs                # Model catalog and picker
│   ├── models/
│   │   └── storage.rs           # model.json persistence
│   ├── format.rs                # Markdown formatting and spans
│   ├── font.rs                  # Font loading and glyph cache
│   ├── focus.rs                 # Hyprland focus-grab protocol bindings
│   ├── ipc.rs                   # Single-instance Unix socket + lockfile
│   ├── log.rs                   # Capped rotating diagnostic log
│   ├── worker.rs                # Background worker threads
│   └── devtools.rs              # --preview, --settings-preview, and --bench
├── Cargo.toml                   # Overlay dependencies and release profile
├── Cargo.lock
└── README.md
```

---

## 🧪 Build & Verification

```bash
# Overlay (root crate)
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
XDG_STATE_HOME=/dev/null cargo test --release --locked
cargo build --release
./toggle --preview "$(mktemp -d)"
./toggle --bench

# Settings GUI (settings/ crate)
cargo fmt --manifest-path settings/Cargo.toml --check
cargo clippy --manifest-path settings/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path settings/Cargo.toml --locked
cargo build --release --manifest-path settings/Cargo.toml
```

*(Append `--offline` only if your Cargo registry is already cached locally.)*

The renderer uses Rust, Wayland layer shell, Hyprland focus-grab, `zwlr_screencopy_manager_v1`, `tiny-skia`, cached glyph alpha masks, Inter + JetBrains Mono (font files resolved at startup, glyphs rasterized on demand), and `libxkbcommon`. Code blocks render in monospace with a clickable **Copy** button; `http(s)://` links open via `xdg-open` for supported Markdown links and preview their destination in the header on hover. Only HTTP and HTTPS destinations can launch an opener. Other URLs may remain visible as text.

---

## 📄 License

This repository does not currently include a license file.

---

<div align="center">

**Built by [Kritesh Goud](https://github.com/10KRITESH)**

</div>
