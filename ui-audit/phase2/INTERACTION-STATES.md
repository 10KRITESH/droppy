# Interaction states

[System](DESIGN-SYSTEM.md) · [Anatomy](COMPONENT-SPECIFICATIONS.md) · [Motion](MOTION-SPECIFICATION.md)

## Priority and vocabulary

Maintain separate values for availability, selection, focus, hover and an armed press. The drawing layer may describe an unavailable action, but authorization, operation identity, cancellation and persistence remain with the existing handlers. When the selected item also has focus, keep the selection cue and add the outline. Loading can replace an action with a different valid action, such as Stop.

| State | Overlay | Settings |
|---|---|---|
| Rest | Primary ink for content, muted explanation, neutral icon at 72%. Primary action has contrast-tested on-color. | Native foreground on background or group_box. Reserve primary for commits and state. |
| Hover | Pointer only for an available action, I-beam for draft, default for inert text. Row wash 7.5%, circular icon wash 11%, copy wash 10%. Use a destination or permission hint where the icon needs context. | Native hover tokens. Choices use secondary_hover with foreground. Tooltips explain an icon, reset value or shortcut. |
| Press | Feedback requires the pointer over its armed target. Typical neutral wash 18%. Selected rows strengthen the rim. Send graphic contracts to 28 while the hit remains 38. | Native active token or secondary_active for a choice. Preserve the focus ring and dimensions. |
| Focus | Draft caret, 1.5 px decision outline, or outlined reasoning destination. The family and quick prompt cursors use the highlighted row. | Keyboard focus_visible paints a ring outside custom choices. Native controls keep their own focus handling. |
| Selected | Opaque 16% accent mix, info foreground and a check on the active effort. Draft selection uses one continuous 28% fill per row. | Accent surface and primary border. A profile has a selection dot. Custom choices expose the toggled value, segments expose selected state. |
| Disabled | Dim neutral actions without a press animation. Keep an unsafe mode legible even while locked. Busy and unavailable header actions do not switch the model. | Native disabled flag. Preserve the label and explain unmet prerequisites. A disabled control must never appear selected solely because it is dimmed. |
| Loading | Orb, activity text, dots and elapsed time. Refreshing replaces Refresh and blocks a second refresh. | Disable conflicting operations and show the existing busy or saving indication. Preserve the draft on failure. |
| Outcome | Check or Copied, status notice, danger summary with Details, or updated selection. Return to the correct rest or hover state. | Persist selection in the editable draft. Apply, validation, save result and confirmation are distinct states. |

## Action contracts

- **Pointer.** Arm on press. Dragging away removes pressed feedback. Dispatch on release over the matching target. Never use the current pointer alone to resolve a stale link, changed turn or superseded approval. Confirm the layer is visible before exposing the control. Overlay target coordinates use the same panel offset as the surface.
- **Composer.** Typing expands. Shift+Enter inserts a line. Arrow selection follows graphemes, vertical movement uses displayed stops. Keep selection on the content during reflow. Empty and whitespace-only input leave send visually inactive. Waiting replaces send with stop. A failed question with an empty draft offers review before resubmission.
- **Model picker.** Left and Right move between columns, Tab switches where applicable, Up and Down move the candidate, Enter or Space commits, Escape dismisses. A check identifies the active effort while the ring indicates the next keyboard choice. Keep the composer and its background out of both picker layers.
- **Quick prompts.** Up and Down select a prompt, Enter inserts, Escape closes. Fit only the presentation preview. Full and Region describe the configured attachment action. The remove X acts on the attachment alone.
- **Approval.** Tab or Shift+Tab cycles through available detail, Deny, Always allow and Allow. Left and Right move the action focus. Enter or Space on detail toggles review. Page Up and Page Down navigate extended review. Enter or Space on a focused decision submits it. Escape first releases action focus. Hide the caret and suspend its timer until focus returns to editing.
- **Safety.** Shield plus Safe mode means approval prompts are in force. Bolt plus Auto-approve means automatic approval with sandbox on. An open lock indicates sandbox off. Always allow is limited to matching input for the session. Use the narrow consequence hint instead of truncating the isolation warning. A blocked change still goes through the application's existing permission checks.
- **Transcript.** Inline links show the fitted destination on hover and retain the exact destination for release checks. Block copy and reply copy use different cues. Confirm only a successful clipboard operation, then expire feedback independently of hover. Manual scroll permits inspection during streaming. Preserve the distinction between a scrolled viewport and absent content.
- **Failure and notice.** Show the short explanation first, retain the provider detail for disclosure, and distinguish a skipped private capture from a failed capture. Display notices in the header without stacking floating layers. Never use a tooltip as the only confirmation of a destructive choice.
- **Settings.** Tab moves through enabled controls. Arrow keys, Home and End move within custom option groups. Enter or Space activates. Keep the selected profile independent of the keyboard focus location. Expose Undo, Redo, Discard and Apply when dirty. Ctrl+Z, Ctrl+Shift+Z and Ctrl+S retain their existing handlers. Dirty close opens Keep editing / Discard changes. Escape cancels a pending dialog or inline confirmation as handled by GPUI.

## Verification examples

| Compare | Expected observation |
|---|---|
| [Empty](screenshots/empty.png) → [ready](screenshots/rest.png) → [hover](screenshots/hover.png) → [pressed](screenshots/pressed.png) | Same text origin, stable target center, color feedback before contraction |
| [Mode](screenshots/elevated.png) and [unlocked](screenshots/unlocked.png) | Different symbols and messages identify distinct security states |
| [Approval](screenshots/combined.png) → [pressed](screenshots/approval-pressed.png) or [keyboard focus](screenshots/approval-focus.png) | Stable button geometry, no competing caret when Deny has focus |
| [Copy](screenshots/code.png) → [Copied](screenshots/copied.png) | Code and language remain stationary while confirmation widens |
| [Settings](screenshots/settings-dark-accent-profiles.png) → [confirmation](screenshots/settings-light-confirmation.png) | Selection dot and focus ring are independent. Dialog names the pending destructive outcome. Examples use different desktop palettes. |

These are controlled state comparisons. The overlay specimens inject state into the actual renderer. They do not exercise a real clipboard, remote model, capture service or permission grant.
