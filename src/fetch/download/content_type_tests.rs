use std::assert_matches;

use super::*;

/// [T-F007] Each accepted media type selects the extraction path.
/// [T-F079] Application feeds with a +xml suffix are source text.
/// [T-F086] ASCII case and parameters do not change that path.
#[test]
fn accepts_textual_content_types() {
    use PageFormat::{Html, SourceText};
    for (header, expected) in [
        ("; charset=utf-8", Html),
        ("text/html; charset=utf-8", Html),
        ("Text/HTML; charset=UTF-8", Html),
        ("application/xhtml+xml", Html),
        ("Application/Xhtml+Xml", Html),
        ("text/plain", SourceText),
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

/// [T-F008] Reject unsupported media types.
/// [T-F080] A +xml suffix is accepted only in the application family.
/// [T-F087] Report the original spelling when rejecting a type.
#[test]
fn rejects_non_textual_content_types() {
    for header in [
        "application/pdf",
        "image/png",
        "application/json",
        "image/svg+xml",
        "IMAGE/SVG+XML",
        "Application/Pdf",
        "APPLICATION/JSON",
    ] {
        assert_matches!(
            PageFormat::from_content_type(header),
            Err(FetchError::UnsupportedContentType(mime)) if mime == header,
            "expected rejection of {header} with its original spelling"
        );
    }
}
