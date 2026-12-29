#[cfg(all(unix, feature = "js-rendering"))]
#[path = "exit_code_contract/browser_cleanup.rs"]
mod browser_cleanup;
#[path = "exit_code_contract/http.rs"]
mod http;
#[path = "exit_code_contract/pdf.rs"]
mod pdf;

mod common;

#[path = "common/tests.rs"]
mod common_tests;

use common::assert_cli_failure;
use std::process::Command;

fn fetch_command() -> Command {
    let mut cmd = common::scout_with_clean_env();
    cmd.args(["--json", "fetch", "http://example.com/"]);
    cmd
}

#[test]
fn complete_and_partial_results_keep_the_body_on_stdout_in_both_formats() {
    let mislabeled = b"Primary source: It\x92s a fine day, isn\x92t it? \x93Quoted\x94 text.";
    let url = "http://example.com/";
    for (body, reason) in [
        (b"Primary source: clean text".as_slice(), None),
        (mislabeled.as_slice(), Some("DECODE_UNCERTAIN")),
    ] {
        for json in [false, true] {
            let mut cmd = common::fetch(url);
            cmd.env("RUST_LOG", "off").args(json.then_some("--json"));
            let output = crate::loopback_or_return!(common::with_http_response(
                &mut cmd,
                Some(b"text/plain; charset=utf-8"),
                body
            ));
            let (markdown, stderr) = common::fetch_markdown(output, json, url, reason);
            assert!(stderr.is_empty(), "{stderr}");
            if !json {
                assert_eq!(
                    markdown.contains("> Note: Character encoding"),
                    reason.is_some()
                );
            }
            assert!(markdown.contains("Primary source:"));
        }
    }
}

#[test]
fn access_wall_pages_keep_their_body_with_a_note_and_exit_1() {
    let page = |head: &str, body: &str| {
        format!(
            "<html><head><title>{head}</title></head><body><main><h1>{head}</h1><p>{body}</p></main>\
            <script src=\"/cdn-cgi/challenge-platform/h/b/orchestrate/chl_page/v1?ray=cf-chl\"></script></body></html>"
        )
    };
    let detail = "Primary source: this text stays in the output so the caller can judge it. \
        This article is available without JavaScript rendering.";
    let late = format!(
        "{} sign in to continue",
        "Ordinary article sentence. ".repeat(200)
    );
    let long = format!(
        "Sign in to continue. {}",
        "Ordinary article sentence. ".repeat(500)
    );
    let url = "http://example.com/";
    for (content_type, body, reason) in [
        (
            "text/html",
            page("Just a moment...", detail),
            Some("ACCESS_WALL"),
        ),
        (
            "text/html",
            page("Sign in to continue", detail),
            Some("ACCESS_WALL"),
        ),
        (
            "text/html",
            page("Making sure you’re not a bot", detail),
            Some("ACCESS_WALL"),
        ),
        (
            "text/html",
            page("您访问的页面不存在", detail),
            Some("ACCESS_WALL"),
        ),
        ("text/html", page("Gardening notes", &late), None),
        ("text/html", page("Gardening notes", &long), None),
        ("text/html", page("Gardening notes", detail), None),
        (
            "text/plain; charset=utf-8",
            format!("Just a moment... {detail}"),
            None,
        ),
        (
            "application/pdf",
            include_str!("fixtures/access_wall.pdf").to_owned(),
            None,
        ),
    ] {
        for json in [false, true] {
            let mut cmd = common::fetch(url);
            cmd.env("RUST_LOG", "off").args(json.then_some("--json"));
            let output = crate::loopback_or_return!(common::with_http_response(
                &mut cmd,
                Some(content_type.as_bytes()),
                body.as_bytes()
            ));
            let (markdown, stderr) = common::fetch_markdown(output, json, url, reason);
            assert!(stderr.is_empty(), "{stderr}");
            assert!(markdown.contains("Primary source:") || markdown.contains("Ordinary article"));
            if !json {
                assert_eq!(
                    markdown.contains("> Note: This page looks like a login, access-denied, bot-check or not-found page, not the requested content."),
                    reason.is_some(),
                    "{markdown}"
                );
            }
        }
    }
}

#[test]
fn short_pages_with_content_images_keep_their_body_with_a_note_and_exit_1() {
    let page = |text: &str, image: &str| {
        format!(
            "<html><head><title>Notice</title></head><body><main><article><p>{text}</p>{image}</article></main></body></html>"
        )
    };
    let short = format!("Primary source: {}", "お知らせ".repeat(71));
    let long = format!("Primary source: {}", "お知らせ".repeat(250));
    let flagged = Some("TEXT_IN_IMAGES");
    let url = "http://example.com/";
    let html = |text: &str, image: &str| ("text/html", page(text, image).into_bytes());
    for (raw, (content_type, body), reason) in [
        (
            false,
            html(&short, r#"<img src="/notice.png" width="800">"#),
            flagged,
        ),
        (
            false,
            html(&short, r#"<img src="/notice.png" width="3">"#),
            flagged,
        ),
        (
            false,
            html(&short, r#"<img src="/notice.png" width="32">"#),
            flagged,
        ),
        (
            false,
            html(&short, r#"<img src="/notice.png" class="catalogo">"#),
            flagged,
        ),
        (
            false,
            html(
                &short,
                r#"<picture><source srcset="/notice.webp"></picture>"#,
            ),
            flagged,
        ),
        (
            false,
            html(&short, "<canvas width=\"800\" height=\"600\"></canvas>"),
            flagged,
        ),
        (
            true,
            html(
                &short,
                r#"<object type="image/png" data="/notice.png"></object>"#,
            ),
            flagged,
        ),
        (
            false,
            html(
                &short,
                r#"<object type="image/png" data="/notice.png"></object>"#,
            ),
            flagged,
        ),
        (
            true,
            html(
                &short,
                r#"<picture><source srcset="/notice.webp"></picture>"#,
            ),
            flagged,
        ),
        (
            true,
            html(&short, "<canvas width=\"800\" height=\"600\"></canvas>"),
            flagged,
        ),
        (
            true,
            html(&short, r#"<img src="/notice.png" width="800">"#),
            flagged,
        ),
        (
            false,
            html(&long, r#"<img src="/notice.png" width="800">"#),
            None,
        ),
        (false, html(&short, ""), None),
        (
            false,
            html(&short, r#"<img src="/notice.png" width="2">"#),
            None,
        ),
        (
            false,
            html(&short, r#"<img src="/notice.png" width="32" height="32">"#),
            None,
        ),
        (
            false,
            html(&short, r#"<img src="/notice.png" class="site-logo">"#),
            None,
        ),
        (
            false,
            html(&short, r#"<img src="/img/icon_32.png?v=1">"#),
            None,
        ),
        (
            false,
            (
                "text/plain; charset=utf-8",
                format!("{short} <img src=\"/notice.png\" width=\"800\">").into_bytes(),
            ),
            None,
        ),
        (
            false,
            (
                "application/pdf",
                include_bytes!("fixtures/japanese.pdf").to_vec(),
            ),
            None,
        ),
    ] {
        for json in [false, true] {
            let mut cmd = common::fetch(url);
            cmd.env("RUST_LOG", "off")
                .args(json.then_some("--json"))
                .args(raw.then_some("--raw"));
            let output = crate::loopback_or_return!(common::with_http_response(
                &mut cmd,
                Some(content_type.as_bytes()),
                &body
            ));
            let (markdown, stderr) = common::fetch_markdown(output, json, url, reason);
            assert!(stderr.is_empty(), "{stderr}");
            if content_type != "application/pdf" {
                assert!(markdown.contains("Primary source:"), "{markdown}");
            }
            if !json {
                assert_eq!(
                    markdown.contains("> Note: The extracted body is short and the page contains images; the content may be inside the images."),
                    reason.is_some(),
                    "{markdown}"
                );
            }
        }
    }
}

#[test]
fn large_markdown_and_json_keep_the_full_text_without_degradation() {
    let body = "line of readable text\n".repeat(5000);
    for flag in [None, Some("--json"), Some("--evidence")] {
        let mut cmd = common::fetch("http://example.com/");
        cmd.args(flag);
        let output = crate::loopback_or_return!(common::with_http_response(
            &mut cmd,
            Some(b"text/plain; charset=utf-8"),
            body.as_bytes()
        ));
        if flag.is_none() {
            assert!(output.status.success());
            assert!(String::from_utf8(output.stdout).unwrap().contains(&body));
        } else {
            assert!(output.status.success());
            let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(result["degraded"], false);
            assert!(
                result["data"]["markdown"]
                    .as_str()
                    .unwrap()
                    .ends_with(&body)
            );
            if flag == Some("--evidence") {
                let evidence = &result["data"]["evidence"];
                assert_eq!(evidence["citations_truncated"], true);
                assert_eq!(evidence["citations"].as_array().unwrap().len(), 4096);
                assert_eq!(evidence["quality"]["warnings"], serde_json::json!([]));
            }
        }
    }
}

#[test]
fn empty_text_is_incomplete_with_or_without_evidence() {
    let url = "http://example.com/";
    for body in ["", " \n\u{3000}\t"] {
        for flag in [None, Some("--json"), Some("--evidence")] {
            let mut cmd = common::fetch(url);
            cmd.args(flag);
            let output = crate::loopback_or_return!(common::with_http_response(
                &mut cmd,
                Some(b"text/plain; charset=utf-8"),
                body.as_bytes()
            ));
            let (markdown, _) =
                common::fetch_markdown(output, flag.is_some(), url, Some("EMPTY_CONTENT"));
            if flag.is_none() {
                assert!(
                    markdown.contains("No body text was extracted"),
                    "{markdown}"
                );
            }
        }
    }
}
