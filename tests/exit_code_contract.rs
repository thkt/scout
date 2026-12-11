mod common;

#[path = "common/tests.rs"]
mod common_tests;

use common::assert_cli_failure;
use std::process::Command;
use std::time::Duration;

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
        It is long enough for readability extraction without any JavaScript rendering.";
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
            None,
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
                    markdown.contains("> Note: The extracted body is short and the page contains images; the content may be inside the images. Save an image with scout fetch <image URL> --output <path> to read it."),
                    reason.is_some(),
                    "{markdown}"
                );
            }
        }
    }
}

#[test]
fn missing_pdf_extractor_exits_74_with_an_io_error_on_stderr() {
    let pdf = include_bytes!("fixtures/japanese.pdf");
    let empty_path = tempfile::tempdir().unwrap();
    let mut cmd = common::scout_with_clean_env();
    cmd.env("PATH", empty_path.path())
        .args(["--json", "fetch", "http://example.com/guide.pdf"]);
    let output = crate::loopback_or_return!(common::with_http_response(
        &mut cmd,
        Some(b"application/pdf"),
        pdf
    ));
    let error = assert_cli_failure(&output, 74, "IO_ERROR", "missing pdftotext");
    assert!(error["message"].as_str().unwrap().contains("pdftotext"));
}

#[test]
fn proxied_status_selects_exit_and_json_code() {
    let statuses = [
        (404, 66, "NOT_FOUND"),
        (403, 64, "USAGE_ERROR"),
        (400, 65, "DATA_ERROR"),
        (503, 75, "TEMP_FAILURE"),
    ];
    for (key, timeout, cases) in [
        ("HTTP_PROXY", None, statuses.as_slice()),
        ("ALL_PROXY", Some("5"), &[(404, 66, "NOT_FOUND")]),
    ] {
        for &(status, exit, code) in cases {
            let mut cmd = fetch_command();
            if let Some(timeout) = timeout {
                cmd.env("SCOUT_FETCH_TIMEOUT_SECS", timeout);
            }
            let server =
                common::spawn_http_proxy(status, Duration::ZERO, None, b"upstream response body");
            let output = crate::loopback_or_return!(common::with_proxy(&mut cmd, key, server));
            assert_cli_failure(&output, exit, code, &format!("{key} status {status}"));
        }
    }
}

#[test]
fn proxy_response_slower_than_fetch_timeout_exits_124_timeout() {
    let server = common::spawn_http_proxy(200, Duration::from_secs(2), None, b"too slow to matter");
    let output = crate::loopback_or_return!(common::with_proxy(
        fetch_command().env("SCOUT_FETCH_TIMEOUT_SECS", "1"),
        "HTTP_PROXY",
        server,
    ));
    let error = assert_cli_failure(&output, 124, "TIMEOUT", "slow proxy response");
    let message = error["message"]
        .as_str()
        .unwrap_or_else(|| panic!("error.message should be a string, got: {error}"));
    assert_eq!(
        message.matches("timed out").count(),
        1,
        "error.message should state the timeout once, got: {message}"
    );
}

#[test]
fn non_http_proxy_response_exits_104_unknown() {
    let output = crate::loopback_or_return!(common::with_raw_response(
        &mut fetch_command(),
        b"not an http response at all, just garbage bytes\r\n\r\n",
    ));
    assert_cli_failure(&output, 104, "UNKNOWN", "a non-HTTP proxy response");
}

#[test]
fn unparsable_http_proxy_value_exits_74_io_error() {
    let output = fetch_command()
        .env("HTTP_PROXY", "not a url with spaces")
        .output()
        .unwrap();

    assert_cli_failure(
        &output,
        74,
        "IO_ERROR",
        "an HTTP_PROXY value reqwest::Proxy::all cannot parse",
    );
}

#[cfg(all(unix, feature = "js-rendering"))]
#[path = "exit_code_contract/browser_cleanup.rs"]
mod browser_cleanup;
