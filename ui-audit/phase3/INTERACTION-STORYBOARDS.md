# Phase 3 — Interaction Storyboards

**30 December 2026** · Intended behavior for **Adaptive Precision Glass** (detailed animation tuning remains a dedicated motion phase).

All motion preserves Phase 2's quartic ease-out (`target + (start − target) × (1 − t)⁴`) and honors `reduce_motion` / `animation_speed = 0` by jumping immediately to the final frame.

| Workflow | Start → Intermediate → Settled | Reduced-Motion Equivalent |
|---|---|---|
| **1. Summon & dismiss** | Hotkey `Super+I` → capsule opens from `25%×38%` centered (`340ms`), chrome fades in above `0.71` → caret solid at rest. Dismiss reverses from current progress (`160ms`) and clears damage rect. | Instant show/hide on next frame |
| **2. Compact → expanded** | First keypress/expand → shell grows `374×58 → 520×116+` (`360ms`); **fix Phase 1's `t=100ms` orb/camera proximity** by sliding camera button in smoothly below `TOP + 52` after `e = 0.55`; pixel clip keeps lines anchored with zero escaping caret. | Single swap to final expanded geometry |
| **3. Typing & multiline growth** | Single line → word wraps cleanly to row 2 (`+23px`) → row 3 (`+23px`) → caps at 3 lines and fades in `2px` vertical scrollbar thumb (`b.w - 60`). Compact collapse scrolls single-line horizontally to cursor. | Instant height step + scrollbar |
| **4. Open / close pickers** | Click model pill or press `Tab` / `Ctrl+P` → composer & transcript hide before shell cache updates (no bleed); opaque picker columns fade in above `e = 0.85`; `Esc` restores focus to draft cleanly. | Instant switch, zero fade |
| **5. Model selection** | `↑↓` moves keyboard focus ring independently of active `✓` checkmark; `Tab` switches column; `⏎` commits, closes picker, updates header pill without losing draft text. | Identical, immediate highlight |
| **6. Streaming response** | Submit → Pip animates gently + `Thinking · 1s` dots + Stop square → chunks stream with `50ms` throttle past 2 KB; unclosed code fence holds opaque `26px` header (`rust` + `Copy`); completion swaps Stop → Send and appends reply copy icon. | Static phase + live elapsed `s` counter |
| **7. Tool approval & review** | Tool request → Pip replaced by amber halo dot + header hint (`Enter to confirm · Esc to edit`); opaque amber-rimmed bar rises above composer; draft caret suspends while decision buttons own `Tab` focus; `Enter` on detail expands multi-page command preview (`PgUp`/`PgDn`). | Instant appearance, no pulse |
| **8. Copy confirmation** | Click `Copy` → clipboard writes exact raw bytes → pill shifts to success green `Copied` (or check icon for reply copy), widening left without moving language label; resets after `1500ms`. | Same `1500ms` hold |
| **9. Error recovery** | Failure → header shows `Request failed`; danger summary + copy + `Details` disclosure appear; empty draft placeholder switches to `Enter to review failed question…`; pressing Retry restores exact original question for editing before re-sending. | Instant switch |
| **10. Scrolling** | Wheel/trackpad scrolls by whole row pitch (`21px` prose / `19px` code); tall code block pins opaque `26px` header bar with `Copy` cleanly above clipped lines; manual scroll disengages `follow_tail`. | Same discrete row scrolling |
