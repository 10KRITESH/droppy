# Security Policy

## Threat Model

Droppy is designed for a **single-user Linux Wayland desktop**. It defends against:

1. **Prompt injection** from untrusted screen pixels, window titles, web results, clipboard contents, or file contents.
2. **Buggy or adversarial AI backends / ACP peers / remote HTTP APIs.**
3. **Accidental user misclicks or misconfiguration.**
4. **Ambient environment and local-file leaks.**

## Provider & Permission Boundaries

- **AGY (ACP stdio):** Rejects `terminal/*` requests (`-32601`). `Always allow` grants are scoped strictly to exact trimmed tool name + canonical input/args, capped at 256 entries / 16 KiB, revocable via `--revoke-grants`, and always send `allow_once` on the wire. Ordinary AGY chats default to interactive approval with no OS sandbox requested. Approved commands may run with the user's privileges. Set `sandbox_default = true` to request isolation for new chats. Auto-approval always requires isolation. Screenshot submission upgrades an unsandboxed session before sending the image. Isolation cannot be turned off during an active conversation or while a screenshot is attached. Invalid configuration forces sandboxing and disables automatic approval. Droppy verifies `--sandbox` appears in `agy acp --help` before launching sandboxed sessions (runtime enforcement inside the external binary remains external).
- **Pi (RPC JSONL):** Runs isolated with `--no-extensions`, `--no-skills`, `--no-context-files`, and `current_dir("/")` without host tools or auto-approve flags.
- **OpenCode / Codex / Claude (streaming CLI):** Never receive auto-approve/yolo flags. Prompts are passed via stdin where supported. `env_fallback` defaults to `false`.
- **Ollama / OpenAI-compatible / Anthropic (HTTP SSE via `curl`):** Invokes `curl -q -g -K -` (disabling `~/.curlrc` and URL globbing), enforces `--noproxy "*"` on loopback `http://` and `https://`, restricts remote endpoints to HTTPS, uses a per-request random status marker, and redacts echoed API keys **before** truncating JSON, stderr, and SSE error messages.
- **Secrets:** `config.toml` stores only OS keyring entry names (`deny_unknown_fields`). Raw API keys are stored via `secret-tool`, read via bounded `Zeroizing` buffers, and never written to disk or argv.
- **Subprocesses & Files:** Helpers (`agy`, `curl`, `clipboard`, `notify-send`, `slurp`, `grim`, `hyprctl`) receive filtered environments. IPC sockets live under a verified `0o700` `$XDG_RUNTIME_DIR` with `0o600` mode and `flock`. Config/log/model reads check owner-private non-group/world-writable parent directories (`0o700`/`0o755` accepted) and enforce `O_NOFOLLOW | O_NONBLOCK`; saves use atomic `0o600` temp files with `fsync` and `config.toml.bak` backup.

## Reporting a Vulnerability

Please do **not** open a public issue containing credentials, private logs, or exploit payloads.

1. Use **GitHub Private Vulnerability Reporting** on the repository (`Security` → `Report a vulnerability`), if enabled.
2. Include the Droppy version, compositor/distro, affected provider/backend, minimal reproduction steps, and redacted diagnostic output (never include API keys or unredacted screenshots).
