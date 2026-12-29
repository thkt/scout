use super::*;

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
