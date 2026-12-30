//! A document of a project, made ready to read: Markdown turned into the
//! page's HTML, with a name on every heading and the list of them.

use super::esc;
use pulldown_cmark::{CodeBlockKind, CowStr, Event, LinkType, Options, Parser, Tag, TagEnd};

pub(super) struct Heading {
    pub level: u8,
    pub id: String,
    pub text: String,
}

pub(super) struct Document {
    pub html: String,
    /// The first title of the document, when it has one.
    pub title: Option<String>,
    pub headings: Vec<Heading>,
    pub words: usize,
}

/// Where a link or an image of a document leads on the site.
pub(super) enum Target {
    /// An address of the site or of the web, used as it is.
    To(String),
    /// Nowhere the site can lead: the text stays, without its link.
    Nowhere,
}

/// A name for a heading, from its text: `Getting started` gives `getting-started`.
fn name(text: &str, taken: &mut Vec<String>) -> String {
    let mut name = String::new();
    for c in text.trim().chars() {
        if c.is_alphanumeric() {
            name.extend(c.to_lowercase());
        } else if (c.is_whitespace() || c == '-' || c == '_') && !name.ends_with('-') {
            name.push('-');
        }
    }
    let name = name.trim_matches('-').to_string();
    let base = if name.is_empty() { "section".to_string() } else { name };
    let mut unique = base.clone();
    let mut turn = 1;
    while taken.contains(&unique) {
        turn += 1;
        unique = format!("{base}-{turn}");
    }
    taken.push(unique.clone());
    unique
}

/// A text file, shown as it is.
pub(super) fn plain(text: &str) -> Document {
    Document { html: format!("<pre class=\"plain\">{}</pre>", esc(text)), title: None, headings: Vec::new(), words: text.split_whitespace().count() }
}

/// Markdown as the page shows it. HTML written in the document is shown as
/// text, never made part of the page; `link` and `image` say where each
/// address of the document leads.
pub(super) fn markdown(text: &str, link: &dyn Fn(&str) -> Target, image: &dyn Fn(&str) -> Target) -> Document {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_FOOTNOTES;
    let mut events: Vec<Event> = Parser::new_ext(text, options).collect();
    // Headings first: each needs a name before it is written.
    let (mut headings, mut taken, mut words) = (Vec::new(), Vec::new(), 0);
    let mut open: Option<(usize, u8, String)> = None;
    for index in 0..events.len() {
        match &events[index] {
            Event::Start(Tag::Heading { level, .. }) => open = Some((index, *level as u8, String::new())),
            Event::End(TagEnd::Heading(_)) => {
                if let Some((start, level, text)) = open.take() {
                    let id = name(&text, &mut taken);
                    if let Event::Start(Tag::Heading { id: slot, .. }) = &mut events[start] {
                        *slot = Some(CowStr::from(id.clone()));
                    }
                    headings.push(Heading { level, id, text: text.trim().to_string() });
                }
            }
            Event::Text(part) | Event::Code(part) => {
                words += part.split_whitespace().count();
                if let Some((_, _, text)) = &mut open {
                    text.push_str(part);
                }
            }
            _ => {}
        }
    }
    let mut ready: Vec<Event> = Vec::with_capacity(events.len() + headings.len());
    // For each link or image still open, whether it is kept: one may hold the other.
    let (mut named, mut kept) = (headings.iter(), Vec::new());
    for event in events {
        match event {
            // HTML written in a document is text on the page, not part of the site.
            Event::Html(html) | Event::InlineHtml(html) => ready.push(Event::Text(html)),
            Event::Start(Tag::HtmlBlock) => ready.push(Event::Html("<pre class=\"raw\"><code>".into())),
            Event::End(TagEnd::HtmlBlock) => ready.push(Event::Html("</code></pre>".into())),
            Event::End(TagEnd::Heading(level)) => {
                if let Some(heading) = named.next() {
                    ready.push(Event::Html(format!("<a class=\"anchor\" href=\"#{}\" aria-hidden=\"true\" tabindex=\"-1\">#</a>", esc(&heading.id)).into()));
                }
                ready.push(Event::End(TagEnd::Heading(level)));
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let language = match &kind {
                    CodeBlockKind::Fenced(info) => info.split([' ', ',']).next().unwrap_or("").to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                let badge = if language.is_empty() { String::new() } else { format!("<span class=\"code-language\">{}</span>", esc(&language)) };
                ready.push(Event::Html(format!("<div class=\"code\">{badge}").into()));
                ready.push(Event::Start(Tag::CodeBlock(kind)));
            }
            Event::End(TagEnd::CodeBlock) => {
                ready.push(Event::End(TagEnd::CodeBlock));
                ready.push(Event::Html("</div>".into()));
            }
            Event::Start(Tag::Table(columns)) => {
                ready.push(Event::Html("<div class=\"table-wrap\">".into()));
                ready.push(Event::Start(Tag::Table(columns)));
            }
            Event::End(TagEnd::Table) => {
                ready.push(Event::End(TagEnd::Table));
                ready.push(Event::Html("</div>".into()));
            }
            Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
                // An address of electronic mail written between angle brackets is one to write to.
                let target = if link_type == LinkType::Email { Target::To(dest_url.to_string()) } else { link(&dest_url) };
                kept.push(matches!(target, Target::To(_)));
                if let Target::To(address) = target {
                    ready.push(Event::Start(Tag::Link { link_type, dest_url: address.into(), title, id }));
                }
            }
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                let target = image(&dest_url);
                kept.push(matches!(target, Target::To(_)));
                if let Target::To(address) = target {
                    ready.push(Event::Start(Tag::Image { link_type, dest_url: address.into(), title, id }));
                }
            }
            Event::End(end @ (TagEnd::Link | TagEnd::Image)) => {
                if kept.pop().unwrap_or(true) {
                    ready.push(Event::End(end));
                }
            }
            other => ready.push(other),
        }
    }
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, ready.into_iter());
    let title = headings.iter().find(|h| h.level == 1).map(|h| h.text.clone());
    Document { html, title, headings, words }
}

/// The headings worth a table of contents: the title of the document is
/// left out, and two levels are kept below it.
pub(super) fn contents(headings: &[Heading]) -> Vec<&Heading> {
    let alone = headings.iter().filter(|h| h.level == 1).count() == 1;
    let kept: Vec<&Heading> = headings.iter().filter(|h| !(alone && h.level == 1)).collect();
    let Some(top) = kept.iter().map(|h| h.level).min() else {
        return Vec::new();
    };
    kept.into_iter().filter(|h| h.level <= top + 1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_keeps_its_html_as_text_and_names_its_headings() {
        let text = "# Guide\n\n<script>alert(1)</script>\n\nSee <b onclick=\"x()\">this</b> and [there](javascript:alert(1)) and [here](other.md#part), or write to <someone@example.org>.\n\n## First part\n\n## First part\n\n```rust\nfn main() {}\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        let link = |address: &str| if address.starts_with("other.md") { Target::To("/doc?file=other.md#part".into()) } else { Target::Nowhere };
        let document = markdown(text, &link, &|_| Target::Nowhere);
        assert_eq!(document.title.as_deref(), Some("Guide"));
        assert!(!document.html.contains("<script") && document.html.contains("&lt;script&gt;alert(1)"), "{}", document.html);
        assert!(!document.html.contains("<b ") && !document.html.contains("javascript:"), "{}", document.html);
        assert!(document.html.contains("href=\"/doc?file=other.md#part\"") && document.html.contains("and there and"), "{}", document.html);
        assert!(document.html.contains("href=\"mailto:someone@example.org\""), "{}", document.html);
        let ids: Vec<&str> = document.headings.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["guide", "first-part", "first-part-2"]);
        assert!(document.html.contains("<h2 id=\"first-part-2\">"), "{}", document.html);
        assert!(document.html.contains("<div class=\"code\"><span class=\"code-language\">rust</span>") && document.html.contains("<div class=\"table-wrap\"><table>"), "{}", document.html);
        // The title stands above the contents, it is not one of them.
        assert_eq!(contents(&document.headings).len(), 2);
    }
}
