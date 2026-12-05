use super::*;

#[test]
fn page_format_ignores_case_and_parameters_but_reports_the_original_rejected_type() {
    use PageFormat::{Html, Pdf, SourceText};

    for (mime, format) in [
        ("", Some(Html)),
        ("Text/HTML", Some(Html)),
        ("Application/Xhtml+Xml", Some(Html)),
        ("Application/Pdf", Some(Pdf)),
        ("text/plain", Some(SourceText)),
        ("text/markdown", Some(SourceText)),
        ("text/xml", Some(SourceText)),
        ("application/xml", Some(SourceText)),
        ("Application/Rss+Xml", Some(SourceText)),
        ("application/atom+xml", Some(SourceText)),
        ("image/png", None),
        ("application/json", None),
        ("image/svg+xml", None),
    ] {
        for spelling in [
            mime.to_owned(),
            mime.to_ascii_lowercase(),
            mime.to_ascii_uppercase(),
        ] {
            for suffix in [
                "",
                "; charset=utf-8",
                "; charset=UTF-8",
                "; version=1",
                " ; charset=utf-8",
            ] {
                for leading in ["", " "] {
                    let header = format!("{leading}{spelling}{suffix}");
                    assert_eq!(
                        PageFormat::from_content_type(&header),
                        format.ok_or(spelling.as_str()),
                        "{header:?}"
                    );
                }
            }
        }
    }
}
