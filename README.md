# Island

Press **Super + I** for the Rust chat overlay. Press **Enter** to send and **Shift + Enter** for a line break. Click the arrow to send or the square to stop. Scroll through replies with the wheel or Page Up and Page Down. Details shows the full error when a turn fails.

**Click the model name or the orb, or press Ctrl + M**, to open the model picker between turns. Select a model, then a reasoning level. The picker runs `agy models` on demand. It uses the exact variant IDs AGY lists, so a fixed model has just one choice. Use Refresh after an account or model change. You can also navigate with the arrow keys, press Enter to apply or Escape to return. The choice is saved separately in `~/.local/state/island/model.json`.

## Session controls

| Input | Effect |
| --- | --- |
| Super + I or outside click | Toggle or hide the UI. A submitted request keeps running, including auto-approved tools. |
| Esc | Close the model menu, otherwise stop the current local request and hide the UI. |
| Ctrl + N | Stop the local request, discard the island's in-memory context and start a clean conversation. |
| Ctrl + Q or × | Quit both the island and the local AGY client. |
| ~/personal_apps/island/toggle --quit | Quit even when hidden. |

The first invocation starts a per-login Rust process. It stays alive until explicitly quit or the Wayland session ends. No tmux or login service is needed. Hiding destroys the Wayland surface and releases focus. The hidden island sleeps on file descriptors and can receive a reply. The next shortcut recreates the surface and shows the conversation. A stopped CLI cannot undo completed actions or guarantee that independently started tasks stop. AGY may retain its own history.

## Long chats

Starting with the eighth successful exchange, or after 24 KiB of user and assistant text, the model may include a short summary at the end of an answer to request a fresh conversation. The island checks only completed replies for that signal. It also rotates after 32 successful exchanges or 96 KiB of combined text, whichever comes first. These are local limits on visible content, not measures of the provider's remaining context window.

The new chat receives the summary alongside your next submitted prompt, without a separate background request. If no summary was produced at the limit, it gets bounded excerpts of the two most recent exchanges instead. The handoff can lose details. The last 12 earlier turns remain visible locally. Ctrl + N clears them and disables carryover for the fresh chat. The island does not save the transcript on disk.

## Responsiveness and context

The app starts AGY on first launch and sends submitted prompts through stdin. One persistent [AGY stream](https://antigravity.google/docs/cli/headless/) receives multiple messages. The UI displays response deltas as they arrive, replaces them with the final response, and excludes internal reasoning. The waiting indicator shows elapsed seconds. Network, tools and model inference still take time. After a model change the next process gets the conversation ID from this island, never another chat's most recent ID.

[island-chat.md](.agents/agents/island-chat.md) is the [project-local agent definition](https://antigravity.google/docs/subagents/?app=cli). It directs AGY to answer conversation naturally, avoid unrequested workspace inspection and keep answers readable on a small panel. No automatic screenshot is attached.

The island calls ~/.local/bin/agy in ~/personal_apps/island. Gemini Helium (Low) is the initial preset. Its effort is already in the variant. The island does not pass --effort or modify global AGY settings.

**Auto-approve remains enabled.** The --dangerously-skip-permissions option lets AGY use tools, run commands and modify files without further approval. The prompt asks it to confirm sensitive actions. This is guidance, not a permissions boundary. Retrying can repeat actions.

## Build and verification

The interface uses Rust, Wayland layer shell, Hyprland's focus-grab protocol, tiny-skia, Inter and libxkbcommon. Dismissal on outside click requires the compositor to advertise hyprland_focus_grab_manager_v1. Text uses font outlines with basic editing. No IME, clipboard integration or scaling beyond the current 1× display.

From ~/personal_apps/island, keep the .agents directory beside the project. Build and install with

```sh
cargo test --release --locked
cargo build --release --locked
install -m755 target/release/island .toggle-new
mv -f .toggle-new toggle
./toggle --bench
./toggle --preview
```

The benchmark measures local rendering and the pixel copy. The offline preview writes compact.png, composer.png, models.png, expanded.png and retry.png using sample choices and responses. Pass a directory after --preview to export frames. No AGY account is needed to render them. The installed shortcut runs ~/personal_apps/island/toggle. Remove the Visual island comment and binding from ~/.config/hypr/user.lua to uninstall the shortcut.

Visual references include [Tide Island](https://github.com/enhaoswen/Tide-island) and [quickshell-dynamic-island](https://github.com/lunanoir21/quickshell-dynamic-island).
