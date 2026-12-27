<div align="center">

# 💬 Dropy

**A Small Rust Wayland Chat Overlay for Antigravity CLI (AGY ACP)**

Press **Super + I** to open a compact desktop chat. Ask questions, attach a screenshot, or ask the agent to run commands and inspect the system — all from a lightweight layer-shell overlay backed by a sandboxed AGY session.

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
  │              Dropy — Wayland layer-shell                │
  │                                                         │
  │  1. Single-instance IPC via $XDG_RUNTIME_DIR/dropy.sock │
  │  2. Optional screen capture (wlr-screencopy / grim)     │
  │     with privacy checks and a removable thumbnail chip  │
  │  3. Composer: text draft + screenshot + model picker    │
  │  4. tiny-skia renderer → SHM buffers → damage + frames  │
  └───────────────────────────┬─────────────────────────────┘
                              │
                              │  ACP over stdio (JSON-RPC 2.0)
                              ▼
  ┌─────────────────────────────────────────────────────────┐
  │         AGY CLI: agy acp --agent dropy-chat --sandbox   │
  │                                                         │
  │  • initialize → session/new or session/resume           │
  │  • session/set_model → session/prompt                   │
  │  • streams agent_message_chunk + tool_call updates      │
  │  • run_command / file / web tools from dropy-chat       │
  │  • session/request_permission → Allow / Deny bar        │
  │  • terminal/* requests handled by Dropy's process mgr   │
  └───────────────────────────┬─────────────────────────────┘
                              │
                              ▼
  ┌─────────────────────────────────────────────────────────┐
  │                     Transcript UI                       │
  │                                                         │
  │  • Markdown, inline code, fenced code blocks with Copy  │
  │  • Clickable HTTPS links, Details view for errors       │
  │  • Model + reasoning picker, session resume/rollover    │
  │  • Safe mode (default) or Auto-approve                  │
  └─────────────────────────────────────────────────────────┘
```

---

## ✨ Features

| Feature | Description |
|---------|-------------|
| **Wayland Overlay** | Layer-shell panel with Hyprland focus-grab, pointer/keyboard input, and `Super + I` toggle |
| **AGY ACP Client** | Streams replies over ACP stdio with session resume, model selection, and image input |
| **Screenshot Button** | Always-visible camera button in the composer captures a full-screen screenshot; click again to recapture |
| **Screen Awareness** | Manual capture by default, with optional auto or focused-window capture and a removable thumbnail chip |
| **Privacy Checks** | Skips capture when visible windows match the ignore list, focus changes mid-capture, or checks fail |
| **Rich Transcript** | Markdown rendering, fenced code blocks with **Copy**, clickable HTTPS links, error Details, and scrolling |
| **Command Tools** | Agent definition exposes `run_command`, file, task, and web tools; commands run inside AGY's `--sandbox` |
| **Tool Approvals** | Safe mode shows an **Allow / Deny** bar for AGY permission requests; Auto-approve skips prompts |
| **ACP Terminals** | Advertises ACP terminal support with process groups, environment allowlist, bounded output, and kill/release cleanup |
| **Session Handling** | Local context rollover, 1 MiB reply cap, cancellation, and fresh sessions after errors or interruption |
| **Model Picker** | Lists live models from `agy models` on demand and persists the selected variant and reasoning level |
| **Privacy Hardening** | Private runtime socket/lockfile, capped logs and buffers, zeroized transient buffers, fail-closed config |

---

## 🛠️ Tech Stack

| Layer | Technology | Purpose |
|-------|-----------|---------|
| **Language** | Rust 2024 | Native binary, no web runtime |
| **Wayland** | `wayland-client` + layer shell | Overlay surface, input regions, focus grab |
| **Compositor** | Hyprland | Focus detection, screen capture privacy checks |
| **Rendering** | `tiny-skia` + SHM buffers | Cached vector UI, text, markdown, damage tracking |
| **Text** | `xkbcommon`, `ttf-parser`, fontconfig fallback | Keyboard handling and glyph raster cache |
| **AI Backend** | AGY CLI (`agy acp`) | Streaming chat, tools, sandboxed command execution |
| **Protocol** | ACP JSON-RPC 2.0 over stdio | Sessions, prompts, images, permissions, terminals |
| **Capture** | `zwlr_screencopy_manager_v1`, `grim`, `slurp` | Full-screen, window, and region screenshots |
| **Imaging** | `jpeg-encoder`, `png` | Downscaled JPEG q80 attachments and thumbnails |
| **Config / State** | `serde`, `toml`, JSON | `config.toml` and `model.json` persistence |
| **IPC** | Unix domain socket + lockfile | Single-instance toggle, status, quit commands |

---

## 🚀 Getting Started

### Prerequisites

- Linux with **Wayland** (Hyprland recommended; needed for focus detection and privacy checks)
- **Rust** toolchain (edition 2024)
- **AGY CLI** installed at `~/.local/bin/agy` or on `PATH`, signed in, with ACP image input, resume, model selection, and terminal support
- Optional tools: `wl-copy` / `wl-paste` (clipboard), `xdg-open` (links), `grim` / `slurp` (capture fallbacks)

### 1. Clone & Build

```bash
git clone https://github.com/10KRITESH/dropy.git
cd dropy

cargo build --release --offline
install -m755 target/release/dropy .toggle-new
mv -f .toggle-new toggle
```

> **Note:** Dropy expects the installation root to be an absolute path containing `.agents/agents/dropy-chat.md`. By default it looks next to the executable; set `DROPY_DIR` to override. AGY is resolved from `~/.local/bin/agy` first, then `PATH`.

### 2. Configure (Optional)

Create `~/.config/dropy/config.toml`:

```toml
auto_approve_default = false
screen_capture = "manual" # "auto" | "window" | "manual"
max_image_width = 1280
ignore_windows = [
  "keepassxc",
  "1password",
  "bitwarden",
  "seahorse",
  "private browsing",
  "incognito",
]
```

Missing settings use the defaults above. `ignore_windows` patterns extend the built-in list. Invalid or unreadable configuration, including unknown keys, disables automatic capture and auto-approval. `ignore_windows` accepts at most 64 nonblank entries of up to 128 UTF-8 bytes each. An invalid reload also stops an elevated AGY client.

### 3. Run

```bash
./toggle
```

Bind `Super + I` in Hyprland (adjust the path to where you installed Dropy):

```ini
bind = SUPER, I, exec, ~/personal_apps/dropy/toggle
```

- **Overlay:** press `Super + I` to open or hide it
- **Screenshots:** use the camera button, `Ctrl + Shift + S`, or `Ctrl + Shift + R`
- **Quit:** `Ctrl + Q` or `./toggle --quit`

---

## 📡 CLI & IPC Reference

Toggle commands forward to the running instance over a private `0o600` Unix socket (`$XDG_RUNTIME_DIR/dropy.sock`), guarded by `$XDG_RUNTIME_DIR/dropy.lock`. `--preview` and `--bench` run locally.

### `./toggle` / `./toggle --toggle`

Toggle the overlay open or hidden. Submitted work keeps running while hidden.

### `./toggle --with-screen`

Open or recapture with a full-screen capture. Returns `{"status":"busy"}` if a capture is already active. Disabled when configuration is invalid.

### `./toggle --region`

Open or recapture with interactive `slurp` region selection. Returns `{"status":"busy"}` if a capture is already active.

### `./toggle --status`

Print live JSON status from the running instance:

```json
{
  "status": "running",
  "visible": true,
  "waiting": false,
  "model": "gemini-helium-high",
  "auto_approve": false
}
```

Prints `{"status":"not_running"}` when no instance is active.

### `./toggle --quit`

Stop the running overlay and its local AGY child process, even when hidden.

### `./toggle --preview <directory>`

Render sample UI frames (`compact.png`, `models.png`, `composer.png`, `expanded.png`, `retry.png`, `rich.png`, `approval.png`) into the given directory.

### `./toggle --bench`

Run renderer and layout micro-benchmarks.

---

## ⌨️ Controls & Shortcuts

| Input | Effect |
| --- | --- |
| Super + I or outside click | Toggle or hide the UI. Submitted work keeps running. |
| Enter / Shift + Enter | Send / insert a line break. After an error, Enter on an empty draft restores the question for review and discards any attachment. Press Enter again to send. |
| Ctrl + C / Ctrl + Shift + C | Copy selection (or latest non-error answer) / copy latest non-error answer. Editing and copy shortcuts are disabled while the model picker is open. |
| Ctrl + X / Ctrl + V | Cut / paste via `wl-copy` and `wl-paste`. |
| Ctrl + Z / Ctrl + Shift + Z | Undo / redo in the draft input. |
| Ctrl + Left/Right, Ctrl + Backspace/W/Delete | Word navigation and word deletion. |
| Camera button / Ctrl + Shift + S / Ctrl + Shift + R / Ctrl + Shift + X | Recapture screen / region capture / dismiss attached screenshot. |
| Ctrl + M or click model orb/name | Open the model picker between turns. |
| Page Up / Page Down / wheel | Scroll the transcript. |
| Esc | Close the model menu, otherwise stop the current local request and hide. |
| Ctrl + N | Stop the local request and start a clean conversation. |
| Ctrl + Q or × | Quit both Dropy and the local AGY client. |

**Allow / Deny bar:** when AGY requests permission for a tool, click **Allow** or **Deny** above the composer. Denied or superseded requests are rejected without running the tool.

---

## 🖼️ Screen Awareness & Privacy

Capture is manual by default. With automatic capture enabled, Dropy captures the screen **before** showing its overlay (using native `zwlr_screencopy_manager_v1`, with automatic `grim` fallback) and keeps the downscaled JPEG q80 image in memory until submission or dismissal. Submitted images go to AGY, whose own retention settings apply.

- Screenshots are **one-shot** per open and clear automatically after your first submitted message.
- Click the chip (or press **Ctrl + Shift + X**, or **Backspace** on an empty draft) to drop it before sending.
- Press **Ctrl + Shift + S** (or click the camera button) to recapture the screen or **Ctrl + Shift + R** for interactive region capture (`slurp`).
- Full-screen and window capture require Hyprland window information. Dropy checks before and after capture and skips the attachment if any visible window on any display matches the ignore list, the focused window or monitor changes, or the checks fail. Older compositors without visibility information may cause extra skips. Window mode captures a composited rectangle and requires valid geometry. Because checks run outside the compositor, transient private windows between snapshots and layer-shell overlays (such as notification popups or `pinentry`) may still appear in the image.
- Region selection is explicit and bypasses the window filter. Check the selected area before sending. Use manual mode for sensitive desktops because window titles and visibility checks cannot detect every private pixel.
- Image bytes are never counted toward Dropy's local context rollover limits.
- Diagnostic events (no prompts, replies, or screenshots) are written to a capped rotating log at `~/.local/state/dropy/dropy.log`.

---

## 🔒 Safe Mode & Auto-Approval

**Safe mode is enabled by default.** AGY runs with `--sandbox` in both modes. In Safe mode, tool calls that need approval display an **Allow / Deny** bar above the composer; denied or superseded requests never run.

Click the fully expanded **Safe mode** badge before the first message of a new text-only chat to enable `--dangerously-skip-permissions` (**Auto-approve**). Click **Auto-approve** between turns to turn it off. Sending an image, pressing Ctrl + N, or reaching context rollover switches back to safe mode. Auto-approval allows AGY to act without asking. Use it only with trusted inputs. You can change the startup default with `auto_approve_default` in `~/.config/dropy/config.toml`.

---

## 🧠 Runtime Behaviour

- **Agent definition:** Dropy loads `.agents/agents/dropy-chat.md`, which defines the system prompt and tools (`read_file`, `write_file`, `edit_file`, `run_command`, `manage_task`, `search_web`).
- **Terminal requests:** Dropy advertises ACP terminal capability and runs agent-requested commands in non-interactive process groups with the same environment allowlist as AGY, bounded output (default 1 MiB, truncated from the start on UTF-8 boundaries), and kill/release cleanup. In Safe mode, approving a command runs it under AGY's sandbox. Auto-approve passes `--dangerously-skip-permissions` and skips prompts.
- **Session rollover:** After 32 completed turns or 96 KiB of conversation text, Dropy starts a new session with short quoted excerpts of the last three user requests. Model output cannot trigger rollover through a handoff tag.
- **Reply limits:** Responses stop at a UTF-8 boundary with a visible notice at 1 MiB. After a local stop, interrupted request or response cutoff, the next message starts a fresh AGY session. Earlier messages may remain visible locally. Stopping the local client cannot confirm that remote work has stopped.
- **Paths & theming:** Absolute `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, and `XDG_CACHE_HOME` override the home directory defaults. Dropy optionally reads `ryoku/colors.json` from the cache directory and `ryoku/shell.json` from the configuration directory. Fontconfig supplies fallback fonts when the preferred local fonts are absent. Model selection persists in `~/.local/state/dropy/model.json`.

---

## 📂 Project Structure

```
dropy/
├── .agents/
│   └── agents/
│       └── dropy-chat.md      # AGY agent definition: prompt + tool list
├── src/
│   ├── main.rs                # CLI entry point
│   ├── agy.rs                 # AGY process job, env allowlist, events
│   ├── agy/
│   │   ├── protocol.rs        # ACP handshake, prompts, permissions, sessions
│   │   └── terminal.rs        # ACP terminal process manager
│   ├── app.rs                 # Turn lifecycle, approvals, models, rollover
│   ├── wayland.rs             # Wayland globals, capture orchestration, loop
│   ├── wayland/
│   │   ├── dispatch.rs        # Wayland event dispatch
│   │   ├── input.rs           # Shortcuts, pointer hits, clicks
│   │   ├── runtime.rs         # Background ticks, frames, IPC handling
│   │   ├── view.rs            # Layer-shell surface, buffers, input region
│   │   └── tests.rs           # Wayland/app integration tests
│   ├── render/
│   │   ├── mod.rs             # Canvas, draw pipeline, damage tracking
│   │   ├── blocks.rs          # Transcript block layout
│   │   ├── measure.rs         # Streaming/transcript measure cache
│   │   ├── draft.rs           # Composer layout and caret
│   │   ├── transcript.rs      # Transcript painting and hit targets
│   │   ├── widgets.rs         # Header, menu, composer, approval bar
│   │   ├── shell.rs           # Overlay chrome and glass surface
│   │   └── orb.rs             # Animated header orb
│   ├── capture.rs             # Capture orchestration and outcomes
│   ├── capture/
│   │   ├── image.rs           # Downscale, JPEG encode, thumbnail
│   │   └── privacy.rs         # Focus/window checks and ignore patterns
│   ├── ui.rs                  # UI state, bounds, hit testing, draft editing
│   ├── clipboard.rs           # Copy/paste jobs and URL opener
│   ├── config.rs              # config.toml loading and validation
│   ├── context.rs             # Conversation rollover context
│   ├── models.rs              # Model catalog and picker
│   ├── models/
│   │   └── storage.rs         # model.json persistence
│   ├── format.rs              # Markdown formatting and spans
│   ├── font.rs                # Font loading and glyph cache
│   ├── focus.rs               # Hyprland focus-grab protocol bindings
│   ├── ipc.rs                 # Single-instance Unix socket + lockfile
│   ├── log.rs                 # Capped rotating diagnostic log
│   ├── worker.rs              # Background worker threads
│   └── devtools.rs            # --preview and --bench
├── Cargo.toml                 # Rust dependencies and release profile
├── Cargo.lock
└── README.md
```

---

## 🧪 Build & Verification

```bash
cargo fmt --check
cargo clippy --offline --all-targets -- -D warnings
XDG_STATE_HOME=/dev/null cargo test --release --offline
cargo build --release --offline
./toggle --preview "$(mktemp -d)"
./toggle --bench
```

The renderer uses Rust, Wayland layer shell, Hyprland focus-grab, `zwlr_screencopy_manager_v1`, `tiny-skia`, cached glyph alpha masks, Inter + JetBrains Mono (font files resolved at startup, glyphs rasterized on demand), and `libxkbcommon`. Code blocks render in monospace with a clickable **Copy** button; `http(s)://` links open via `xdg-open` for supported Markdown links and preview their destination in the header on hover. Only HTTP and HTTPS destinations can launch an opener. Other URLs may remain visible as text.

---

## 📄 License

This repository does not currently include a license file.

---

<div align="center">

**Built by [Kritesh Goud](https://github.com/10KRITESH)**

</div>
