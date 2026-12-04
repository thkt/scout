use super::*;

#[test]
fn textual_media_types_select_html_or_source_text_regardless_of_case_and_parameters() {
    use PageFormat::{Html, SourceText};
    for (header, expected) in [
        ("; charset=utf-8", Html),
        ("text/html; charset=utf-8", Html),
        ("Text/HTML; charset=UTF-8", Html),
        ("application/xhtml+xml", Html),
        ("Application/Xhtml+Xml", Html),
        ("text/plain", SourceText),
        ("Application/Pdf; version=1", PageFormat::Pdf),
        ("TEXT/PLAIN", SourceText),
        ("application/xml", SourceText),
        ("APPLICATION/XML", SourceText),
        ("text/markdown", SourceText),
        ("text/xml", SourceText),
        ("application/rss+xml; charset=UTF-8", SourceText),
        ("Application/Rss+Xml", SourceText),
        ("application/atom+xml", SourceText),
        ("APPLICATION/ATOM+XML", SourceText),
    ] {
        assert_eq!(
            PageFormat::from_content_type(header).unwrap(),
            expected,
            "{header}"
        );
    }
}

#[test]
fn non_textual_media_types_including_image_xml_are_rejected_with_their_original_spelling() {
    for header in [
        "image/png",
        "application/json",
        "image/svg+xml",
        "IMAGE/SVG+XML",
        "APPLICATION/JSON",
    ] {
        for value in [header.to_owned(), format!(" {header} ; charset=utf-8")] {
            assert_eq!(PageFormat::from_content_type(&value), Err(header));
        }
    }
}
