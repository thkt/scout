mod table;
#[cfg(test)]
mod tests;
pub(super) mod xhtml;

use dom_query::{Document, NodeData, NodeRef};
use html5ever::tendril::TendrilSink;
use html5ever::{ParseOpts, QualName, parse_document};
use std::fmt::Write;
use std::iter::repeat_n;

use crate::markdown::{
    backtick_runs, escape_md_inline, fence_delimiter, starts_character_reference,
};

pub(super) fn parse(source: &str) -> Document {
    let source = xhtml::close_self_closed_raw_text_tags(source);
    parse_document(Document::default(), ParseOpts::default()).one(&*source)
}

pub(super) fn markdown(document: &Document) -> String {
    children(document.root(), false)
        .trim_matches('\n')
        .trim_end_matches([' ', '\t', '\r'])
        .to_owned()
}

pub(super) fn document_title(document: &Document) -> Option<String> {
    let title = document
        .root()
        .descendants_it()
        .find(|node| {
            node.qual_name_ref().is_some_and(|name| {
                &*name.local == "title" && &*name.ns == "http://www.w3.org/1999/xhtml"
            })
        })?
        .text();
    let title = title.trim();
    (!title.is_empty()).then(|| title.to_owned())
}

fn suppressed(name: &QualName) -> bool {
    xhtml::RAW_TEXT_TAGS.contains(&name.local.as_ref())
        || (&*name.local == "desc" && &*name.ns == "http://www.w3.org/2000/svg")
}

fn children(node: NodeRef<'_>, preformatted: bool) -> String {
    let mut out = String::new();
    for child in node.children_it(false) {
        let addition = if child.is_text() {
            let text = child.text();
            if preformatted {
                out.push_str(&text);
                continue;
            }
            escape_text(&text)
        } else {
            render_element(child, preformatted)
        };
        let leading = addition.len() - addition.trim_start_matches('\n').len();
        let end = out.trim_end_matches('\n').len() + 2usize.saturating_sub(leading);
        out.truncate(end);
        let mut addition = &addition[leading.saturating_sub(2)..];
        if out.is_empty() || out.ends_with([' ', '\n']) {
            addition = addition.trim_start_matches(' ');
        }
        out.push_str(addition);
    }
    out
}

fn render_element(node: NodeRef<'_>, preformatted: bool) -> String {
    let Some(name) = node.qual_name_ref().filter(|name| !suppressed(name)) else {
        return String::new();
    };
    let name = name.local.as_ref();
    match name {
        "pre" => render_pre(node),
        "span" => render_span(node, preformatted),
        "table" => table::render(node),
        "code" => inline_code(&children(node, true).replace('\n', " "), true),
        "a" => render_link(node, preformatted),
        "img" => {
            let Some(src) = node.attr("src") else {
                return String::new();
            };
            let alt = node.attr("alt").map_or_default(|alt| escape_text(&alt));
            format!("![{alt}]({})", link_target(&src, Some(node)))
        }
        "ul" | "ol" => render_list(node),
        "blockquote" => {
            let content = children(node, preformatted);
            block_parts(trim(&content).lines().map(|line| format!("> {line}")), "\n")
        }
        "br" => "  \n".into(),
        "hr" => block("* * *"),
        "strong" | "b" => emphasis(node, "**", preformatted),
        "em" | "i" => emphasis(node, "*", preformatted),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = usize::from(name.as_bytes()[1] - b'0');
            block(&format!(
                "{} {}",
                "#".repeat(level),
                trim(&children(node, preformatted))
            ))
        }
        "p" | "div" | "section" | "article" | "main" | "header" | "footer" | "aside"
        | "address" | "figure" | "figcaption" | "dl" | "dt" | "dd" | "details" | "summary" => {
            block(trim(&children(node, preformatted)))
        }
        _ => children(node, preformatted),
    }
}

const MARKDOWN_OPENERS_UNSAFE_IN_RAW_MATH: [char; 6] = ['\n', '\r', '[', ']', '<', '`'];

fn render_span(node: NodeRef<'_>, preformatted: bool) -> String {
    if node
        .ancestors_it(None)
        .any(|ancestor| ancestor.has_name("pre"))
    {
        return children(node, preformatted);
    }
    let mut parts = node.children_it(false);
    if let Some(element) = node.element_ref()
        && let [class] = element.attrs.as_slice()
        && &*class.name.local == "class"
        && let (Some(child), None) = (parts.next(), parts.next())
        && child.is_text()
    {
        let delimiter = match class.value.as_ref() {
            "math math-inline" => Some("$"),
            "math math-display" => Some("$$"),
            _ => None,
        };
        let text = child.text();
        if let Some(delimiter) = delimiter
            && !text.contains(MARKDOWN_OPENERS_UNSAFE_IN_RAW_MATH)
        {
            return format!("{delimiter}{text}{delimiter}");
        }
    }
    let content = children(node, preformatted);
    if preformatted {
        content
    } else {
        content.trim_matches('\n').to_owned()
    }
}

fn emphasis(node: NodeRef<'_>, marker: &str, preformatted: bool) -> String {
    let content = children(node, preformatted);
    let inner = trim(&content);
    if inner.is_empty() {
        return content;
    }
    let range = content
        .substr_range(inner)
        .expect("trim returns a subslice");
    let mut content = content;
    content.insert_str(range.end, marker);
    content.insert_str(range.start, marker);
    content
}

fn raw_text(node: NodeRef<'_>) -> String {
    fn write(node: NodeRef<'_>, out: &mut String) {
        node.query(|tree_node| match &tree_node.data {
            NodeData::Text { contents } => out.push_str(contents),
            NodeData::Element(e) if suppressed(&e.name) => {}
            NodeData::Element(e) if &*e.name.local == "br" => out.push('\n'),
            _ => node.children_it(false).for_each(|child| write(child, out)),
        });
    }
    let mut out = String::new();
    write(node, &mut out);
    out
}

fn render_pre(node: NodeRef<'_>) -> String {
    if node
        .ancestors_it(None)
        .any(|ancestor| ancestor.has_name("td") || ancestor.has_name("th"))
    {
        return inline_code(raw_text(node).trim_matches('\n'), false);
    }
    if !node.children_it(false).any(|child| child.has_name("code")) {
        return block(&fenced(children(node, true).trim_matches('\n'), ""));
    }
    let parts = node.children_it(false).map(|child| {
        if child.has_name("code") {
            let classes = child.attr("class").or_else(|| node.attr("class"));
            let language = classes.as_deref().and_then(|classes| {
                classes
                    .split(' ')
                    .find_map(|class| class.strip_prefix("language-"))
            });
            fenced(
                children(child, true).trim_suffix('\n'),
                language.unwrap_or_default(),
            )
        } else {
            escape_text(raw_text(child).trim_ascii())
        }
    });
    block_parts(parts, "\n\n")
}

fn fenced(content: &str, language: &str) -> String {
    let fence = fence_delimiter([content]);
    format!("{fence}{language}\n{content}\n{fence}")
}

fn inline_code(content: &str, ordinary_inline: bool) -> String {
    let runs = backtick_runs(content);
    let edge_backtick = content.starts_with('`') || content.ends_with('`');
    let length = if ordinary_inline && !edge_backtick {
        let mut widths: Vec<_> = runs.collect();
        widths.sort_unstable();
        widths
            .into_iter()
            .fold(1, |next, w| next + usize::from(w == next))
    } else {
        runs.max().unwrap_or(0) + 1
    };
    let delimiter = "`".repeat(length);
    let boundary_spaces = ordinary_inline
        && content.starts_with(' ')
        && content.ends_with(' ')
        && !content.trim_matches(' ').is_empty();
    if edge_backtick || boundary_spaces {
        format!("{delimiter} {content} {delimiter}")
    } else {
        format!("{delimiter}{content}{delimiter}")
    }
}

fn render_link(node: NodeRef<'_>, preformatted: bool) -> String {
    let content = children(node, preformatted);
    let Some(href) = node.attr("href") else {
        return content;
    };
    let label = trim(&content);
    let empty = label.is_empty();
    if empty && (href.is_empty() || href.starts_with('#')) {
        return String::new();
    }
    let trailing = &content[content.trim_end_matches([' ', '\n', '\t', '\r']).len()..];
    if let Some(href) = non_http_scheme_href(&href) {
        return if empty {
            String::new()
        } else {
            let inert = href
                .replace('<', "%3C")
                .replace('>', "%3E")
                .replace('`', "%60");
            format!("{label} ({}){trailing}", escape_md_inline(&inert))
        };
    }
    let target = link_target(&href, empty.then_some(node));
    format!("[{label}]({target}){trailing}")
}

fn non_http_scheme_href(href: &str) -> Option<String> {
    let (prefix, _) = href.split_once(':')?;
    let visible = |c: &char| !c.is_ascii_control() && *c != ' ';
    let scheme = prefix
        .chars()
        .filter(visible)
        .map(|c| c.to_ascii_lowercase());
    let mut name = scheme.clone();
    let named = name.next()?.is_ascii_lowercase()
        && name.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    let http = scheme.clone().eq("http".chars()) || scheme.eq("https".chars());
    (named && !http).then(|| href.chars().filter(visible).collect())
}

fn link_target(value: &str, titled: Option<NodeRef<'_>>) -> String {
    let mut target = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' | '&' | '(' | ')' => {
                target.push('\\');
                target.push(ch);
            }
            '<' => target.push_str("%3C"),
            '>' => target.push_str("%3E"),
            '\n' | '\r' => {}
            _ => target.push(ch),
        }
    }
    if target.contains(' ') {
        target.insert(0, '<');
        target.push('>');
    }
    if let Some(title) = titled.and_then(|node| node.attr("title")) {
        let escaped = title
            .split(['\n', '\r'])
            .map(trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .replace('\\', "\\\\")
            .replace('&', "\\&")
            .replace('"', "\\\"");
        let _ = write!(target, " \"{escaped}\"");
    }
    target
}

fn render_list(node: NodeRef<'_>) -> String {
    let ordered = node.has_name("ol");
    let start = node
        .attr("start")
        .and_then(|start| start.parse::<usize>().ok())
        .unwrap_or(1);
    let mut out = String::new();
    let items = node.children_it(false).filter(|child| child.has_name("li"));
    for (offset, child) in items.enumerate() {
        let before = out.len();
        if ordered {
            let _ = write!(out, "{}.  ", start.saturating_add(offset));
        } else {
            out.push_str("*   ");
        }
        let indent = out.len() - before;
        let content = children(child, false);
        let loose = content.ends_with("\n\n");
        let content = trim(&content);
        for (line_index, line) in content.lines().enumerate() {
            if line_index > 0 {
                out.push('\n');
                if !line.is_empty() {
                    out.extend(repeat_n(' ', indent));
                }
            }
            out.push_str(line.trim_end_matches([' ', '\t', '\r']));
        }
        out.push('\n');
        if loose {
            out.push('\n');
        }
    }
    if node.parent().is_some_and(|parent| parent.has_name("li")) {
        format!("\n{}\n", out.trim_end_matches('\n'))
    } else {
        block(out.trim_end_matches('\n'))
    }
}

fn trim(value: &str) -> &str {
    value.trim_matches([' ', '\n', '\r', '\t'])
}
fn block(value: &str) -> String {
    block_parts([value].into_iter(), "")
}

fn block_parts(parts: impl Iterator<Item = impl AsRef<str>>, separator: &str) -> String {
    let mut out = String::new();
    for part in parts.filter(|p| !p.as_ref().is_empty()) {
        out.push_str(if out.is_empty() { "\n\n" } else { separator });
        out.push_str(part.as_ref());
    }
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out
}

fn escape_text(text: &str) -> String {
    let mut out = String::new();
    let body = text.trim_ascii_start();
    let indent = text.len() - body.len();
    let starts_with_space = |suffix: &str| {
        suffix
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_whitespace)
    };
    let leading = match body.chars().next() {
        Some('=' | '~' | '>') => true,
        Some('-' | '+') => starts_with_space(&body[1..]),
        Some('#') => starts_with_space(body.trim_start_matches('#')),
        _ => false,
    };
    let ordered = indent + body.bytes().take_while(u8::is_ascii_digit).count();
    for (offset, ch) in text.char_indices() {
        if ch.is_ascii_whitespace() {
            if !out.ends_with(' ') {
                out.push(' ');
            }
            continue;
        }
        if leading && offset == indent {
            out.push('\\');
        }
        let html = ch == '<'
            && text[offset + 1..]
                .chars()
                .next()
                .is_some_and(|next| next.is_ascii_alphabetic() || matches!(next, '/' | '!' | '?'));
        if (ch == '&' && starts_character_reference(&text[offset + 1..]))
            || matches!(ch, '\\' | '*' | '_' | '`' | '[' | ']')
            || html
            || (ordered > indent
                && offset == ordered
                && ch == '.'
                && starts_with_space(&text[offset + 1..]))
        {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}
