# Visual reference

[Open the full reference sheet](REFERENCE.html) · [Component anatomy](COMPONENT-SPECIFICATIONS.md) · [All PNGs](screenshots/)

**53 original PNGs** · 44 overlay states, two tiny-skia token specimens and seven GPUI windows. Every image was inspected. The sheet uses local images and works offline. Open a captioned image at native resolution for pixel checks.

The [reference harness](../../src/render/reference.rs) draws sample data through Layout::draw, then composites the premultiplied result onto a deterministic gradient or split test field. Overlay images retain the 608 px canvas width. Only spare space beneath the shadow is cropped. The token specimens use the production font, paint, line and rounded-path functions. They are measurement sheets. The combined fixture uses a synthetic thumbnail. Waiting time, pointer state, confirmation and provider data are controlled inputs. No action was submitted to a provider.

Settings images are window readbacks from the GPUI driver under isolated headless Weston and Xwayland with a private desktop portal. The preview inside Appearance comes from Dropy's overlay executable. The desktop accent input was RGB (0.70, 0.06, 0.40). Standard windows are 1000 × 660. The smaller provider window is 760 × 540.

## Type, color and geometry

The second number is the line or enclosing control height. Composer text advances by 23 px within a 44 px well. The 24 px sample is the standalone target floor.

- [01 · Smoke · full opacity](screenshots/tokens-dark.png)
- [02 · Frost · full opacity](screenshots/tokens-light.png)

![Smoke · full opacity](screenshots/tokens-dark.png)

## Panel and composer

Pip anchors the left edge. The chevron and close control stay on the right. In expanded mode the camera aligns with the first row and send aligns with the final row.

- [03 · Compact · 374 × 60](screenshots/compact.png)
- [04 · Expanded · blank draft, inactive send](screenshots/empty.png)
- [05 · Ready to send](screenshots/rest.png)
- [06 · Pointer over send](screenshots/hover.png)
- [07 · Pressed · same target, smaller circle](screenshots/pressed.png)
- [08 · Selection · continuous fill](screenshots/selection.png)
- [09 · 420 · four lines, last three visible](screenshots/draft-420.png)
- [10 · 520 · same content](screenshots/draft-520.png)
- [11 · 580 · same content](screenshots/draft-580.png)
- [12 · 420 · 8192 bytes, thumb at bottom](screenshots/maximum.png)
- [13 · Same draft collapsed · tail follows caret](screenshots/compact-overflow.png)

![Selection · continuous fill](screenshots/selection.png)

## Materials and compositing

Compare the same reply and code on four materials. The Clear series straddles a near-black and near-white field. The bright half of 40% Clear demonstrates the remaining readability risk.

- [14 · Smoke · 85%](screenshots/smoke.png)
- [15 · Frost · 90%](screenshots/frost.png)
- [16 · Opal · 85% · violet accent](screenshots/opal.png)
- [17 · Solid · warm accent · opaque](screenshots/solid.png)
- [18 · Clear · 65%](screenshots/glass-clear-65.png)
- [19 · Clear · 40%](screenshots/glass-clear-40.png)
- [20 · Clear · high contrast overrides 40%](screenshots/glass-contrast.png)

![Smoke · 85%](screenshots/smoke.png)

## Models and prompts

At 420 px, rows fit between the title and the bottom edge. The reasoning check marks Low, while the outline on Medium marks keyboard focus. The prompt preview yields room to the attachment badge.

- [21 · Model and reasoning](screenshots/picker.png)
- [22 · Discovery failed · Refresh available](screenshots/picker-failed.png)
- [23 · Quick prompts · fourth selected, eight available](screenshots/prompts.png)

![Model and reasoning](screenshots/picker.png)

## Safety and attachments

Compare the shield, open lock and bolt as separate states. The decision bar keeps three targets visible. Focus on Deny removes the editing caret. Page information stays below the review text.

- [24 · Sandbox action · 520](screenshots/hint.png)
- [25 · Short consequence · 420](screenshots/hint-narrow.png)
- [26 · Sandbox off · Safe mode](screenshots/unlocked.png)
- [27 · Auto-approve · sandbox on](screenshots/elevated.png)
- [28 · Notice and private window](screenshots/notice.png)
- [29 · Unavailable capture](screenshots/capture-failed.png)
- [30 · Attachment, permission and multiline draft](screenshots/combined.png)
- [31 · Allow pressed · renderer state only](screenshots/approval-pressed.png)
- [32 · Keyboard focus on Deny](screenshots/approval-focus.png)
- [33 · Expanded detail · first of two pages](screenshots/review.png)

![Keyboard focus on Deny](screenshots/approval-focus.png)

## Responses and recovery

The waiting state has both text and a stop square. The code header has its own band. Copy confirmation expands left while preserving the code position. Recovery exposes technical details on demand.

- [34 · Thinking](screenshots/thinking.png)
- [35 · Using tools](screenshots/tools.png)
- [36 · Streaming · unclosed fence](screenshots/streaming.png)
- [37 · Long code · scrolled](screenshots/code.png)
- [38 · Same scroll position · Copied](screenshots/copied.png)
- [39 · Failed question · restore for review](screenshots/recovery.png)
- [40 · Failure details revealed](screenshots/error-details.png)

![Same scroll position · Copied](screenshots/copied.png)

## Table strategy

Compare the same four-column source at three widths. The last three frames use five headings at 520. The top and tail show different parts of the same stacked table.

- [41 · 420 · stacked](screenshots/table-420.png)
- [42 · 520 · four-column grid](screenshots/table-520.png)
- [43 · 580 · capped reading width](screenshots/table-580.png)
- [44 · Five headers before the first data row](screenshots/table-streaming.png)
- [45 · Five columns · manual start](screenshots/table-top.png)
- [46 · Five columns · automatic tail](screenshots/table-tail.png)

![520 · four-column grid](screenshots/table-520.png)

## Native settings

The settings window follows desktop appearance independently of the overlay preview. The profile dot identifies Minimal, while the thicker ring identifies Private. The isolated provider fixture has no AGY in its test path.

- [47 · Dark desktop · Appearance](screenshots/settings-dark-appearance.png)
- [48 · Light desktop · same overlay preview](screenshots/settings-light-appearance.png)
- [49 · Custom desktop accent · dirty footer](screenshots/settings-dark-accent-profiles.png)
- [50 · Selection and keyboard focus](screenshots/settings-light-profiles.png)
- [51 · High contrast · borders and labels](screenshots/settings-light-high-profiles.png)
- [52 · 760 × 540 · wrapping options, missing provider](screenshots/settings-dark-accent-narrow-providers.png)
- [53 · Dirty close · confirmation dialog](screenshots/settings-light-confirmation.png)

![Custom desktop accent · dirty footer](screenshots/settings-dark-accent-profiles.png)

## Regenerate the renderer samples

From the Dropy root, select a fresh output folder to keep this evidence intact.

```sh
export DROPPY_REFERENCE_DIR="$(mktemp -d)"
printf '%s\n' "$DROPPY_REFERENCE_DIR"
cargo test --offline --locked --bin droppy design_reference -- --ignored --nocapture
```

The ignored test is opt-in because it writes files. For GPUI, launch the driver build with the preview executable beside it in an isolated profile. Capture each appearance after it settles. In General choose Minimal, press Tab to focus Private, then request close for the dirty dialog. Cancel and quit the test instance. Keep test state independent of personal provider and desktop data.
