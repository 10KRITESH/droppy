#!/usr/bin/env bash
set -euo pipefail

PREFIX="${PREFIX:-$HOME/.local}"

rm -f \
  "$PREFIX/bin/droppy" \
  "$PREFIX/bin/droppy-settings" \
  "$PREFIX/bin/toggle" \
  "$PREFIX/share/droppy/.agents/agents/droppy-chat.md" \
  "$PREFIX/share/applications/droppy.desktop" \
  "$PREFIX/share/applications/droppy-settings.desktop" \
  "$PREFIX/share/icons/hicolor/scalable/apps/droppy.svg"
rmdir --ignore-fail-on-non-empty \
  "$PREFIX/share/droppy/.agents/agents" \
  "$PREFIX/share/droppy/.agents" \
  "$PREFIX/share/droppy" 2>/dev/null || true

echo "Uninstalled Droppy binaries and desktop entries from $PREFIX."
echo "User configuration (~/.config/droppy) and state (~/.local/state/droppy) were preserved."
