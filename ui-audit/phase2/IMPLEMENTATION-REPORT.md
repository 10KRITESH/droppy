# Phase 2 implementation report

**30 December 2026** · [System and checklist](DESIGN-SYSTEM.md) · [Full visual sheet](REFERENCE.html) · [Capture index](VISUAL-REFERENCE.md)

The overlay and settings now share the same role vocabulary, interaction priorities and measurement rules. The implementation keeps the CPU renderer, native GPUI controls, Pip assets, existing settings format and permission model. No new dependency, production preview command, install, commit, tag or push was introduced.

## Baseline and decisions

Reviewed the [Phase 1 report](../PHASE-01-RENDERING-REPORT.md), [UI findings](../../audit/07-UI-UX.md), [contrast findings](../../audit/08-ACCESSIBILITY.md), [later remediation results](../../audit/PERSONAL-USE-FINAL-REPORT.md), five historical overlay examples and a narrow settings example. Earlier audit values are historical. The checkout already had Phase 1 and other work in progress. The comparison used a source snapshot and release binary taken before Phase 2 edits, preserving that work and the historical evidence.

| Inconsistency found | Decision and code | Evidence |
|---|---|---|
| 420–580 clamping, widths, heights, row pitch, hit geometry and timing were repeated across input and paint. | [tokens.rs](../../src/render/tokens.rs) now centralizes them. [Bounds](../../src/ui.rs) and [Layout](../../src/render/mod.rs) share geometry with [draft](../../src/render/draft.rs), [measurement](../../src/render/measure.rs) and [widgets](../../src/render/widgets.rs). Derive limits from configuration. Preserve intentional optical exceptions. | Three widths, maximum draft, hit and cache tests |
| Fitting used character boundaries and repeated font choices. A long reasoning label or fence language could run into an action. | Use fitted_kind with matching face and whole graphemes. Reserve action space first. [Block metrics](../../src/render/blocks.rs) and [transcript](../../src/render/transcript.rs) share inline styles, gutters, gaps, copy and header dimensions. | Grapheme and oversized language tests, [Copy](screenshots/code.png), [Copied](screenshots/copied.png) |
| Selected row opacities differed between pickers. The cached well was drawn behind the last row. | Set layer visibility before [shell caching](../../src/render/shell.rs). Use one picker_row, selected backing, pressed feedback and separate reasoning focus. Hidden chrome rejects hits. | [Picker](screenshots/picker.png) and [prompts](screenshots/prompts.png), repeated menu-open / close regression |
| Draft caret competed with keyboard approval focus. Review used a confirmation hint. Decision text was masked with a full-canvas temporary layer. | One [action geometry](../../src/render/widgets/approval.rs) for wrap and paint, live glyph clipping, explicit review hints, and no caret or [blink timer](../../src/wayland/runtime.rs) during action focus. [Input cursor](../../src/wayland/input.rs) distinguishes inactive send and blocked sandbox changes. | [Focus](screenshots/approval-focus.png), [review](screenshots/review.png), existing approval tests |
| The sandbox consequence and private-capture text were cut off. Startup and request status could obscure which layer was active. | Short width-aware safety hints and measured attachment explanations, with an intact 24 px remove area. Apply feedback only to the armed target under the pointer. Retain action and request identity checks. | [420 hint](screenshots/hint-narrow.png), [private](screenshots/notice.png), [unavailable](screenshots/capture-failed.png) |
| Default alpha multipliers assumed an opaque base. Error, copied and secondary ink varied across consumers. | [Style](../../src/ui.rs) resolves five semantic colors once per appearance. [Shell](../../src/render/shell.rs) shares the gradient with the resolver. [Orb](../../src/render/orb.rs) now keys on surface and ink too. Transcript cache includes resolved colors and relevant presses. Mid-tone button fills use black if neither charcoal nor white reaches 4.5. | Compositing matrix below, 256 gray levels at four state strengths |
| Profiles, providers, materials and starter cards duplicated keyboard, border and fill logic. Footer buttons and slider could retain stale native fallback colors. | [Theme](../../settings/src/theme.rs) maps state colors into GPUI button and slider roles after portal overrides. [Components](../../settings/src/components.rs) centralizes choice, focus_ring and form_row. [Navigation](../../settings/src/main.rs), [appearance](../../settings/src/appearance.rs), [pages](../../settings/src/pages.rs), [providers](../../settings/src/providers.rs) and [diagnostics](../../settings/src/diagnostics.rs) consume native roles. | [Custom accent](screenshots/settings-dark-accent-profiles.png), [narrow](screenshots/settings-dark-accent-narrow-providers.png), driver tests |
| Native muted and light warning colors lost contrast on cards or hover. | Resolve foreground and action pairs independently in light and dark. Preserve native light surfaces and desktop accent choice. Expose selected or toggled state on custom controls. | choice_and_status_contrast_in_both_modes and desktop_preferences_apply_and_reset |

## Wide tables

[Phase 1 image 20](../phase1_after/after_20_table_stacked_520.png) is a five-column table at the bottom of a scrolled viewport. [Image 21](../phase1_after/after_21_table_columnar_520.png) has three columns. The original labels describe the actual layouts. The new [top](screenshots/table-top.png) and [tail](screenshots/table-tail.png) renders reproduce the apparent missing fields without changing follow-tail.

Three separate defects were confirmed in build_table_block. Proportional shrinking could take a neighboring column below 100 px, a stacked table without data rows lost all headings, and the final wrapped grid cell could consume the budget without reporting truncation. The implementation now distributes only spare width, emits headers while awaiting records and propagates the cell's cut flag. Tests cover 420, 463, 464, 520 and 580. See the same long endpoint at [420](screenshots/table-420.png), [520](screenshots/table-520.png) and [580](screenshots/table-580.png), plus the [header-only state](screenshots/table-streaming.png).

## Contrast after compositing

The shell test reads premultiplied pixels at five heights, including the composer. It composites them over black, white, slate and saturated yellow. Each material uses four accent cases and four opacity/contrast cases. Ratios below are minima for full-strength primary ink or the weakest of muted, info, warning, success and danger against sampled backgrounds. The measurements exclude antialiased glyph edges.

| Material | Primary at 65% | Other roles at 65% | Other roles at 75% | Other roles at 100% | Other roles in high contrast |
|---|---:|---:|---:|---:|---:|
| Clear | 4.526 | 3.253 | 4.511 | 4.623 | 4.570 |
| Smoke | 4.759 | 3.199 | 4.550 | 4.516 | 4.541 |
| Frost | 5.845 | 3.606 | 4.782 | 5.439 | 5.439 |
| Opal | 5.025 | 3.735 | 4.926 | 5.164 | 4.939 |
| Solid | 16.404 | 5.208 | 5.208 | 5.208 | 5.132 |

Primary composer ink reached at least 4.522 and tested selected-row pairs at least 4.502 across these cases. The Copied text was also tested against its tinted header. The user-controlled 0–100 opacity range remains intact. On white, Clear at 40% yields 2.410 for primary text at the sampled header position. High contrast takes that to 15.738. At 0% a matching background can give 1.000. Compare [65%](screenshots/glass-clear-65.png), [40%](screenshots/glass-clear-40.png) and [high contrast](screenshots/glass-contrast.png).

These checks cover the listed combinations. At 65%, secondary roles can fall below 4.5 on opposing wallpaper. At very low opacity even white or black primary ink can fail. High contrast forces an opaque configured material. The app does not read the user's wallpaper. GPUI tests require 4.5 for label, muted and action pairs and 3 for focus and selection on the tested surfaces. Native off-switch tracks remain subtle in high contrast.

## Validation

| Check | Result |
|---|---|
| Both manifests, cargo fmt --check | Passed |
| Both manifests, cargo clippy --offline --locked --all-targets -- -D warnings | Passed with default features and again with --all-features |
| Both manifests, cargo build --offline --locked --release | Passed. Overlay 3,714,120 bytes. Settings 47,230,552 bytes. Production builds remain in the respective target/release directories. |
| Overlay, cargo test --offline --locked --bin droppy | 278 passed, 0 failed, 2 ignored by default. Ran design_reference separately. The other test spends live AGY quota and stayed excluded. |
| Settings, cargo test --manifest-path settings/Cargo.toml --offline --locked | 32 passed |
| Settings with --features driver | 37 passed, including the default tests |
| Generated evidence | 44 actual Layout::draw states, 2 production-primitive token sheets and 7 isolated GPUI window readbacks. Inspected all 53. The [visual reference](VISUAL-REFERENCE.md) records provenance and regeneration. |
| Source integrity | git diff --check clean. The opt-in raster generator is compiled only under cfg(test). No configuration schema or dependency changes in Phase 2. |

New overlay regressions include hidden_layers_have_no_targets_or_cached_composer, fitted_labels_preserve_whole_graphemes_and_face_widths, sandbox_consequence_fits_the_narrowest_header, accent_actions_keep_aa_across_midtones_and_press_states, semantic_inks_on_composited_materials, airy_clear_keeps_requested_alpha_and_high_contrast_offers_opaque_fallback, table_breakpoint_reserves_each_column_even_with_a_long_endpoint, stacked_table_shows_headers_while_waiting_for_the_first_record, grid_reports_truncation_when_the_last_cell_exhausts_the_budget and long_fence_identifier_keeps_copy_and_copied_targets_clear.

## Performance

Same machine and built-in --bench fixture, both binaries built with cargo build --offline --locked --release --features devtools. Alternated invocation order across seven pairs from the same project filesystem, each bounded to 20 seconds. Numbers are the medians of run medians and run p95s in microseconds. [Raw measurements](benchmarks.csv) include startup and peak RSS. Phase 1's removed one-off rich-text harness had different inputs. The saved pre-change release is the matched baseline.

| Work per run | Before median / p95 | Phase 2 median / p95 |
|---|---:|---:|
| 600 expansion frames including dirty BGRA copy | 443.95 / 509.95 | 441.45 / 487.56 |
| 200 settled frames | 225.98 / 263.48 | 225.17 / 257.44 |
| 200 caret-only frames | 1.492 / 1.513 | 1.453 / 1.483 |
| 200 twelve-turn scroll frames | 283.70 / 343.39 | 279.28 / 331.33 |
| 200 cached hover frames | 294.00 / 352.41 | 294.08 / 350.47 |
| 100 streaming Markdown frames | 316.46 / 1051.89 | 326.44 / 1028.65 |

Streaming median increased about 10 µs (3.2%). Its p95 fell about 23 µs. An independent seven-pair temporary-filesystem run measured 298.81 → 297.38 µs on streaming. No consistent material slowdown emerged. Median startup including drawing was 4.19 → 4.12 ms. Devtools executable size was 3,767,192 → 3,764,472 bytes.

The first temporary-filesystem run reported 13,836 → 14,648 KiB peak RSS. Ten paired process samples isolated a difference in shared-memory residency, with anonymous memory within 12 KiB. Repeating on the same Btrfs project filesystem removed the shared-memory component. Median child peak RSS from wait4 was 14,864 → 14,784 KiB. An independent ten-pair /proc sample measured 15,030 → 15,032 KiB median peak RSS and 8,270 → 8,272 KiB anonymous. The memory checks cover the renderer workload. Long-running desktop and GPUI memory remain unmeasured.

## Remaining limits and Phase 3 recommendations

1. Test a content backing or a readability warning for low opacity before changing the slider contract. Check high-contrast switch tracks and disabled safety labels on real desktop themes.
2. Evaluate the existing compact camera/orb handoff and scroll-edge motion in the motion phase. Full code rows are preferred where space permits. Very short views still use pixel clipping to keep content reachable.
3. Preserve Phase 1 limits on complex text shaping, BiDi and composed emoji, as well as plain-text formatting within table cells. Keyboard coverage in the layer surface differs from a native GPUI accessibility tree.
4. Reuse this fixture set for Phase 3 visual comparisons. The overlay is rendered offscreen against controlled backgrounds. Actual compositor blur, live backend workflows and desktop-wide accessibility were outside this validation.

Phase 2 ends at shared styles, measured component behavior and this reference. The installed application and historical artifacts were left in place.
