// Render model prose without Markdown syntax, raw HTML tags, or file:// targets.
// Prompt text, literal code and error details remain untouched.
use pulldown_cmark::{Event, Parser, Tag, TagEnd};

fn keep_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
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

pub fn plain(text: &str) -> String {
    if is_plain_fast(text) {
        return text.trim_end().to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut list = Vec::new();
    let mut link: Option<(String, usize)> = None;
    for event in Parser::new(text) {
        match event {
            Event::Text(s) | Event::Code(s) => out.push_str(&s),
            Event::InlineHtml(_) | Event::Html(_) => {}
            Event::SoftBreak => out.push(' '),
            Event::HardBreak | Event::Rule => out.push('\n'),
            Event::Start(Tag::Link { dest_url, .. }) => {
                if keep_url(&dest_url) {
                    link = Some((dest_url.to_string(), out.len()));
                }
            }
            Event::End(TagEnd::Link) => {
                if let Some((url, start)) = link.take() {
                    let label = out[start..].trim();
                    if !label.is_empty() && label != url && !label.contains(&url) {
                        out.push_str(" (");
                        out.push_str(&url);
                        out.push(')');
                    }
                }
            }
            Event::Start(Tag::List(n)) => list.push(n),
            Event::Start(Tag::Item) => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n')
                }
                if let Some(Some(i)) = list.last_mut() {
                    out.push_str(&format!("{i}. "));
                    *i += 1
                } else {
                    out.push_str("• ")
                }
            }
            Event::End(TagEnd::List(_)) => {
                list.pop();
                if list.is_empty() {
                    out.push('\n');
                }
            }
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::CodeBlock) => {
                out.push_str("\n\n")
            }
            _ => {}
        }
    }
    out.trim_end().to_string()
}
#[test]
fn links_and_code() {
    assert_eq!(
        plain("See **[handy](file:///home/test/handy)** or `a_b`."),
        "See handy or a_b."
    );
    assert_eq!(
        plain("Docs: [Example](https://example.com/docs)"),
        "Docs: Example (https://example.com/docs)"
    );
    assert_eq!(plain("Safe <b>text</b> here"), "Safe text here");
    assert_eq!(plain("- a\n  - b\n- c"), "• a\n• b\n• c");
}
