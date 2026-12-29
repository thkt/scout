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

    assert_eq!(result.extraction, Extraction::Document);
    assert_eq!(result.byline, None);
    for author in authors {
        assert!(
            result.content_html().contains(author),
            "{author} missing from {}",
            result.content_html()
        );
    }
}

#[test]
fn article_signature_excludes_authors_from_external_cards() {
    let result = extract_article(
        &article_with_related_cards_html(),
        "https://example.com",
        false,
    );

    assert_eq!(result.byline.as_deref(), Some("By Jane Roe"));
    assert!(
        !result.content_html().contains("Ann Lee") && result.content_html().contains("By Jane Roe"),
        "{}",
        result.content_html()
    );
}

#[test]
fn identical_post_signatures_stay_with_each_post() {
    let result = extract_article(&blog_list_html("Matt"), "https://example.com", false);

    assert_eq!(result.byline, None);
    assert_eq!(result.content_html().matches("Matt").count(), 3);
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
            result.content_html().contains(author),
            "{author} missing from {}",
            result.content_html()
        );
    }
}

#[test]
fn rel_author_signatures_stay_with_each_item() {
    let html = list_html(
        |author| format!(r#"<a rel="author" href="/author">{author}</a>"#),
        &["Albert Einstein", "J.K. Rowling", "Jane Austen"],
    );
    let result = extract_article(&html, "https://example.com", false);

    assert_eq!(result.byline, None);
    for name in ["Albert Einstein", "J.K. Rowling", "Jane Austen"] {
        assert!(result.content_html().contains(name));
    }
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
            result.content_html().contains(author),
            "{author} missing from {}",
            result.content_html()
        );
    }
}

#[test]
fn navigation_labels_are_not_page_authors() {
    for label in ["Authorization (EN)", "Menu entry"] {
        let html = format!(
            r#"<nav><a id="docs-authorization" href="/auth">{label}</a></nav><article><p>{POST}</p><p>{POST}</p></article>"#
        );
        let result = extract_article(&html, "https://example.com", false);
        assert_eq!(result.extraction, Extraction::Document);
        assert_eq!(result.byline, None);
    }
}

#[test]
fn authorization_heading_is_not_removed_from_the_article() {
    let html = format!(
        r#"<article><h2 id="authorization">Permissions</h2><p>{POST}</p><p>{POST}</p></article>"#
    );
    let result = extract_article(&html, "https://example.com", false);
    assert!(result.content_html().contains("Permissions"));
    assert_eq!(result.byline, None);
}

#[test]
fn article_metadata_belongs_to_the_requested_url() {
    let html = format!(
        r#"<head><title>Current article</title><script type="application/ld+json">
    [{{"@type":"Article","url":"/other","headline":"Wrong article","author":{{"name":"Other"}},"datePublished":"1999-01-01"}},
     {{"@type":"Article","url":"/post","author":{{"name":"Writer"}},"datePublished":"2026-01-02"}}]</script></head>
    <article><p>{POST}</p><p>{POST}</p></article>"#
    );
    let post = extract_article(&html, "https://example.com/post", false);
    assert_eq!(post.byline.as_deref(), Some("Writer"));
    assert_eq!(post.published_time.as_deref(), Some("2026-01-02"));
    let index = extract_article(&html, "https://example.com/", false);
    assert_eq!((index.byline, index.published_time), (None, None));
}

#[test]
fn article_signatures_require_one_short_single_line_name() {
    for (signature, expected) in [
        ("Writer<br>4 August 2010".to_owned(), None),
        ("  ".to_owned(), None),
        ("a".repeat(513), None),
        ("猫".repeat(171), None),
        ("b".repeat(512), Some("b".repeat(512))),
        ("  Jane   Roe ".to_owned(), Some("Jane Roe".to_owned())),
    ] {
        let html = format!(r#"<article><h1>Title</h1><p class="author">{signature}</p></article>"#);
        let result = extract_article(&html, "https://example.com", false);
        assert_eq!(result.byline, expected, "{signature}");
        assert!(result.content_html().contains(&signature));
    }
}

#[test]
fn ambiguous_signatures_remain_in_the_article_without_becoming_a_byline() {
    let source = r#"<article><p class="author">First</p><a rel="author">Second</a></article>"#;
    let result = extract_article(source, "https://example.com", false);
    assert_eq!(result.byline, None);
    let body = result.content_html();
    assert!(body.contains("First") && body.contains("Second"));
}

#[test]
fn page_authors_keep_their_order_without_promoting_item_signatures() {
    let html = quote_list_html(
        r#"<meta name="author" content="First"><meta name="author" content="Second">"#,
        &["Writer A", "Writer B"],
    );
    let result = extract_article(&html, "https://example.com", false);
    assert_eq!(result.byline.as_deref(), Some("First, Second"));
    assert!(result.content_html().contains("Writer A"));
    assert!(result.content_html().contains("Writer B"));
}
