use std::iter::successors;

use dom_query::{Document, NodeRef, Selection};
use dom_smoothie::Article;

use super::{parse_readability, readability};

const SUPPRESSED_BYLINE: &str = "scout-suppressed-byline";
const BYLINE_SELECTOR: &str = r#"[rel="author"],[itemprop*="author"]"#;
const BYLINE_MARKERS: [&str; 5] = ["byline", "author", "dateline", "writtenby", "p-author"];

pub(super) fn reparse_if_byline_is_a_list_item_author(
    html: &str,
    url: &str,
    article: Article,
) -> Article {
    let Some(byline) = article.byline.as_deref() else {
        return article;
    };
    if byline_comes_from_metadata(html, url) {
        return article;
    }
    let document = Document::from(html);
    let Some(candidate) = first_byline_candidate(&document) else {
        return article;
    };
    if candidate_byline_text(&candidate) != byline
        || !body_repeats_candidate_with_other_text(&article.content, &candidate)
    {
        return article;
    }
    document
        .head()
        .expect("html5ever always creates a head element")
        .prepend_html(format!(
            r#"<meta name="author" content="{SUPPRESSED_BYLINE}">"#
        ));
    let mut reparsed = parse_readability(document, url)
        .expect("adding one meta element to a document that parsed once keeps it parseable");
    reparsed.byline = reparsed
        .byline
        .filter(|reparsed_byline| reparsed_byline != SUPPRESSED_BYLINE);
    reparsed
}

fn byline_comes_from_metadata(html: &str, url: &str) -> bool {
    let reader = readability(Document::from(html), url)
        .expect("the first extraction already accepted this url");
    reader
        .get_article_metadata(reader.parse_json_ld())
        .byline
        .is_some()
}

fn first_byline_candidate(document: &Document) -> Option<NodeRef<'_>> {
    let body = document
        .body()
        .expect("html5ever always creates a body element");
    successors(next_in_document_order(&body), next_in_document_order).find(is_byline_candidate)
}

fn next_in_document_order<'a>(node: &NodeRef<'a>) -> Option<NodeRef<'a>> {
    if let Some(child) = node.first_element_child() {
        return Some(child);
    }
    let mut current = *node;
    loop {
        if let Some(sibling) = current.next_element_sibling() {
            return Some(sibling);
        }
        current = current.parent()?;
    }
}

fn is_byline_candidate(node: &NodeRef) -> bool {
    let marked = node.is(BYLINE_SELECTOR) || {
        let class_and_id = [node.attr("class"), node.attr("id")]
            .into_iter()
            .flatten()
            .map(|value| value.to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join(" ");
        BYLINE_MARKERS
            .iter()
            .any(|marker| class_and_id.contains(marker))
    };
    marked && (1..100).contains(&node.text().trim().chars().count())
}

fn candidate_byline_text(candidate: &NodeRef) -> String {
    let name = Selection::from(*candidate).select_single("[itemprop=name]");
    let text = match name.nodes().first() {
        Some(name) => name.text(),
        None => candidate.text(),
    };
    normalize_spaces(&text)
}

fn body_repeats_candidate_with_other_text(content_html: &str, candidate: &NodeRef) -> bool {
    let Some(class) = candidate.attr("class").filter(|class| !class.is_empty()) else {
        return false;
    };
    let candidate_text = normalize_spaces(&candidate.text());
    let content = Document::from(content_html);
    content.root().descendants_it().any(|node| {
        node.attr("class").as_deref() == Some(&*class)
            && node.node_name() == candidate.node_name()
            && normalize_spaces(&node.text()) != candidate_text
    })
}

fn normalize_spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests;
