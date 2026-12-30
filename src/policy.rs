//! Central security policy for all AI backends (`AGY`, `Pi`, `CLI`, `HTTP`).
//!
//! Unifies four enforcement concerns in one place:
//! - **Permissions:** approval eligibility and sandbox invariants.
//! - **Isolation:** backend environment allowlist, CLI isolation flags, and loopback proxy bypass.
//! - **Privacy:** redact-before-truncate secret scrubbing and image capability checks.
//! - **Validation:** re-exports shared config/text rules from `crate::config`.

use crate::config::ProviderKind;
use std::process::Command;

pub(crate) use crate::config::{has_bidi_control, is_loopback_endpoint};

/// Maximum characters emitted in sanitized backend error messages.
pub(crate) const MAX_ERROR_CHARS: usize = 240;

// --- Permissions ---

/// Only backends with an interactive approval bridge may enable auto-approval.
#[allow(dead_code)]
pub(crate) fn allows_auto_approve(kind: ProviderKind) -> bool {
    kind.supports_approvals()
}

/// Enforce `auto_approve => sandbox` for approval-capable backends, and always
/// require sandbox/isolation on every other backend.
pub(crate) fn requires_sandbox(kind: ProviderKind, sandbox: bool, auto_approve: bool) -> bool {
    if kind.supports_approvals() {
        sandbox || auto_approve
    } else {
        true
    }
}

// --- Isolation ---

/// Authoritative isolation / non-auto-approve flags for CLI backends.
pub(crate) fn cli_isolation_args(kind: ProviderKind) -> &'static [&'static str] {
    match kind {
        ProviderKind::Pi => &[
            "--mode",
            "rpc",
            "--no-session",
            "--no-tools",
            "--no-extensions",
            "--no-mcp",
            "--no-skills",
            "--no-prompt-templates",
            "--no-themes",
            "--no-context-files",
            "--no-approve",
        ],
        ProviderKind::Codex => &["--ephemeral", "--sandbox", "read-only"],
        ProviderKind::Agy
        | ProviderKind::OpenCode
        | ProviderKind::Claude
        | ProviderKind::Ollama
        | ProviderKind::OpenAiCompat
        | ProviderKind::Anthropic => &[],
    }
}

/// Apply the strict backend environment allowlist (`AGY`, `Pi`, `CLI`, `HTTP`).
pub(crate) fn filter_backend_env(cmd: &mut Command) {
    crate::agy::filter_env(cmd);
}

/// Bypass ambient HTTP(S) proxies for all loopback endpoints (`http://` and `https://`).
pub(crate) fn should_bypass_proxy(endpoint: &str) -> bool {
    is_loopback_endpoint(endpoint)
}

/// Base `curl` hardening arguments. `-q` MUST remain first to disable `~/.curlrc`.
pub(crate) fn curl_hardening_args(endpoint: &str) -> Vec<&'static str> {
    let mut args = vec!["-q", "-g", "-K", "-", "-sS"];
    if should_bypass_proxy(endpoint) {
        args.extend(["--noproxy", "*"]);
    }
    args
}

// --- Privacy ---

/// Replace exact occurrences of `secret` with `[redacted]`.
pub(crate) fn redact_secret(text: &str, secret: Option<&str>) -> String {
    match secret.filter(|s| !s.is_empty()) {
        Some(key) if text.contains(key) => text.replace(key, "[redacted]"),
        _ => text.to_owned(),
    }
}

/// Redact `secret` **before** stripping bidi/control characters and truncating so a
/// secret straddling `max_chars` cannot leak its prefix.
pub(crate) fn redact_and_sanitize_error(
    text: &str,
    secret: Option<&str>,
    max_chars: usize,
) -> String {
    let redacted = redact_secret(text, secret);
    redacted
        .chars()
        .filter(|c| !has_bidi_control(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Whether `kind` accepts in-memory image attachments.
#[allow(dead_code)]
pub(crate) fn supports_image_input(kind: ProviderKind) -> bool {
    kind.supports_images()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_invariant_holds_across_all_providers() {
        assert!(requires_sandbox(ProviderKind::Agy, true, false));
        assert!(requires_sandbox(ProviderKind::Agy, false, true));
        assert!(!requires_sandbox(ProviderKind::Agy, false, false));
        for kind in [
            ProviderKind::Pi,
            ProviderKind::OpenCode,
            ProviderKind::Codex,
            ProviderKind::Claude,
            ProviderKind::Ollama,
            ProviderKind::OpenAiCompat,
            ProviderKind::Anthropic,
        ] {
            assert!(!allows_auto_approve(kind));
            assert!(requires_sandbox(kind, false, false));
            assert!(requires_sandbox(kind, false, true));
        }
    }

    #[test]
    fn loopback_https_and_http_bypass_proxy() {
        for url in [
            "http://127.0.0.1:11434",
            "https://127.0.0.1:8443/v1",
            "https://localhost:8443/v1",
            "https://[::1]:8443/v1",
        ] {
            assert!(should_bypass_proxy(url), "expected bypass for {url}");
            let args = curl_hardening_args(url);
            assert_eq!(args[0], "-q");
            assert!(args.windows(2).any(|w| w == ["--noproxy", "*"]));
        }
        let remote = "https://api.openai.com/v1";
        assert!(!should_bypass_proxy(remote));
        let args = curl_hardening_args(remote);
        assert_eq!(args[0], "-q");
        assert!(!args.contains(&"--noproxy"));
    }

    #[test]
    fn redact_runs_before_truncation_and_strips_bidi() {
        let key = "sk-secret-token-1234567890-abcdef";
        let prefix = "x".repeat(MAX_ERROR_CHARS - 10);
        let raw = format!("{prefix}\u{202E}{key} trailing");
        let out = redact_and_sanitize_error(&raw, Some(key), MAX_ERROR_CHARS);
        assert!(!out.contains("sk-secret"));
        assert!(!out.contains('\u{202E}'));
        assert!(out.contains("[redacted]") || out.contains("[redac"));
    }

    #[test]
    fn cli_isolation_args_never_include_auto_approve() {
        for kind in [
            ProviderKind::Pi,
            ProviderKind::Codex,
            ProviderKind::OpenCode,
            ProviderKind::Claude,
        ] {
            for flag in cli_isolation_args(kind) {
                assert!(!flag.contains("dangerously"), "{kind:?}: {flag}");
                assert!(!flag.contains("yolo"), "{kind:?}: {flag}");
                assert!(*flag != "--auto-approve", "{kind:?}: {flag}");
            }
        }
        assert!(cli_isolation_args(ProviderKind::Pi).contains(&"--no-tools"));
        assert!(cli_isolation_args(ProviderKind::Pi).contains(&"--no-approve"));
        assert!(cli_isolation_args(ProviderKind::Codex).contains(&"--sandbox"));
    }
}
