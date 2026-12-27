use super::test_helpers::{article, convert};
use super::*;
use crate::fetch::agent_search;

#[test]
fn frontmatter_includes_present_metadata_in_order() {
    let author = Some("Jane Doe");
    let date = Some("2026-01-15");
    for (title, body) in [("My Title", "Body text"), ("Only Title", "Text")] {
        for (byline, published, fields) in [
            (None, None, ""),
            (author, None, "author: \"Jane Doe\"\n"),
            (None, date, "date: \"2026-01-15\"\n"),
            (author, date, "author: \"Jane Doe\"\ndate: \"2026-01-15\"\n"),
        ] {
            let article = ExtractedArticle {
                title: Some(title.into()),
                byline: byline.map(String::from),
                published_time: published.map(String::from),
                ..article(&format!("<p>{body}</p>"))
            };
            assert_eq!(
                convert(&article).markdown(),
                format!("---\ntitle: \"{title}\"\n{fields}---\n\n{body}")
            );
        }
    }
}

#[test]
fn frontmatter_body_cannot_inject_document_marker() {
    let body = "intro\n---\ninjected: pwned\nreal";
    let result = plain_text_result(body, "https://example.org".into(), false);
    let out = result.markdown();

    let after_fm = out.split("---\n\n").nth(1).expect("body after frontmatter");
    assert!(
        !after_fm.lines().any(|l| l == "---" || l == "..."),
        "page body must not introduce a bare YAML document marker:\n{out}"
    );
    assert!(after_fm.contains("injected: pwned"));
}

#[test]
fn both_html_modes_keep_decoding_status_and_heading_levels() {
    for extraction in [Extraction::Document, Extraction::RawRequested] {
        for decode_uncertain in [false, true] {
            let article = ExtractedArticle {
                extraction,
                ..article("<h1>x</h1>")
            };
            let result = to_fetch_result(
                &article,
                None,
                "https://example.com".into(),
                decode_uncertain,
                true,
            );
            assert_eq!(result.decode_uncertain, decode_uncertain);
            assert_eq!(result.external_body(), "# x");
        }
    }
}

#[test]
fn a_title_over_the_cap_still_yields_a_closed_frontmatter_and_a_body() {
    let article = ExtractedArticle {
        title: Some("T".repeat(120_000)),
        ..article("<p>body text</p>")
    };

    let result = convert(&article);
    assert_eq!(result.markdown().lines().filter(|l| *l == "---").count(), 2);
    assert_eq!(result.external_body(), "body text");
}

#[test]
fn plain_text_lone_cr_cannot_start_a_yaml_marker_line() {
    let result = plain_text_result(
        "a\r--- evil: true\r\nb\r...\r",
        "https://example.com".into(),
        false,
    );

    assert_eq!(result.markdown(), "---\n---\n\na\n*** evil: true\nb\n***\n");
}

#[test]
fn inline_code_lone_cr_cannot_start_a_yaml_marker_line() {
    let result = convert(&article("<p><code>x&#13;--- evil: true</code></p>"));

    let body = result.body();
    assert!(!body.contains('\r'), "{body:?}");
    assert!(
        !body.lines().any(|line| line.starts_with("---")),
        "{body:?}"
    );
}

#[test]
fn frontmatter_caps_byline_and_published_time() {
    let article = ExtractedArticle {
        byline: Some("b".repeat(10_000)),
        published_time: Some(format!("2026-08-16T{}", "0".repeat(10_000))),
        ..article("<p>Text</p>")
    };

    let result = convert(&article);

    for key in ["author: ", "date: "] {
        let line = result
            .markdown()
            .lines()
            .find(|line| line.starts_with(key))
            .unwrap_or_else(|| panic!("frontmatter must carry {key}"));
        assert!(line.len() < 10_000, "{key} is {} bytes", line.len());
    }
}

#[test]
fn quote_and_newline_in_the_template_cannot_break_the_frontmatter() {
    let html = "<html><head><meta name=\"agent:endpoint\" \
        content='https://example.com/search?q={query}&x=a\"b&#10;injected: true&#10;---'>\
        <meta name=\"agent:method\" content=\"GET\"></head><body><p>Body text</p></body></html>";
    let endpoint = agent_search::endpoint(
        &dom_query::Document::from(html),
        &url::Url::parse("https://example.com/").unwrap(),
    )
    .expect("the template passes every condition");
    assert!(
        endpoint.contains('"') && endpoint.contains('\n'),
        "{endpoint:?}"
    );
    let result = to_fetch_result(
        &article("<p>Body text</p>"),
        Some(&endpoint),
        "https://example.com/".into(),
        false,
        true,
    );
    let markdown = result.markdown();

    let (frontmatter, body) = markdown
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("---\n\n"))
        .unwrap_or_else(|| panic!("frontmatter must open and close: {markdown:?}"));
    assert_eq!(
        frontmatter,
        "agent:\n  \
        endpoint: \"https://example.com/search?q={query}&x=a\\\"b\\ninjected: true\\n---\"\n  \
        method: \"GET\"\n"
    );
    assert_eq!(markdown.lines().filter(|line| *line == "---").count(), 2);
    assert!(body.contains("Body text"));
}

#[test]
fn plain_text_has_no_html_extraction_or_heading_shift() {
    for uncertain in [false, true] {
        let result = plain_text_result("# Heading", "https://example.com".into(), uncertain);
        assert_eq!(result.external_body(), "# Heading");
        let reasons: Vec<_> = result.degradations().map(|item| item.reason).collect();
        assert_eq!(
            reasons,
            uncertain
                .then_some(DegradedReason::DecodeUncertain)
                .into_iter()
                .collect::<Vec<_>>()
        );
        assert_eq!(
            result.into_json().unwrap(),
            serde_json::json!({
                "url":"https://example.com", "markdown":"---\n---\n\n# Heading"
            })
        );
    }
}

fn reasons(result: &FetchResult) -> Vec<DegradedReason> {
    result.degradations().map(|item| item.reason).collect()
}

#[test]
fn html_pages_whose_head_carries_a_wall_phrase_are_flagged_access_wall() {
    for (html, wall) in [
        ("<p>Just a Moment... checking your browser</p>", true),
        ("<p>Please SIGN IN TO CONTINUE reading</p>", true),
        ("<p>Making sure you’re not a bot!</p>", true),
        ("<p>しばらくお待ちください</p>", true),
        ("<p>Making sure you're not a bot!</p>", true),
        ("<p>您访问的页面不存在</p>", true),
        ("<p>ACCÈS REFUSÉ</p>", true),
        ("<p>Making sure you are not a bot!</p>", false),
        ("<p>An ordinary article about gardening.</p>", false),
    ] {
        for extraction in [Extraction::Document, Extraction::RawRequested] {
            let result = convert(&ExtractedArticle {
                extraction,
                ..article(html)
            });
            assert_eq!(
                reasons(&result).contains(&DegradedReason::AccessWall),
                wall,
                "{html:?} {extraction:?}"
            );
        }
    }
}

#[test]
fn wall_labels_must_describe_the_page_instead_of_appearing_in_prose() {
    let check = |title: &str, body: &str, blocked| {
        for extraction in [Extraction::Document, Extraction::RawRequested] {
            let page = convert(&ExtractedArticle {
                title: Some(title.into()),
                extraction,
                ..article(body)
            });
            assert_eq!(
                page.access_wall == WallSignal::Blocked,
                blocked,
                "{title} {body} {extraction:?}"
            );
            assert_eq!(page.needs_open_access_copy(), blocked);
        }
    };
    check(
        "CAPTCHA design",
        "<p>CAPTCHA is a challenge-response test.</p>",
        false,
    );
    check(
        "Fixing 404 Not Found",
        "<p>What does Page not found mean?</p>",
        false,
    );
    check(
        "CAPTCHA",
        "<h1>CAPTCHA</h1><p>History and applications</p>",
        false,
    );
    for body in [
        "<p>This article explains how CAPTCHA works.</p>",
        "<p>When you see Access denied, retry.</p>",
        "<p>「しばらくお待ちください」と表示される場合</p>",
        "<p><a href='/captcha'>Read the guide</a></p>",
    ] {
        check("Docs", body, false);
    }
    check("Access denied | Example", "<p>Request ID 123</p>", true);
    check(
        "403 Forbidden",
        "<h1>Access Denied: Request blocked</h1>",
        true,
    );
    for body in [
        "<h1>404 Not Found</h1><p>Try another address.</p>",
        "<p>Access denied.</p>",
        "<p>Example.com</p><h1>Access denied</h1>",
        "<p>Access denied</p><p>Contact support</p>",
        "<div>Access denied</div><p>Contact support</p>",
        "<h1>Security check</h1><p>Welcome</p><p>Please solve the CAPTCHA to continue.</p>",
        "<p>CAPTCHA</p>",
        "<p>Please complete the CAPTCHA to continue.</p>",
        "<h1>Security check</h1><p>Please solve the CAPTCHA.</p>",
        "<h1>Security check</h1>\n<p>Please complete the CAPTCHA.</p>",
        "<p>Please solve the CAPTCHA to continue.</p>",
    ] {
        check("Example", body, true);
    }
}

#[test]
fn explicit_challenges_are_independent_of_block_position() {
    let intro = "<p>Welcome</p>".repeat(6);
    for notice in [
        "<div>Access denied</div>",
        "<p>Please solve the CAPTCHA to continue.</p>",
    ] {
        let page = convert(&article(&format!("{intro}{notice}")));
        assert_eq!(page.access_wall, WallSignal::Blocked);
        assert!(page.needs_open_access_copy());
    }
}

#[test]
fn a_colon_in_a_tutorial_title_is_not_enough_to_replace_the_body() {
    let title = "Access denied: how to fix file permissions";
    for heading in [String::new(), format!("<h1>{title}</h1>")] {
        let page = convert(&ExtractedArticle {
            title: Some(title.into()),
            ..article(&format!("{heading}<p>File permissions tutorial</p>"))
        });
        assert_eq!(reasons(&page), [DegradedReason::PossibleAccessWall]);
        assert!(!page.needs_open_access_copy());
        assert!(page.markdown().contains("File permissions tutorial"));
    }
}

#[test]
fn uncertain_challenges_warn_without_triggering_a_copy_lookup() {
    for text in [
        "Use this CAPTCHA to continue.",
        "Access denied. Contact support.",
        "Access denied. Check permissions.",
        "访问被拒绝。请检查文件权限。",
        "Access denied. This error occurs when your file permissions are incorrect.",
    ] {
        let page = convert(&article(&format!("<p>{text}</p>")));
        assert_eq!(
            reasons(&page),
            [DegradedReason::PossibleAccessWall],
            "{text}"
        );
        assert!(!page.needs_open_access_copy());
        assert!(page.markdown().contains(text));
    }
}

#[test]
fn a_wall_phrase_in_the_title_frontmatter_flags_access_wall() {
    let result = convert(&ExtractedArticle {
        title: Some("Just a moment...".into()),
        ..article("<p>Enable JavaScript and cookies.</p>")
    });

    assert_eq!(reasons(&result), [DegradedReason::AccessWall]);
}

#[test]
fn a_wall_phrase_split_by_a_link_or_markup_whitespace_flags_access_wall() {
    for html in [
        r#"<p>Protected by <a href="https://github.com/TecharoHQ/anubis">Anubis</a> From <a href="https://techaro.lol">Techaro</a>.</p>"#,
        "<p>Protected by\n    <a href=\"https://example.com\">Anubis</a></p>",
        r#"<p><a href="https://example.com/?cf-chl=1">continue</a></p>"#,
    ] {
        for extraction in [Extraction::Document, Extraction::RawRequested] {
            let result = convert(&ExtractedArticle {
                extraction,
                ..article(html)
            });
            assert!(
                reasons(&result).contains(&DegradedReason::AccessWall),
                "{html:?} {extraction:?}"
            );
        }
    }
}

#[test]
fn access_wall_scans_only_the_first_4000_chars_of_a_page_under_12000_chars() {
    let phrase = "sign in to continue";
    let page = |lead: usize, total: usize| {
        let text = format!("{}{phrase}", "あ".repeat(lead));
        let pad = total - text.chars().count();
        format!("{text}{}", "い".repeat(pad))
    };
    let frontmatter = "---\n---\n\n".chars().count();
    let last_start = 4_000 - phrase.chars().count();
    for (body, wall) in [
        (page(last_start, 11_999 - frontmatter), true),
        (page(last_start + 1, 11_999 - frontmatter), false),
        (page(0, 11_999 - frontmatter), true),
        (page(0, 12_000 - frontmatter), false),
    ] {
        let result = convert(&article(&format!("<p>{body}</p>")));
        assert_eq!(
            reasons(&result) == [DegradedReason::AccessWall],
            wall,
            "{} chars",
            result.markdown().chars().count()
        );
    }
}

#[test]
fn a_wall_phrase_only_in_a_link_url_is_scanned_within_the_first_4000_markdown_chars() {
    let link_prefix = "---\n---\n\n".chars().count() + "[c](https://example.com/?".chars().count();
    let last_lead = 4_000 - link_prefix - "cf-chl".chars().count();
    for (lead, wall) in [(last_lead, true), (last_lead + 1, false)] {
        let result = convert(&article(&format!(
            r#"<p>{}<a href="https://example.com/?cf-chl=1">c</a></p>"#,
            "あ".repeat(lead)
        )));
        assert_eq!(
            reasons(&result) == [DegradedReason::AccessWall],
            wall,
            "{}",
            result.markdown().chars().skip(3_950).collect::<String>()
        );
    }
}

#[test]
fn a_text_response_rendered_through_the_html_path_is_never_flagged_access_wall() {
    for (html_source, expected) in [(true, vec![DegradedReason::AccessWall]), (false, vec![])] {
        let result = to_fetch_result(
            &article("<p>Just a moment... Sign in to continue</p>"),
            None,
            "https://example.com".into(),
            false,
            html_source,
        );
        assert_eq!(reasons(&result), expected, "html_source: {html_source}");
    }
}

#[test]
fn only_pdf_text_that_looks_garbled_is_flagged_pdf_text_garbled() {
    let garbled = "\u{FFFD}".repeat(80);
    let ordinary =
        "An ordinary report extracted from a PDF, with enough words to pass eighty characters.";
    let url = || "https://example.com/a.pdf".to_owned();
    for (result, expected) in [
        (
            pdf_text_result(&garbled, url()),
            vec![DegradedReason::PdfTextGarbled],
        ),
        (pdf_text_result(ordinary, url()), vec![]),
        (plain_text_result(&garbled, url(), false), vec![]),
    ] {
        assert_eq!(reasons(&result), expected, "{}", result.markdown());
    }
    assert_eq!(
        pdf_text_result(&garbled, url()).markdown(),
        plain_text_result(&garbled, url(), false).markdown()
    );
}

#[test]
fn plain_text_and_pdf_bodies_are_never_flagged_access_wall() {
    let result = plain_text_result(
        "Just a moment... Sign in to continue",
        "https://example.com".into(),
        false,
    );

    assert!(reasons(&result).is_empty());
}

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
    let result = plain_text_result(
        "Short notice. <img src=\"/notice.png\" width=\"800\">",
        "https://example.com".into(),
        false,
    );

    assert!(reasons(&result).is_empty());
}

#[test]
fn indentation_does_not_shift_the_normalized_wall_boundary() {
    for indent in ["", "\n\t　"] {
        for end in [4000, 4001] {
            let prefix = "前".repeat(end - "Protected by Anubis".len());
            let html = format!(
                r#"<p>{indent}{prefix}Protected by　 <a href="https://example.com">Anubis</a></p>"#
            );
            assert!(html::raw_text(html::parse(&html).root()).starts_with(indent));
            let result = convert(&article(&html));
            assert!(!result.markdown().contains("Protected by Anubis"));
            assert_eq!(result.access_wall == WallSignal::Blocked, end == 4000);
        }
    }
}

#[test]
fn interstitials_keep_the_message_without_recommending_images() {
    for (title, body, blocked) in [
        (
            "Amazon.com",
            "Click the button below\nto <a href='/'>continue shopping</a>",
            true,
        ),
        ("Store", "Product description. Continue shopping", false),
        ("Notion", "This page couldn’t be found", true),
        ("404 您访问的页面找不到了_腾讯网", "404", true),
        ("Page not found", "404", true),
        ("HTTP 404", "Explaining status codes", false),
        (
            "We are sorry, the page you requested cannot be found.",
            "We are sorry, the page you requested cannot be found.",
            true,
        ),
        (
            "Troubleshooting",
            "We are sorry, the page you requested cannot be found.",
            false,
        ),
        (
            "We are sorry, the page you requested cannot be found.",
            "How to fix a broken link",
            false,
        ),
        ("Client Challenge", "How challenge protocols work", false),
        (
            "Client Challenge",
            "A required part of this site couldn't load.",
            true,
        ),
        (
            "Troubleshooting",
            "A required part of this site couldn’t load.",
            false,
        ),
        (
            "Preparing to download ...",
            "HHS Vulnerability Disclosure",
            true,
        ),
        (
            "pubmed.ncbi.nlm.nih.gov",
            "HHS Vulnerability Disclosure",
            true,
        ),
        ("Paper", "HHS Vulnerability Disclosure", false),
        ("Paper", "Paper text. HHS Vulnerability Disclosure", false),
        ("Paper", "Preparing to download ...", false),
    ] {
        let page = convert(&ExtractedArticle {
            title: Some(title.into()),
            ..article(&format!("<h1>{body}</h1><img src='/chart.png'>"))
        });
        assert!(page.markdown().contains(title));
        assert_eq!(page.access_wall == WallSignal::Blocked, blocked, "{title}");
        assert_eq!(page.text_in_images, !blocked, "{title}");
    }
}

#[test]
fn body_boundaries_survive_metadata_multibyte_text_and_literal_markers() {
    let page = convert(&ExtractedArticle {
        title: Some("資料".into()),
        ..article("<h1>題</h1><pre>猫\n---\n\n犬</pre>")
    });
    let body = "# 題\n\n```\n猫\n---\n\n犬\n```";
    assert_eq!(page.external_body(), body);
    assert_eq!(
        page.markdown(),
        format!("---\ntitle: \"資料\"\n---\n\n{body}")
    );
    for text in ["", "# 題\r\n猫"] {
        for page in [
            plain_text_result(text, "https://example.org".into(), false),
            pdf_text_result(text, "https://example.org".into()),
        ] {
            assert_eq!(page.external_body(), text.replace("\r\n", "\n"));
            assert_eq!(page.has_no_body(), text.is_empty());
        }
    }
}
