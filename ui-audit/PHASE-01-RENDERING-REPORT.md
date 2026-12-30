# Phase 1 — Dropy Rendering Foundation Overhaul Report

**Date:** 2026-12-30  
**Scope:** Text layout, font/Unicode rendering, composer interaction/clipping, and Markdown/transcript presentation (tiny-skia renderer preserved, zero new dependencies added).  
**Live binary rebuilt & installed:** `/home/kriteshgoud/.local/bin/droppy` (release, stripped, LTO thin, updated after each batch).

---

## 1. Defect Resolution Summary

| # | Defect (from visual audit) | Status | Root-cause fix | Primary files | Evidence |
|---|---|---|---|---|---|
| 1 | Caret escaping panel bounds during expansion | **Fixed** | Added pixel-level `Clip` rectangle bound to both text lane and live panel interior; clamped caret inside `[clip.x0, clip.x1]` and `[clip.y0, clip.y1]` | `src/render/mod.rs`, `src/render/draft.rs` | `after_06_mid_expand_t100ms.png`, `mid_expand_never_lets_caret_escape_panel_bounds` |
| 2 | Characters vanishing / blank gaps during width transitions | **Fixed** | Replaced hard glyph-skip checks (`px < x`, `px + adv > x + limit`) with true pixel clipping (`blit_glyph_clipped`) while keeping expanded lines anchored | `src/render/mod.rs`, `src/render/draft.rs` | `after_07_mid_expand_t180ms.png`, `after_08_live_expand_t120ms.png` |
| 3 | Multiline composer height exceeding animated `b.h` | **Fixed** | Clamped live `b.field_h` to `(b.h - 24.).max(44.)` during animation after computing `min_extra` | `src/render/mod.rs` | `mid_expand_never_lets_caret_escape_panel_bounds` |
| 4 | Compact mode abruptly dropping row 0 past wrap width | **Fixed** | Added dedicated single-line `compact_stops()` layout when `!open` with smooth horizontal pixel-clipped scroll (keeps `\n` as space advance) | `src/render/draft.rs` | `after_04_compact_overflow.png`, `after_05_compact_multiline.png`, `after_09_collapse_t080ms.png`, `compact_mode_keeps_single_line_and_scrolls_smoothly_past_wrap_boundary` |
| 5 | Character-only wrapping & leading spaces in composer | **Fixed** | Implemented word-aware, grapheme-safe wrapping (`split_inclusive(' ')` + `grapheme_indices(true)`) preserving trailing spaces on the preceding row | `src/render/draft.rs` | `after_01_word_wrap.png`, `word_wrap_avoids_splitting_words_and_leading_spaces` |
| 6 | Trailing spaces wrapping caret onto phantom blank row | **Fixed** | Excluded trailing spaces from triggering wrap and clamped space-only advance inside `width` | `src/render/draft.rs` | `after_03_trailing_spaces.png`, `trailing_spaces_stay_on_same_row_without_phantom_blank_line` |
| 7 | Per-character selection highlight seams | **Fixed** | Merged contiguous selected glyphs per row into a single `rect_clipped()` fill | `src/render/draft.rs` | `after_10_selection_seamless.png` |
| 8 | Missing overflow indicator on >3-line / 8 KB drafts | **Fixed** | Tracked uncapped `stops_total_rows` and rendered a subtle 2px vertical scrollbar thumb inside the expanded well (`x = b.x + b.w - 60.`) | `src/render/draft.rs`, `src/render/mod.rs` | `after_02_8kb_scrollbar.png`, `after_12_combo_draft_attach_approval.png` |
| 9 | CJK characters rendering as `.notdef` tofu | **Fixed** | Added mmap-backed `NotoSansCJK-Regular.ttc` fallback (JP Regular face 0 + Mono face 5, fontconfig fallback) via existing `memmap2` crate | `src/font.rs` | `after_11_input_unicode.png`, `after_23_rsp_unicode.png`, `cjk_and_emoji_resolve_beyond_tofu_when_installed` |
| 10 | Emoji & `U+FE0F` variation selectors rendering as tofu | **Fixed** | Added mmap-backed `NotoColorEmoji.ttf` CBDT/CBLC PNG decoding via existing `png` crate with box-filtered premultiplied RGBA blitting; mapped zero-width/variation selectors (`U+FE0E`, `U+FE0F`, `U+200B..=200D`, `U+2060`, `U+FEFF`) to zero advance/ink | `src/font.rs`, `src/render/mod.rs` | `after_11_input_unicode.png`, `after_23_rsp_unicode.png`, `variation_selectors_and_zwj_have_zero_width_and_no_ink` |
| 11 | Decomposed combining marks shifted right of base glyph | **Fixed** | Added shared `combining_mark_x()` centering zero-advance marks horizontally over the preceding base glyph in both `label_kind_clipped()` and `draft()` | `src/render/mod.rs`, `src/render/draft.rs` | `after_11_input_unicode.png`, `after_23_rsp_unicode.png` |
| 12 | Grapheme-unsafe word stepping (`Ctrl+Left/Right`) | **Fixed** | Updated `Draft::step_word` to iterate `grapheme_indices(true)` instead of `char_indices()`; updated `wrap_bounded` to wrap by grapheme clusters | `src/ui.rs`, `src/render/mod.rs` | `cargo test --bin droppy` |
| 13 | `*italic*` rendering as bold (or upright axis stub) | **Fixed** | Added `FaceKind::Italic` loading genuine italic face (`NotoSans-Italic.ttf` / fallbacks) and `SpanStyle::Italic` end-to-end across parser, blocks, and transcript | `src/font.rs`, `src/format.rs`, `src/render/blocks.rs`, `src/render/transcript.rs` | `after_13_420_kitchen_sink.png`, `after_14_580_kitchen_sink.png`, `after_23_rsp_unicode.png` |
| 14 | Sticky `Copy` pill overlapping scrolled code lines | **Fixed** | Added dedicated `26px` opaque code-block header band displaying optional language tag + `Copy` pill, with scrolled code pixel-clipped strictly beneath it | `src/render/blocks.rs`, `src/render/transcript.rs` | `after_16_scrolled_code_header.png`, `after_17_streaming_code_fence.png` |
| 15 | Orphaned punctuation across styled spans (e.g. `docs` / `.`) | **Fixed** | Added lookahead `attached_punct_width()` in `styled_rows()` so closing punctuation right after links/code/bold stays attached to the preceding word | `src/render/blocks.rs` | `after_13_420_kitchen_sink.png`, `link_trailing_punctuation_stays_attached_instead_of_orphaning` |
| 16 | Character-only wrapping inside code blocks | **Fixed** | Updated `code_rows()` to prefer delimiter/token boundaries (`' '`, `'/'`, `'_'`, `','`, `'('`, `')'`, `'.'`, `':'`, `';'`, `'-'`, `'='`) in the last ~42% of a line with grapheme-safe fallback | `src/render/blocks.rs` | `after_16_scrolled_code_header.png` |
| 17 | Nested lists & ordered lists losing hanging indent on wrap | **Fixed** | Added `detect_line_prefix()` in `styled_rows()` applying hanging indent to continuation rows for bullets, nested bullets, and multi-digit numbered items | `src/render/blocks.rs` | `after_18_nested_lists.png`, `nested_list_and_blockquote_carry_indent_and_quote_flags` |
| 18 | Incomplete blockquote formatting | **Fixed** | Added per-row `row_quotes` metadata, indented quote text away from the rail, replaced the overlapping leading `› ` glyph visually with a continuous 2px vertical quote rail | `src/render/blocks.rs`, `src/render/transcript.rs` | `after_19_blockquote_rail.png` |
| 19 | Flattened Markdown tables | **Fixed** | Added structured `DocBlock::Table { headers, rows }` and `build_table_block()`: aligned columnar grid with header tint & dividers when `cols * 100px <= prose_w`, stacked key-value cards with record dividers for wider tables | `src/format.rs`, `src/render/blocks.rs`, `src/render/transcript.rs` | `after_20_table_stacked_520.png`, `after_21_table_columnar_520.png`, `markdown_table_produces_structured_table_block` |
| 20 | Mid-word >64 KiB response truncation | **Fixed** | Updated `display_prefix()` to step back up to 128 bytes to the nearest `\n` or `' '` boundary when byte-truncating | `src/render/blocks.rs` | `after_22_over_64kb_word_cut.png`, `over_64k_truncation_steps_back_to_word_boundary` |
| 21 | Inconsistent inline-code pill height/padding & viewport clipping | **Fixed** | Pixel-clipped transcript text, links, underlines, and error actions to viewport `vp_clip`; normalized inline code pill height (`16.5px`, `base - 12.2`) | `src/render/transcript.rs` | `after_13_420_kitchen_sink.png`, `after_15_frost_light_rich.png` |
| 22 | Unclosed streaming code fence layout stability | **Preserved & improved** | Retained `50ms` streaming throttle and unclosed-fence `CodeBlock` parsing; opaque `26px` header band now prevents line-1 crowd against `Copy` while streaming | `src/render/blocks.rs`, `src/render/transcript.rs` | `after_17_streaming_code_fence.png` |

---

## 2. Release Benchmarks (final polish build)

Measured via `--release` unit harness on this host (`520px`, `Smoke`, `tiny-skia` CPU renderer):

| Metric | Final Phase 1 | Notes |
|---|---:|---|
| `font_init` | `2.55 ms` | Loads primary + Bold + `NotoSans-Italic` + mmap'd CJK (`19 MB`) + mmap'd Color Emoji (`11 MB`) |
| `cold_rich` | `1.60 ms` | Full parse, layout, rasterize of mixed Markdown + code block |
| `cached_rich` | `237.0 µs` | Steady-state redraw with shell/header/transcript caches |
| `keystroke` | `237.3 µs` | Single character insert + re-wrap + redraw |
| `blink` | `0.6 µs` | Saved `2×21` strip caret blink |
| `big_md_40` | `1.86 ms` | 40 headings + paragraphs + code blocks cold layout & draw |
| `uni_cold` | `1.22 ms` | First render with CJK + CBDT PNG color emoji decode + combining mark |
| `uni_cached` | `220.8 µs` | Cached redraw of Unicode + emoji response |

*Note:* No historical benchmark file (`ui-audit/` or `benches/`) existed in the repository prior to Phase 1, so the numbers above serve as the new verified Phase 1 baseline. Every steady-state metric remains well under `0.25 ms` (sub-millisecond at 144 Hz+), and caret blink is `0.6 µs`.

---

## 3. Validation Checks

- **Formatting:** `cargo fmt` clean on all modified files.
- **Strict Clippy:** `cargo clippy --bin droppy --all-targets -- -D warnings` — **0 warnings, 0 errors**.
- **Unit & property tests:** `cargo test --bin droppy --quiet` — **268 passed, 0 failed, 1 ignored** (includes 9 new regression tests for CJK/emoji, variation selectors, word-wrap, trailing spaces, compact overflow, mid-expand caret clamping, orphan punctuation, nested list/blockquote flags, 64 KiB word-boundary truncation, and columnar/stacked tables).
- **Screenshots:** 23 after-screenshots captured and visually inspected in [`ui-audit/phase1_after/`](phase1_after/). Historical audit screenshots in `/home/kriteshgoud/Downloads/audit_shots/` and `/home/kriteshgoud/Downloads/dropy_review_pack/` were preserved untouched.
- **Live binary:** Built in release and installed to `/home/kriteshgoud/.local/bin/droppy` (`3.7 MB`, updated after Batch 1, Batch 2, Batch 3, and final polish).

---

## 4. Genuine Remaining Limitations (Deferred / Out of Scope)

- **Complex OpenType shaping (HarfBuzz):** Combining-mark centering handles common Latin diacritics cleanly (`e\u{0301}` → `é`), and emoji ZWJ/variation selectors no longer emit tofu, but full ligatures, RTL BiDi (Arabic/Hebrew), and multi-codepoint ZWJ emoji composition (e.g. family/skin-tone sequences) are not shaped without adding a shaping library (e.g. `rustybuzz`).
- **Mid-expand orb/camera crossfade (`t=100ms`, `after_06_mid_expand_t100ms.png`):** During the ~40ms window right after `DRAFT_HANDOFF` (`e ≈ 0.45..0.60`), the fading camera button sits slightly close to the transitioning orb icon. Visually soft due to low fade alpha, but a future motion pass (Phase 2) can adjust `DRAFT_HANDOFF` timing or vertical slide.
- **Table header row in stacked mode:** In `after_20_table_stacked_520.png`, the panel viewport shows the tail of row 1 + row 2 because transcripts default to bottom-scroll (`follow_tail`). Scrolling up displays row 1's `Provider:` / `Endpoint:` lines cleanly; full Markdown table inline links/code cells inside table cells are also rendered as plain text for now.
- **Transcript text selection:** Still out of scope for Phase 1 (deferred to a later phase).
- **Settings application (`droppy-settings`):** Intentionally untouched in Phase 1 per scope.
