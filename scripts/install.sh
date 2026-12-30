#!/usr/bin/env bash
set -euo pipefail

PREFIX="${PREFIX:-$HOME/.local}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [[ -f "$ROOT/target/release/droppy" ]]; then
  OVERLAY_BIN="$ROOT/target/release/droppy"
elif [[ -f "$ROOT/droppy" ]]; then
  OVERLAY_BIN="$ROOT/droppy"
else
  echo "Error: droppy binary not found. Run 'cargo build --release --locked' first." >&2
  exit 1
fi

if [[ -f "$ROOT/settings/target/release/droppy-settings" ]]; then
  SETTINGS_BIN="$ROOT/settings/target/release/droppy-settings"
elif [[ -f "$ROOT/droppy-settings" ]]; then
  SETTINGS_BIN="$ROOT/droppy-settings"
else
  echo "Error: droppy-settings binary not found. Run 'cargo build --release --locked --manifest-path settings/Cargo.toml' first." >&2
  exit 1
fi

if [[ -f "$ROOT/.agents/agents/droppy-chat.md" ]]; then
  AGENT_FILE="$ROOT/.agents/agents/droppy-chat.md"
else
  echo "Error: .agents/agents/droppy-chat.md not found." >&2
  exit 1
fi

install -Dm755 "$OVERLAY_BIN" "$PREFIX/bin/droppy"
install -Dm755 "$SETTINGS_BIN" "$PREFIX/bin/droppy-settings"
if command -v strip >/dev/null 2>&1 && command -v file >/dev/null 2>&1 && file "$PREFIX/bin/droppy-settings" | grep -q 'not stripped'; then
  strip --strip-all "$PREFIX/bin/droppy-settings"
fi
ln -sfn droppy "$PREFIX/bin/toggle"
install -Dm644 "$AGENT_FILE" "$PREFIX/share/droppy/.agents/agents/droppy-chat.md"
install -Dm644 "$ROOT/packaging/droppy.desktop" "$PREFIX/share/applications/droppy.desktop"
install -Dm644 "$ROOT/packaging/droppy-settings.desktop" "$PREFIX/share/applications/droppy-settings.desktop"
install -Dm644 "$ROOT/assets/droppy.svg" "$PREFIX/share/icons/hicolor/scalable/apps/droppy.svg"

echo "Installed Droppy into $PREFIX"
echo "  Overlay:   $PREFIX/bin/droppy (symlink: $PREFIX/bin/toggle)"
echo "  Settings:  $PREFIX/bin/droppy-settings"
echo "  Agent:     $PREFIX/share/droppy/.agents/agents/droppy-chat.md"
echo "  Desktop:   $PREFIX/share/applications/droppy{,-settings}.desktop"
echo "  Icon:      $PREFIX/share/icons/hicolor/scalable/apps/droppy.svg"
