// Render model prose without the Markdown syntax or hidden file:// targets.
// Prompt text, literal code and error details remain untouched.
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
pub fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut list = Vec::new();
    for event in Parser::new(text) {
        match event {
            Event::Text(s) | Event::Code(s) | Event::InlineHtml(s) | Event::Html(s) => {
                out.push_str(&s)
            }
            Event::SoftBreak => out.push(' '),
            Event::HardBreak | Event::Rule => out.push('\n'),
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
                out.push('\n');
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
        plain("See **[island](file:///home/test/island)** or `a_b`."),
        "See island or a_b."
    );
}
