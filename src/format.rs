// Structured Markdown parser yielding styled prose spans and fenced code blocks.
// Raw HTML tags and file:// targets are stripped; http(s):// links stay clickable.
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanStyle {
    Normal,
    Bold,
    Italic,
    Code,
    Link,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyledSpan {
    pub text: String,
    pub style: SpanStyle,
    pub url: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocBlock {
    Prose(Vec<StyledSpan>),
    CodeBlock {
        code: Arc<str>,
        lang: Option<Arc<str>>,
    },
    Table {
        headers: Vec<Vec<StyledSpan>>,
        rows: Vec<Vec<Vec<StyledSpan>>>,
    },
}

fn keep_url(url: &str) -> bool {
    crate::clipboard::is_safe_url(url)
}

fn is_plain_fast(text: &str) -> bool {
    !text.bytes().any(|b| {
        matches!(
            b,
            b'*' | b'_'
                | b'`'
                | b'['
                | b']'
                | b'<'
                | b'>'
                | b'#'
                | b'\\'
                | b'-'
                | b'+'
                | b'~'
                | b'!'
                | b'.'
                | b'\n'
                | b'\r'
                | b'&'
        )
    })
}

fn push_span(spans: &mut Vec<StyledSpan>, text: &str, style: SpanStyle, url: Option<&Arc<str>>) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut()
        && last.style == style
        && last.url.as_deref() == url.map(Arc::as_ref)
    {
        last.text.push_str(text);
        return;
    }
    spans.push(StyledSpan {
        text: text.to_owned(),
        style,
        url: url.cloned(),
    });
}

fn inline_style(
    active_link: Option<&Arc<str>>,
    strong_depth: usize,
    emphasis_depth: usize,
    heading_depth: usize,
) -> (SpanStyle, Option<&Arc<str>>) {
    if let Some(u) = active_link {
        (SpanStyle::Link, Some(u))
    } else if strong_depth > 0 || heading_depth > 0 {
        (SpanStyle::Bold, None)
    } else if emphasis_depth > 0 {
        (SpanStyle::Italic, None)
    } else {
        (SpanStyle::Normal, None)
    }
}

fn trim_spans(spans: &mut Vec<StyledSpan>) {
    while let Some(first) = spans.first_mut() {
        let trimmed = first.text.trim_start();
        if trimmed.is_empty() {
            spans.remove(0);
        } else {
            let drain = first.text.len() - trimmed.len();
            if drain > 0 {
                first.text.drain(..drain);
            }
            break;
        }
    }
    while let Some(last) = spans.last_mut() {
        let trimmed = last.text.trim_end();
        if trimmed.is_empty() {
            spans.pop();
        } else {
            last.text.truncate(trimmed.len());
            break;
        }
    }
}

fn flush_prose(blocks: &mut Vec<DocBlock>, spans: &mut Vec<StyledSpan>) {
    while let Some(last) = spans.last_mut() {
        let trimmed = last.text.trim_end_matches('\n');
        if trimmed.is_empty() {
            spans.pop();
        } else {
            last.text.truncate(trimmed.len());
            break;
        }
    }
    if !spans.is_empty() {
        blocks.push(DocBlock::Prose(std::mem::take(spans)));
    }
}

pub fn parse(text: &str) -> Vec<DocBlock> {
    if text.is_empty() {
        return Vec::new();
    }
    if is_plain_fast(text) {
        let trimmed = text.trim_end();
        if trimmed.is_empty() {
            return Vec::new();
        }
        return vec![DocBlock::Prose(vec![StyledSpan {
            text: trimmed.to_owned(),
            style: SpanStyle::Normal,
            url: None,
        }])];
    }

    let mut blocks = Vec::new();
    let mut spans: Vec<StyledSpan> = Vec::new();
    let mut list: Vec<Option<u64>> = Vec::new();
    let mut strong_depth = 0usize;
    let mut emphasis_depth = 0usize;
    let mut heading_depth = 0usize;
    let mut active_link: Option<Arc<str>> = None;
    let mut code_block: Option<String> = None;
    let mut code_lang: Option<Arc<str>> = None;
    let mut table_headers: Option<Vec<Vec<StyledSpan>>> = None;
    let mut table_rows: Vec<Vec<Vec<StyledSpan>>> = Vec::new();
    let mut table_row: Option<Vec<Vec<StyledSpan>>> = None;
    let mut in_table_head = false;
    let mut in_table = false;
    let mut cell_spans: Vec<StyledSpan> = Vec::new();
    for event in Parser::new_ext(text, pulldown_cmark::Options::ENABLE_TABLES) {
        if let Some(ref mut code) = code_block {
            match event {
                Event::Text(s) => code.push_str(&s),
                Event::End(TagEnd::CodeBlock) => {
                    let trimmed = code.trim_end_matches('\n');
                    let lang = code_lang.take();
                    if !trimmed.is_empty() {
                        blocks.push(DocBlock::CodeBlock {
                            code: Arc::from(trimmed),
                            lang,
                        });
                    }
                    code_block = None;
                }
                _ => {}
            }
            continue;
        }

        if in_table {
            match event {
                Event::Start(Tag::TableHead) => {
                    in_table_head = true;
                    table_row = Some(Vec::new());
                }
                Event::End(TagEnd::TableHead) => {
                    if let Some(r) = table_row.take() {
                        table_headers = Some(r);
                    }
                    in_table_head = false;
                }
                Event::Start(Tag::TableRow) => {
                    table_row = Some(Vec::new());
                }
                Event::End(TagEnd::TableRow) => {
                    if let Some(r) = table_row.take() {
                        if in_table_head && table_headers.is_none() {
                            table_headers = Some(r);
                        } else {
                            table_rows.push(r);
                        }
                    }
                }
                Event::Start(Tag::TableCell) => {
                    cell_spans.clear();
                }
                Event::End(TagEnd::TableCell) => {
                    trim_spans(&mut cell_spans);
                    if let Some(ref mut r) = table_row {
                        r.push(std::mem::take(&mut cell_spans));
                    } else {
                        cell_spans.clear();
                    }
                }
                Event::Start(Tag::Strong) => strong_depth += 1,
                Event::End(TagEnd::Strong) => strong_depth = strong_depth.saturating_sub(1),
                Event::Start(Tag::Emphasis) => emphasis_depth += 1,
                Event::End(TagEnd::Emphasis) => emphasis_depth = emphasis_depth.saturating_sub(1),
                Event::Start(Tag::Link { dest_url, .. }) => {
                    if keep_url(&dest_url) {
                        active_link = Some(Arc::from(dest_url.as_ref()));
                    }
                }
                Event::End(TagEnd::Link) => {
                    active_link = None;
                }
                Event::Text(s) => {
                    let (style, url) =
                        inline_style(active_link.as_ref(), strong_depth, emphasis_depth, 0);
                    push_span(&mut cell_spans, &s, style, url);
                }
                Event::Code(s) => {
                    push_span(
                        &mut cell_spans,
                        &s,
                        if active_link.is_some() {
                            SpanStyle::Link
                        } else {
                            SpanStyle::Code
                        },
                        active_link.as_ref(),
                    );
                }
                Event::SoftBreak | Event::HardBreak => {
                    let (style, url) =
                        inline_style(active_link.as_ref(), strong_depth, emphasis_depth, 0);
                    push_span(&mut cell_spans, " ", style, url);
                }
                Event::End(TagEnd::Table) => {
                    in_table = false;
                    strong_depth = 0;
                    emphasis_depth = 0;
                    active_link = None;
                    let headers = table_headers.take().unwrap_or_default();
                    let rows = std::mem::take(&mut table_rows);
                    if !headers.is_empty() || !rows.is_empty() {
                        blocks.push(DocBlock::Table { headers, rows });
                    }
                }
                _ => {}
            }
            continue;
        }

        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                flush_prose(&mut blocks, &mut spans);
                code_lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        let info = info.trim();
                        if info.is_empty() {
                            None
                        } else {
                            Some(Arc::from(info))
                        }
                    }
                    CodeBlockKind::Indented => None,
                };
                code_block = Some(String::new());
            }
            Event::Start(Tag::Strong) => strong_depth += 1,
            Event::End(TagEnd::Strong) => strong_depth = strong_depth.saturating_sub(1),
            Event::Start(Tag::Emphasis) => emphasis_depth += 1,
            Event::End(TagEnd::Emphasis) => emphasis_depth = emphasis_depth.saturating_sub(1),
            Event::Start(Tag::Heading { .. }) => {
                heading_depth += 1;
                let break_text = match spans.last() {
                    None => None,
                    Some(s) if s.text.is_empty() || s.text.ends_with("\n\n") => None,
                    Some(s) if s.text.ends_with('\n') => Some("\n"),
                    Some(_) => Some("\n\n"),
                };
                if let Some(break_text) = break_text {
                    push_span(&mut spans, break_text, SpanStyle::Normal, None);
                }
            }
            Event::End(TagEnd::Heading(_)) => {
                heading_depth = heading_depth.saturating_sub(1);
                push_span(&mut spans, "\n\n", SpanStyle::Normal, None);
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                if keep_url(&dest_url) {
                    active_link = Some(Arc::from(dest_url.as_ref()));
                }
            }
            Event::End(TagEnd::Link) => {
                active_link = None;
            }
            Event::Start(Tag::Table(_)) => {
                flush_prose(&mut blocks, &mut spans);
                in_table = true;
                table_headers = None;
                table_rows.clear();
                table_row = None;
                in_table_head = false;
                cell_spans.clear();
            }
            Event::Text(s) => {
                let (style, url) = inline_style(
                    active_link.as_ref(),
                    strong_depth,
                    emphasis_depth,
                    heading_depth,
                );
                push_span(&mut spans, &s, style, url);
            }
            Event::Code(s) => {
                push_span(
                    &mut spans,
                    &s,
                    if active_link.is_some() {
                        SpanStyle::Link
                    } else {
                        SpanStyle::Code
                    },
                    active_link.as_ref(),
                );
            }
            Event::InlineHtml(_) | Event::Html(_) => {}
            Event::SoftBreak => {
                let (style, url) = inline_style(
                    active_link.as_ref(),
                    strong_depth,
                    emphasis_depth,
                    heading_depth,
                );
                push_span(&mut spans, " ", style, url);
            }
            Event::Start(Tag::BlockQuote(_)) => {
                let needs_nl = spans.last().is_some_and(|s| {
                    !s.text.is_empty() && !s.text.ends_with('\n') && !s.text.ends_with("› ")
                });
                if needs_nl {
                    push_span(&mut spans, "\n", SpanStyle::Normal, None);
                }
                push_span(&mut spans, "› ", SpanStyle::Normal, None);
            }
            Event::HardBreak | Event::Rule => push_span(&mut spans, "\n", SpanStyle::Normal, None),
            Event::Start(Tag::List(n)) => list.push(n),
            Event::Start(Tag::Item) => {
                let needs_nl = spans
                    .last()
                    .is_some_and(|s| !s.text.is_empty() && !s.text.ends_with('\n'));
                if needs_nl {
                    push_span(&mut spans, "\n", SpanStyle::Normal, None);
                }
                if list.len() > 1 {
                    push_span(
                        &mut spans,
                        &"  ".repeat((list.len() - 1).min(12)),
                        SpanStyle::Normal,
                        None,
                    );
                }
                if let Some(Some(i)) = list.last_mut() {
                    push_span(&mut spans, &format!("{i}. "), SpanStyle::Normal, None);
                    *i += 1;
                } else {
                    push_span(&mut spans, "• ", SpanStyle::Normal, None);
                }
            }
            Event::End(TagEnd::List(_)) => {
                list.pop();
                if list.is_empty() {
                    push_span(&mut spans, "\n", SpanStyle::Normal, None);
                }
            }
            Event::End(TagEnd::Paragraph) => {
                push_span(&mut spans, "\n\n", SpanStyle::Normal, None);
            }
            _ => {}
        }
    }
    if let Some(code) = code_block {
        let trimmed = code.trim_end_matches('\n');
        if !trimmed.is_empty() {
            blocks.push(DocBlock::CodeBlock {
                code: Arc::from(trimmed),
                lang: code_lang.take(),
            });
        }
    }
    if in_table {
        let headers = table_headers.take().unwrap_or_default();
        let rows = std::mem::take(&mut table_rows);
        if !headers.is_empty() || !rows.is_empty() {
            blocks.push(DocBlock::Table { headers, rows });
        }
    }
    flush_prose(&mut blocks, &mut spans);
    blocks
}

#[cfg(test)]
pub fn plain(text: &str) -> String {
    let mut out = String::new();
    for block in parse(text) {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        match block {
            DocBlock::Prose(spans) => {
                for s in spans {
                    out.push_str(&s.text);
                }
            }
            DocBlock::CodeBlock { code, .. } => out.push_str(&code),
            DocBlock::Table { headers, rows } => {
                let join_row = |row: &[Vec<StyledSpan>]| -> String {
                    row.iter()
                        .map(|cell| cell.iter().map(|s| s.text.as_str()).collect::<String>())
                        .collect::<Vec<_>>()
                        .join(" | ")
                };
                out.push_str(&join_row(&headers));
                for r in rows {
                    out.push('\n');
                    out.push_str(&join_row(&r));
                }
            }
        }
    }
    out.trim_end().to_owned()
}

#[test]
fn parses_links_code_bold_and_blocks() {
    assert_eq!(
        plain("See **[droppy](file:///home/test/droppy)** or `a_b`."),
        "See droppy or a_b."
    );
    let parsed = parse("Docs: [Example](https://example.com/docs)\n\n```rs\nfn hi() {}\n```");
    assert_eq!(parsed.len(), 2);
    assert!(
        matches!(&parsed[1], DocBlock::CodeBlock { code, .. } if code.as_ref() == "fn hi() {}")
    );
    if let DocBlock::Prose(spans) = &parsed[0] {
        assert!(
            spans.iter().any(|s| s.style == SpanStyle::Link
                && s.url.as_deref() == Some("https://example.com/docs"))
        );
    } else {
        panic!("expected prose");
    }
    assert_eq!(plain("Safe <b>text</b> here"), "Safe text here");
    assert_eq!(plain("- a\n  - b\n- c"), "• a\n  • b\n• c");
}

#[test]
fn multiline_and_code_links() {
    let blocks = parse("[one\ntwo](https://example.org) [\x60code\x60](https://example.com)");
    let DocBlock::Prose(spans) = &blocks[0] else {
        panic!()
    };
    assert_eq!(spans[0].text, "one two");
    assert_eq!(spans.last().unwrap().style, SpanStyle::Link);
}

#[test]
fn fenced_code_preserves_language_info() {
    let blocks = parse("```  rust  \nfn main() {}\n```");
    assert!(matches!(
        &blocks[0],
        DocBlock::CodeBlock { code, lang }
            if code.as_ref() == "fn main() {}" && lang.as_deref() == Some("rust")
    ));

    let blocks = parse("```rust title=demo\nlet x = 1;\n```");
    assert!(matches!(
        &blocks[0],
        DocBlock::CodeBlock { lang: Some(lang), .. }
            if lang.as_ref() == "rust title=demo"
    ));

    let blocks = parse("```\nplain\n```");
    assert!(matches!(&blocks[0], DocBlock::CodeBlock { lang: None, .. }));

    let blocks = parse("    indented\n");
    assert!(matches!(&blocks[0], DocBlock::CodeBlock { lang: None, .. }));
}

#[test]
fn headings_start_on_a_new_line_and_stay_bold() {
    assert_eq!(plain("- item\n# Heading"), "• item\n\nHeading");
    assert_eq!(
        plain("intro\n# Heading\n\nbody"),
        "intro\n\nHeading\n\nbody"
    );

    let blocks = parse("# Title\n\nbody");
    let DocBlock::Prose(spans) = &blocks[0] else {
        panic!()
    };
    assert!(
        spans
            .iter()
            .any(|s| s.text.contains("Title") && s.style == SpanStyle::Bold)
    );
    assert!(
        spans
            .iter()
            .any(|s| s.text.contains("body") && s.style == SpanStyle::Normal)
    );
}

#[test]
fn emphasis_is_tracked_and_parsed_without_markers() {
    let blocks = parse("before *italic* after **bold** done");
    let DocBlock::Prose(spans) = &blocks[0] else {
        panic!()
    };
    let joined: String = spans.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(joined, "before italic after bold done");
    assert!(
        spans
            .iter()
            .any(|s| s.text == "italic" && s.style == SpanStyle::Italic)
    );
    assert!(
        spans
            .iter()
            .any(|s| s.text == "bold" && s.style == SpanStyle::Bold)
    );
    assert!(
        spans
            .last()
            .is_some_and(|s| s.text.ends_with("done") && s.style == SpanStyle::Normal)
    );
    assert_eq!(plain("*a **b** c* _d_"), "a b c d");
}

#[test]
fn blockquote_emits_newline_when_preceding_span_lacks_one_and_preserves_nested() {
    assert_eq!(plain("- item\n> quote"), "• item\n› quote");
    assert_eq!(plain("> > nested"), "› › nested");
}

#[test]
fn table_cells_preserve_links_and_inline_styles() {
    let md = "| Name | Info |\n|---|---|\n| **Alice** | [Docs](https://example.com) *note* `x` |\n| Bob | [Bad](file:///etc/passwd) |";
    let blocks = parse(md);
    let DocBlock::Table { headers, rows } = &blocks[0] else {
        panic!("expected table");
    };
    assert_eq!(headers[0][0].text, "Name");
    assert_eq!(headers[1][0].text, "Info");
    assert_eq!(rows[0][0][0].text, "Alice");
    assert_eq!(rows[0][0][0].style, SpanStyle::Bold);
    assert!(rows[0][1].iter().any(|s| s.text == "Docs"
        && s.style == SpanStyle::Link
        && s.url.as_deref() == Some("https://example.com")));
    assert!(
        rows[0][1]
            .iter()
            .any(|s| s.text == "note" && s.style == SpanStyle::Italic)
    );
    assert!(
        rows[0][1]
            .iter()
            .any(|s| s.text == "x" && s.style == SpanStyle::Code)
    );
    assert!(rows[1][1].iter().all(|s| s.url.is_none()));
}

#[cfg(test)]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn parse_invariants_safe_links_and_merged_spans(
            input in prop::string::string_regex("[a-zA-Z0-9*_`\\[\\]()<>/:\n#.-]{0,160}").unwrap()
        ) {
            let blocks = parse(&input);
            for block in blocks {
                if let DocBlock::Prose(spans) = block {
                    for pair in spans.windows(2) {
                        let a = &pair[0];
                        let b = &pair[1];
                        prop_assert!(!a.text.is_empty() && !b.text.is_empty());
                        prop_assert!(
                            a.style != b.style || a.url.as_deref() != b.url.as_deref(),
                            "adjacent mergeable spans: {:?} {:?}",
                            a,
                            b
                        );
                    }
                    for span in spans {
                        prop_assert!(!span.text.is_empty());
                        if let Some(url) = span.url.as_deref() {
                            prop_assert!(
                                crate::clipboard::is_safe_url(url),
                                "unsafe link leaked: {url}"
                            );
                        }
                    }
                }
            }
        }
    }
}
