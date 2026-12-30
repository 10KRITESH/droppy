# Dropy design system · Phase 2

**Baseline · 30 December 2026**

A compact Wayland overlay for the current task and a native GPUI window for configuration. Keep Pip, the adaptive shell, the user's appearance settings and the existing information hierarchy. This is the design contract for subsequent work. Changes to layout, branding and animation choreography need a separate design decision.

[Visual reference](VISUAL-REFERENCE.md) · [Tokens](DESIGN-TOKENS.md) · [Component specifications](COMPONENT-SPECIFICATIONS.md) · [Interaction states](INTERACTION-STATES.md) · [Motion](MOTION-SPECIFICATION.md) · [Implementation and verification](IMPLEMENTATION-REPORT.md)

![Pip and an expanded conversation using the Smoke material](screenshots/smoke.png)

## Rules for making a change

1. **Reserve the space first.** Measure text with its drawing face. Give controls their full target before fitting labels. Share coordinates across measurement, painting, clipping and input. Determine the active layer before caching it. Limit each cache key to properties that change its output.
2. **Use a semantic role.** Ink carries content, muted explains it, accent commits or selects, and info marks a link or notice. Pair warning, error and success with text or a recognizable symbol. Separate the fact that a permission is elevated from whether its control is currently available.
3. **Protect the user's context.** Keep drafts and transcript contents intact through fitting and scrolling. Preserve the focused action and distinguish it from the selected value. Keep the safe review path visible during tool requests. Never infer consent from hover, selection or animation.
4. **Preserve the compact footprint.** Use four-pixel spacing steps for new geometry and two-pixel adjustments for optical alignment. Keep existing row heights where changing them would reflow content. Hold the header, safety controls and bottom actions steady. Wrap, scroll, then abbreviate ancillary labels.
5. **Treat transparency as a compositing decision.** Evaluate the final background, including the material gradient, wallpaper and any local fill. Use explicit solid backing for a permission decision, selected picker row and code header. Respect the requested opacity elsewhere. Offer high contrast whenever predictable legibility matters.
6. **Use each engine's strengths.** Overlay controls use tiny-skia paths, bounded bitmaps and explicit hits. Settings uses the desktop theme, native components and rem-based sizing. The shared contract is the meaning of the visible state. An overlay accent choice does not recolor the settings desktop.

## Ownership

| Decision | Runtime authority | Editing rule |
|---|---|---|
| Overlay type, space, targets, opacity and motion | [tokens.rs](../../src/render/tokens.rs), [ui.rs](../../src/ui.rs) | Add a named value when multiple consumers share a measurement. Keep configuration limits in [config.rs](../../src/config.rs). |
| Glyph, line and table metrics | [font.rs](../../src/font.rs), [blocks.rs](../../src/render/blocks.rs), [draft.rs](../../src/render/draft.rs) | Measure and paint with matching faces. Keep block-specific optical offsets in block metrics. |
| Layer and state rendering | [mod.rs](../../src/render/mod.rs), [shell.rs](../../src/render/shell.rs), [widgets.rs](../../src/render/widgets.rs), [transcript.rs](../../src/render/transcript.rs) | Keep icon curves with their paths. Add a regression for visibility, pointer bounds or recomposition when changing a layer. |
| Desktop colors and dimensions | [theme.rs](../../settings/src/theme.rs) | Resolve GPUI roles after loading the window appearance and portal preferences. Verify projected button and slider tokens. |
| Native controls | [components.rs](../../settings/src/components.rs) | Extend SurfaceGroup, SectionHeader, form_row, choice and focus_ring. Keep state mutation in the caller. |

## Coverage checklist

| Complete | Family | Representative evidence |
|---|---|---|
| ✓ | Compact capsule, panel, header, Pip and window controls | [Compact](screenshots/compact.png) · [Expanded](screenshots/empty.png) |
| ✓ | Composer, selection, send, stop, caret and overflow | [Selection](screenshots/selection.png) · [Maximum](screenshots/maximum.png) · [Stop](screenshots/thinking.png) |
| ✓ | Conversation, Markdown, links, quotes, code, tables and copy | [Rich](screenshots/frost.png) · [Copied](screenshots/copied.png) · [Grid](screenshots/table-520.png) · [Stack](screenshots/table-420.png) |
| ✓ | Model, reasoning, refresh and quick prompts | [Keyboard](screenshots/picker.png) · [Prompts](screenshots/prompts.png) |
| ✓ | Attachment, privacy, sandbox, approval and review | [Combined](screenshots/combined.png) · [Unlocked](screenshots/unlocked.png) · [Review](screenshots/review.png) |
| ✓ | Waiting, tools, streaming, error and recovery | [Tools](screenshots/tools.png) · [Streaming](screenshots/streaming.png) · [Recovery](screenshots/recovery.png) |
| ✓ | Scrollbars, hints, notifications and feedback | [Tail](screenshots/table-tail.png) · [Hint](screenshots/hint-narrow.png) · [Notice](screenshots/notice.png) |
| ✓ | Native navigation, cards, choices, forms, dialog and footer | [Choices](screenshots/settings-dark-accent-profiles.png) · [Narrow form](screenshots/settings-dark-accent-narrow-providers.png) · [Dialog](screenshots/settings-light-confirmation.png) |
| ✓ | Type, geometry, light and dark roles, glass and reduced motion | [Type scale](screenshots/tokens-dark.png) · [Contrast](screenshots/glass-contrast.png) · [Motion contract](MOTION-SPECIFICATION.md) |

Coverage means a family has an implementation mapping, a specification and representative evidence. Validation limits and Phase 3 recommendations are recorded in the [report](IMPLEMENTATION-REPORT.md).
