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
mod tests {
    use super::SUPPRESSED_BYLINE;
    use crate::fetch::extractor::{Extraction, extract_article};

    const QUOTE: &str = "The world as we have created it is a process of our thinking, and it cannot be changed without changing our thinking about every part of it.";
    const POST: &str = "This post walks through the release in detail, covering the new features, the fixed bugs, and the migration steps that every reader should follow before upgrading.";

    fn quote_list_html(head: &str, authors: &[&str]) -> String {
        quote_list_html_after(head, "", authors)
    }

    fn quote_list_html_after(head: &str, before_list: &str, authors: &[&str]) -> String {
        let quotes: String = authors
            .iter()
            .map(|author| {
                format!(
                    r#"<div class="quote" itemscope><span class="text" itemprop="text">{QUOTE}</span><span>by <small class="author" itemprop="author">{author}</small> <a href="/author">(about)</a></span></div>"#
                )
            })
            .collect();
        format!(
            r#"<html><head><title>Quotes</title>{head}</head><body>{before_list}<div class="container"><h1>Quotes</h1>{quotes}</div></body></html>"#
        )
    }

    fn blog_list_html(author: &str) -> String {
        let posts: String = (1..=3)
            .map(|n| {
                format!(
                    r#"<article class="post"><h2>Release {n}</h2><span class="author">{author}</span><p>{POST}</p><p>{POST}</p></article>"#
                )
            })
            .collect();
        format!(r#"<html><head><title>Blog</title></head><body><main>{posts}</main></body></html>"#)
    }

    fn article_with_related_cards_html() -> String {
        let cards: String = ["Ann Lee", "Bo Kim", "Cy Park"]
            .iter()
            .map(|author| {
                format!(
                    r#"<div class="card"><a href="/x">Related</a> <span class="author">{author}</span></div>"#
                )
            })
            .collect();
        format!(
            r#"<html><head><title>Post</title></head><body><article><h1>Release notes</h1><span class="author">By Jane Roe</span><p>{POST}</p><p>{POST}</p><p>{POST}</p></article><aside class="sidebar related">{cards}</aside></body></html>"#
        )
    }

    #[test]
    fn per_item_authors_with_different_names_stay_in_the_body_and_leave_no_byline() {
        let authors = ["Albert Einstein", "J.K. Rowling", "Jane Austen"];
        let result = extract_article(&quote_list_html("", &authors), "https://example.com", false);

        assert_eq!(result.extraction, Extraction::Readability);
        assert_eq!(result.byline, None);
        for author in authors {
            assert!(
                result.content_html.contains(author),
                "{author} missing from {}",
                result.content_html
            );
        }
    }

    #[test]
    fn injected_author_placeholder_appears_in_neither_byline_nor_body() {
        let html = quote_list_html("", &["Albert Einstein", "J.K. Rowling", "Jane Austen"]);
        let result = extract_article(&html, "https://example.com", false);

        assert_eq!(result.byline, None);
        assert!(
            !result.content_html.contains(SUPPRESSED_BYLINE),
            "{}",
            result.content_html
        );
    }

    #[test]
    fn article_byline_survives_when_same_class_repeats_only_outside_the_extracted_body() {
        let result = extract_article(
            &article_with_related_cards_html(),
            "https://example.com",
            false,
        );

        assert_eq!(result.byline.as_deref(), Some("By Jane Roe"));
        assert!(
            !result.content_html.contains("Ann Lee"),
            "{}",
            result.content_html
        );
    }

    #[test]
    fn byline_survives_when_every_repeated_author_field_names_the_same_person() {
        let result = extract_article(&blog_list_html("Matt"), "https://example.com", false);

        assert_eq!(result.byline.as_deref(), Some("Matt"));
        assert!(
            result
                .content_html
                .contains(r#"<span class="author">Matt</span>"#),
            "{}",
            result.content_html
        );
    }

    #[test]
    fn meta_author_stays_the_byline_on_a_page_with_per_item_authors() {
        let html = quote_list_html(
            r#"<meta name="author" content="Site Editor">"#,
            &["Albert Einstein", "J.K. Rowling", "Jane Austen"],
        );
        let result = extract_article(&html, "https://example.com", false);

        assert_eq!(result.byline.as_deref(), Some("Site Editor"));
    }

    #[test]
    fn metadata_author_matching_the_first_item_author_stays_the_byline() {
        for meta in [
            r#"<meta property="article:author" content="Albert Einstein">"#,
            r#"<meta name="parsely-author" content="Albert Einstein">"#,
            r#"<meta name="author" content="Albert Einstein">"#,
        ] {
            let html = quote_list_html(meta, &["Albert Einstein", "J.K. Rowling", "Jane Austen"]);
            let result = extract_article(&html, "https://example.com", false);

            assert_eq!(result.byline.as_deref(), Some("Albert Einstein"), "{meta}");
        }
    }

    fn list_html(item_author: impl Fn(&str) -> String, authors: &[&str]) -> String {
        let items: String = authors
            .iter()
            .map(|author| {
                format!(
                    r#"<div class="quote"><span class="text">{QUOTE}</span><span>by {}</span></div>"#,
                    item_author(author)
                )
            })
            .collect();
        format!(
            r#"<html><head><title>Quotes</title></head><body><div class="container"><h1>Quotes</h1>{items}</div></body></html>"#
        )
    }

    #[test]
    fn per_item_author_names_marked_with_itemprop_name_stay_in_the_body_and_leave_no_byline() {
        let authors = ["Albert Einstein", "J.K. Rowling", "Jane Austen"];
        let html = list_html(
            |author| {
                format!(
                    r#"<span class="author" itemprop="author">Written by <span itemprop="name">{author}</span></span>"#
                )
            },
            &authors,
        );
        let result = extract_article(&html, "https://example.com", false);

        assert_eq!(result.byline, None);
        for author in authors {
            assert!(
                result.content_html.contains(author),
                "{author} missing from {}",
                result.content_html
            );
        }
    }

    #[test]
    fn per_item_authors_marked_only_with_rel_author_keep_the_first_as_byline() {
        let html = list_html(
            |author| format!(r#"<a rel="author" href="/author">{author}</a>"#),
            &["Albert Einstein", "J.K. Rowling", "Jane Austen"],
        );
        let result = extract_article(&html, "https://example.com", false);

        assert_eq!(result.byline.as_deref(), Some("Albert Einstein"));
    }

    #[test]
    fn per_item_authors_after_nested_site_header_leave_no_byline() {
        let authors = ["Albert Einstein", "J.K. Rowling", "Jane Austen"];
        let html = quote_list_html_after(
            "",
            r#"<header><nav><a href="/">Home</a></nav></header>"#,
            &authors,
        );
        let result = extract_article(&html, "https://example.com", false);

        assert_eq!(result.byline, None);
        for author in authors {
            assert!(
                result.content_html.contains(author),
                "{author} missing from {}",
                result.content_html
            );
        }
    }
}
