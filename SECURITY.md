# Security Policy

## Threat Model

Droppy is designed for a **single-user Linux Wayland desktop**. It defends against:

1. **Prompt injection** from untrusted screen pixels, window titles, web results, clipboard contents, or file contents.
2. **Buggy or adversarial AI backends / ACP peers / remote HTTP APIs.**
3. **Accidental user misclicks or misconfiguration.**
4. **Ambient environment and local-file leaks.**

## Provider & Permission Boundaries

- **AGY (ACP stdio):** Rejects `terminal/*` requests (`-32601`). `Always allow` grants are scoped strictly to exact trimmed tool name + canonical input/args, capped at 256 entries / 16 KiB, revocable via `--revoke-grants`, and always send `allow_once` on the wire. Ordinary AGY chats default to interactive approval with no OS sandbox requested. Approved commands may run with the user's privileges. Set `sandbox_default = true` to request isolation for new chats. Auto-approval always requires isolation. Screenshot submission upgrades an unsandboxed session before sending the image. Isolation cannot be turned off during an active conversation or while a screenshot is attached. Invalid configuration forces sandboxing and disables automatic approval. Droppy verifies `--sandbox` appears in `agy acp --help` before launching sandboxed sessions (runtime enforcement inside the external binary remains external).
- **Pi (RPC JSONL):** Starts at / with tool, extension, skill, context file and MCP discovery disabled. A selected folder, desktop access or web access enables only Droppy’s embedded extension using `--no-builtin-tools` and an explicit extension path. Pi itself and its installation must be trusted. The extension asks for confirmation on every action. There are no remembered grants. Denial, cancellation or timeout prevents an outstanding action from receiving approval. Revoking a project or edit access cancels an active turn. The overlay and Settings use a shared capability list. Chat choices reset on a new chat. Every Pi confirmation must match the active tool list. Web tools operate outside the offline shell and enforce public URL checks. Each project tool runs inside Bubblewrap with a cleared environment, separate namespaces, private temporary storage, read-only /usr and the selected project. Only the fixed create and edit programs get writable project access when enabled. Review all arguments and use a project without secrets. Tools can return project contents to the configured provider. Approved edits are real changes and cancellation does not roll them back.
- **Pi desktop access** starts disabled. The Rust allowlist controls registration and confirmation. Each request needs a single approval. A denial blocks subsequent calls until the next turn. When enabled, Pi receives the Wayland display, Hyprland instance and session bus address so approved host helpers can connect. Pi and its installation remain trusted. Host tools use fixed programs and arguments. The local text viewer gets bounded text from a sandboxed reader. Launch targets are fixed desktop IDs. Clipboard text and interactively selected screen regions go to the chosen model after approval. Region sharing skips protected-window checks. Cancel selection with Esc or use manual attachments for review before sending.
- **Pi web access** sends approved search queries to Bing, DuckDuckGo and Wikipedia. The cache holds at most 12 search results in process memory. Reviewed page batches fetch up to three URLs concurrently. Each connection validates public addresses at socket lookup and checks redirect targets. Never approve private URLs or signed links containing credentials. PDF processing runs offline in Bubblewrap without a project mount.
- **OpenCode / Codex / Claude (streaming CLI):** Never receive auto-approve/yolo flags. Prompts are passed via stdin where supported. `env_fallback` defaults to `false`.
- **Ollama / OpenAI-compatible / Anthropic (HTTP SSE via `curl`):** Invokes `curl -q -g -K -` (disabling `~/.curlrc` and URL globbing), enforces `--noproxy "*"` on loopback `http://` and `https://`, restricts remote endpoints to HTTPS, uses a per-request random status marker, and redacts echoed API keys **before** truncating JSON, stderr, and SSE error messages.
- **Secrets:** `config.toml` stores only OS keyring entry names (`deny_unknown_fields`). Raw API keys are stored via `secret-tool`, read via bounded `Zeroizing` buffers, and never written to disk or argv.
- **Subprocesses & Files:** Helpers (`agy`, `curl`, `clipboard`, `notify-send`, `slurp`, `grim`, `hyprctl`) receive filtered environments. IPC sockets live under a verified `0o700` `$XDG_RUNTIME_DIR` with `0o600` mode and `flock`. Config/log/model reads check owner-private non-group/world-writable parent directories (`0o700`/`0o755` accepted) and enforce `O_NOFOLLOW | O_NONBLOCK`; saves use atomic `0o600` temp files with `fsync` and `config.toml.bak` backup.

## Reporting a Vulnerability

Please do **not** open a public issue containing credentials, private logs, or exploit payloads.

1. Use **GitHub Private Vulnerability Reporting** on the repository (`Security` → `Report a vulnerability`), if enabled.
2. Include the Droppy version, compositor/distro, affected provider/backend, minimal reproduction steps, and redacted diagnostic output (never include API keys or unredacted screenshots).
