# Contributing to Droppy

Droppy is split into two deliberately isolated Rust crates:

- **Root crate (`droppy`)** — lightweight Wayland layer-shell overlay (~3.5 MiB stripped release binary, 66 normal crates, MSRV `1.91`).
- **Settings crate (`droppy-settings`)** — companion GPUI settings GUI (~31.4 MiB stripped release binary, 504 normal crates, MSRV `1.95`).

## Development Prerequisites

- Rust stable (`rust-toolchain.toml` tracks floating `channel = "stable"` with `rustfmt` and `clippy`; MSRVs are declared in each `Cargo.toml`).
- System libraries: `libxkbcommon`, `wayland`, `xkb-data`, `fontconfig` (plus `libxcb`, `libvulkan`, `libfreetype`, `libssl`, `pkg-config` for `droppy-settings`).
- Runtime helpers for manual testing: `wl-clipboard`, `curl`, `grim`, `slurp`, `secret-tool` (`libsecret`), `notify-send` (`libnotify`), `xdg-utils`.

## Verification Commands

Run these before opening a pull request:

```bash
# Root overlay crate
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
XDG_CONFIG_HOME=/tmp/droppy-cfg XDG_CACHE_HOME=/tmp/droppy-cache XDG_STATE_HOME=/dev/null DROPPY_DIR="$PWD" cargo test --locked

# Settings crate (includes GPUI driver integration tests)
cargo fmt --manifest-path settings/Cargo.toml --check
cargo clippy --manifest-path settings/Cargo.toml --locked --all-targets --features driver -- -D warnings
cargo test --manifest-path settings/Cargo.toml --locked --features driver

# Release builds
cargo build --release --locked
cargo build --release --locked --manifest-path settings/Cargo.toml
```

Do **not** run ignored live tests (such as `agy::tests::live_image_and_resume`) in automated pipelines — they consume live model quota.

## Security & Architecture Expectations

- Keep `droppy` dependency-light; do **not** pull GPUI or async HTTP runtimes into the root crate.
- Never pass auto-approve or sandbox-bypass flags to CLI/Pi backends.
- Preserve strict `0o600`/`0o700` file permissions, `O_NOFOLLOW | O_NONBLOCK`, environment filtering (`filter_env` / `desktop_filter_env`), and `zeroize` handling for secrets.
- Add targeted regression or `proptest` coverage for bug fixes and parser/policy invariants.
