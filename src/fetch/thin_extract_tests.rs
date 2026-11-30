use super::*;
use extractor::{ExtractedArticle, Extraction};

fn article(content_html: &str, extraction: Extraction) -> ExtractedArticle {
    ExtractedArticle {
        title: None,
        byline: None,
        published_time: None,
        content_html: content_html.to_owned(),
        extraction,
        agent_search_endpoint: None,
    }
}

/// [T-F033]
#[test]
fn raw_fallback_with_short_content_is_thin() {
    assert!(is_thin_extract(&article(
        "<p>short</p>",
        Extraction::RawFallback
    )));
}

/// [T-F034]
#[test]
fn raw_fallback_with_rich_content_still_thin() {
    let content = format!("<p>{}</p>", "x".repeat(100));
    assert!(is_thin_extract(&article(&content, Extraction::RawFallback)));
}

/// [T-F035]
#[test]
fn short_content_is_thin() {
    assert!(is_thin_extract(&article(
        "<p>hi</p>",
        Extraction::Readability
    )));
}

/// [T-F036]
#[test]
fn sufficient_content_is_not_thin() {
    let content = format!("<p>{}</p>", "x".repeat(100));
    assert!(!is_thin_extract(&article(
        &content,
        Extraction::Readability
    )));
}

/// [T-F037] exactly_at_threshold_is_not_thin (extract)
#[test]
fn exactly_at_threshold_is_not_thin() {
    let content = format!("<p>{}</p>", "x".repeat(EXTRACT_TEXT_THRESHOLD));
    assert!(!is_thin_extract(&article(
        &content,
        Extraction::Readability
    )));
}

/// [T-F038] just_below_threshold_is_thin (extract)
#[test]
fn just_below_threshold_is_thin() {
    let content = format!("<p>{}</p>", "x".repeat(EXTRACT_TEXT_THRESHOLD - 1));
    assert!(is_thin_extract(&article(&content, Extraction::Readability)));
}

/// [T-F039]
#[test]
fn html_tags_excluded_from_count() {
    let content = r#"<div class="very-long-class-name"><span>ab</span></div>"#;
    assert!(is_thin_extract(&article(content, Extraction::Readability)));
}

/// [T-F040]
#[test]
fn whitespace_excluded_from_count() {
    let content = format!("<p>{}</p>", " x ".repeat(30));
    assert!(is_thin_extract(&article(&content, Extraction::Readability)));
}
