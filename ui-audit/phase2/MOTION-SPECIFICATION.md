# Motion specification

[System](DESIGN-SYSTEM.md) · [State contracts](INTERACTION-STATES.md)

Keep the existing choreography. Motion conveys visibility, spatial continuity and progress. A status must still make sense in a single frame.

| Event | Source / nominal timing | Normal behavior | Reduced motion |
|---|---|---|---|
| Summon or reopen | motion::SHOW_MS · 340 ms | Centered capsule grows from 25% width and 38% height. Shell alpha ramps independently. Chrome enters above show progress 0.71 and width ≥300. | Immediately settle visible |
| Close | motion::HIDE_MS · 160 ms | Reverse visibility from current value. Clear damage from the previous bounds. | Immediately settle hidden |
| Expand / collapse | motion::EXPAND_MS · 360 ms | Interpolate compact width toward configured width. Header begins at 0.44, draft switches lanes at 0.45 and expanded text reaches full alpha at 0.88. | Switch once to final geometry |
| Resize / picker content | RESIZE_MS · 375 ms | Normalize extra height by 232. Clamp field, attachment and review against available height. Picker, divider, transcript and approval start revealing at 0.85 expansion. | No intermediate geometry |
| Attachment | Expansion progress 0.55–0.88 | Fade only while expanding. Retain current slot behavior at rest. | Immediately show the final chip when available |
| Waiting | motion::ORB_RADIANS_PER_SEC · 5 rad/s | Modulate the small cached orb and phase-shift the three status dots. Empty waiting uses a 60 ms fallback poll when a frame is not pending. Keep elapsed seconds live. | Fixed phase, text and elapsed time remain. Idle waiting fallback is 1 s. |
| Composer caret | motion::CARET_PERIOD · 530 ms per toggle | Restore only the saved 2 × 21 strip. Stop blinking in menus, during selection, permission action focus and close. | Solid while editing, absent when action focus owns input |
| Streaming | STREAM_THROTTLE · 50 ms | Throttle repeated formatting once pending content exceeds 2048 bytes at the same width and turn. Retain cached history. Show final completion promptly. | Same scheduling, no decorative reveal |
| Hover, pressed, focus and selection | Immediate | Render on the next eligible frame. Avoid delaying feedback, moving hit boxes or animating row reflow. | Identical |
| Copy success / notice | motion::COPIED_HOLD · 1500 ms / NOTICE_DURATION · 3 s | Hold confirmation or notice until its deadline. Keep the existing quit-confirmation deadline aligned. | Same readable hold time |
| Settings | GPUI native transitions | Use native button, switch, tooltip, scrolling and modal behavior. Portal updates apply through Theme and App. | Desktop reduced motion sets cx.set_reduce_motion. Overlay preference controls the preview and overlay independently. |

## Easing and interruption

[Motion::at and go](../../src/ui.rs) use quartic ease-out. With normalized elapsed time t clamped to 1, position is target + (start − target) × (1 − t)⁴. Start a reversal at the sampled position. Multiply the nominal duration by the square root of the remaining absolute distance. Resize uses normalized height, so a small delta resolves faster.

Desktop duration scale is clamped to 0–3. Appearance animation speed is a **duration multiplier** of 0–200%. Lower resolves faster. Either reduce-motion setting forces zero. Duration scaling applies to travel, while the normal waiting phase is time based. At zero, do not divide by duration or schedule a caret blink. Keep copy and notice deadlines and application timeouts separate from motion.

The content gate is shared by both picker layers, the divider and transcript. Require a picker width of at least 380 and height of at least 127. Transcript also ramps across the final 30 px of width. Reserve real control space during travel. During expansion and collapse, measure against the settled lane and clip against the live rectangle.

## What remains for the motion phase

Preserve the [Phase 1 intermediate frame](../phase1_after/after_06_mid_expand_t100ms.png) as a reference for the short camera and orb proximity. Evaluate that handoff, reversal velocity and insertion/removal continuity in a dedicated frame sequence. Phase 2 changes timing ownership and layer visibility. It introduces no new spring, animation library, duration scale, popup sequence or user setting.
