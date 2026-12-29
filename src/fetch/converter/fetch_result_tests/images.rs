use super::*;

fn text_in_images(html: &str) -> bool {
    reasons(&convert(&article(html))).contains(&DegradedReason::TextInImages)
}

#[test]
fn a_short_body_with_a_content_image_is_flagged_text_in_images() {
    let body = format!("<p>{}</p>", "あ".repeat(300));
    for (image, flagged) in [
        (r#"<img src="/notice.png" width="800">"#, true),
        (r#"<img src="/notice.png" width="3">"#, true),
        (r#"<img src="/notice.png" width="32">"#, true),
        (r#"<img src="/notice.png" width="32" height="40">"#, true),
        (r#"<img src="/notice.png" width="39" height="800">"#, true),
        (r#"<img src="/notice.png" width="50%" height="1%">"#, true),
        (
            r#"<img src="/notice.png" width=" 800PX " height="2 px">"#,
            true,
        ),
        (r#"<img src="/notice.png" width="000001">"#, true),
        (r#"<img src="/notice.png" width="00001">"#, false),
        (r#"<img src="/notice.png" class="catalogo">"#, true),
        (r#"<img src="/img/iconic.png">"#, true),
        (r#"<img src="/logo/notice.png?v=logo">"#, true),
        (r#"<img src="/notice.png" alt="logose">"#, true),
        (r#"<img data-src="/notice.png">"#, true),
        ("<picture><source srcset=\"/notice.webp\"></picture>", true),
        (
            r#"<picture><img src="/notice.png" class="logo"></picture>"#,
            true,
        ),
        ("<canvas></canvas>", true),
        (
            r#"<object type="IMAGE/png" data="/notice.png"></object>"#,
            true,
        ),
        (r#"<img src="/notice.png" width="2">"#, false),
        (r#"<img src="/notice.png" height="0px">"#, false),
        (r#"<img src="/notice.png" width="32" height="32">"#, false),
        (
            r#"<img src="/notice.png" width="39PX" height=" 39 ">"#,
            false,
        ),
        (r#"<img src="/notice.png" class="site-logo">"#, false),
        (r#"<img src="/notice.png" class="catalogo logo">"#, false),
        (r#"<img src="/notice.png" id="Logos">"#, false),
        (r#"<img src="/notice.png" alt="user avatar">"#, false),
        (r#"<img src="/img/icon_32.png?v=1">"#, false),
        (r#"<img src="/img/Badges.svg">"#, false),
        (r#"<img src="/img/emoji2.png">"#, false),
        (
            r#"<img src="/img/sprite.png" data-src="/notice.png">"#,
            false,
        ),
        (r#"<img data-src="/favicon.ico">"#, false),
        (
            r#"<object type="application/pdf" data="/notice.pdf"></object>"#,
            false,
        ),
        (r#"<object data="/notice.png"></object>"#, false),
        ("<p>no image</p>", false),
    ] {
        assert_eq!(
            text_in_images(&format!("{body}{image}")),
            flagged,
            "{image}"
        );
    }
}

#[test]
fn text_in_images_counts_non_whitespace_body_chars_below_1000() {
    let image = r#"<img src="/notice.png" width="800">"#;
    let ignored =
        "<script>var hidden = 1;</script><style>p { color: red }</style><title>Title</title>";
    for (chars, flagged) in [(999, true), (1_000, false)] {
        let text = "あ \n".repeat(chars);
        assert_eq!(
            text_in_images(&format!("{ignored}<p>{text}</p>{image}")),
            flagged,
            "{chars} chars"
        );
    }
}

#[test]
fn long_link_targets_do_not_count_as_visible_text() {
    let target = "x".repeat(12_000);
    let first = "猫 ".repeat(998);
    for (label, flagged) in [("犬", true), ("犬鳥", false)] {
        let html =
            format!(r#"<p>{first}<br><a href="/{target}">{label}</a></p><img src="/notice.png">"#);
        assert_eq!(text_in_images(&html), flagged);
    }
}

#[test]
fn text_in_images_applies_to_every_html_extraction_and_only_to_html_sources() {
    let html = r#"<p>Short notice.</p><img src="/notice.png" width="800">"#;
    for extraction in [Extraction::Document, Extraction::RawRequested] {
        for (html_source, expected) in [(true, true), (false, false)] {
            let result = to_fetch_result(
                &ExtractedArticle {
                    extraction,
                    ..article(html)
                },
                None,
                "https://example.com".into(),
                false,
                html_source,
            );
            assert_eq!(
                reasons(&result).contains(&DegradedReason::TextInImages),
                expected,
                "{extraction:?} html_source: {html_source}"
            );
        }
    }
}

#[test]
fn plain_text_and_pdf_bodies_are_never_flagged_text_in_images() {
    for result in non_html_results(r#"Short notice. <img src="/notice.png" width="800">"#) {
        assert!(reasons(&result).is_empty());
    }
}
