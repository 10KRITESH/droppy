// Structured Markdown parser yielding styled prose spans and fenced code blocks.
// Raw HTML tags and file:// targets are stripped; http(s):// links stay clickable.
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanStyle {
    Normal,
    Bold,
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
    CodeBlock { code: Arc<str> },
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
    let mut heading_depth = 0usize;
    let mut active_link: Option<Arc<str>> = None;
    let mut code_block: Option<String> = None;

    let mut cell = 0;
    for event in Parser::new_ext(text, pulldown_cmark::Options::ENABLE_TABLES) {
        if let Some(ref mut code) = code_block {
            match event {
                Event::Text(s) => code.push_str(&s),
                Event::End(TagEnd::CodeBlock) => {
                    let trimmed = code.trim_end_matches('\n');
                    if !trimmed.is_empty() {
                        blocks.push(DocBlock::CodeBlock {
                            code: Arc::from(trimmed),
                        });
                    }
                    code_block = None;
                }
                _ => {}
            }
            continue;
        }

        match event {
            Event::Start(Tag::CodeBlock(_)) => {
                flush_prose(&mut blocks, &mut spans);
                code_block = Some(String::new());
            }
            Event::Start(Tag::Strong | Tag::Emphasis) => strong_depth += 1,
            Event::End(TagEnd::Strong | TagEnd::Emphasis) => {
                strong_depth = strong_depth.saturating_sub(1)
            }
            Event::Start(Tag::Heading { .. }) => heading_depth += 1,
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
            Event::Text(s) => {
                let (style, url) = if let Some(ref u) = active_link {
                    (SpanStyle::Link, Some(u))
                } else if strong_depth > 0 || heading_depth > 0 {
                    (SpanStyle::Bold, None)
                } else {
                    (SpanStyle::Normal, None)
                };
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
            Event::SoftBreak => push_span(
                &mut spans,
                " ",
                if active_link.is_some() {
                    SpanStyle::Link
                } else if strong_depth + heading_depth > 0 {
                    SpanStyle::Bold
                } else {
                    SpanStyle::Normal
                },
                active_link.as_ref(),
            ),
            Event::Start(Tag::TableCell) => {
                if cell > 0 {
                    push_span(&mut spans, " | ", SpanStyle::Normal, None);
                }
                cell += 1;
            }
            Event::End(TagEnd::TableRow | TagEnd::TableHead) => {
                cell = 0;
                push_span(&mut spans, "\n", SpanStyle::Normal, None);
            }
            Event::Start(Tag::BlockQuote(_)) => {
                push_span(&mut spans, "› ", SpanStyle::Normal, None)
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
            });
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
            DocBlock::CodeBlock { code } => out.push_str(&code),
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
    assert!(matches!(&parsed[1], DocBlock::CodeBlock { code } if code.as_ref() == "fn hi() {}"));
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
