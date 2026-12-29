use super::*;
use serde::ser::Error as _;

#[test]
fn fetch_output_preserves_source_headings_after_notes() {
    const EMPTY_MAIN: &str = "> Note: The main content area has no readable text. The remaining text may be site navigation or a footer.\n\n";
    const DECODE: &str = "> Note: Character encoding could not be determined; the body is a best-effort decode and may be garbled.\n\n";
    for input in [
        "# Title\n## Section\nContent",
        "#### Plan\n##### Limit\n###### Exceptions",
        "Title\n=====\n\n```\n# code\n```",
        "Title `a\n  b`\n-----",
        "# H1\n## H2\nParagraph\n### H3",
        "# Real heading\n```\n# comment in code\n```\n## Another heading",
        "#include <stdio.h>\n# Real heading\n#123 issue ref\n## Also real",
        "Title\n=====\n\nBody\n\nSection\n-------\n\nmore",
        "```\nTitle\n=====\n```\n# Real",
        "~~~\r\n    ~~~\r\n# literal\r\n~~~\r\n# H\r\n",
        "    # code\n\n# H",
        "a\nb ##\n---",
        "Deep\n----",
        "---\ntitle: \"T\"\nauthor: \"Jane\"\n---\n\nBody\n\n# Heading",
        "---\n\n# Heading",
        "---\r\n# 猫\r\n---",
        "---\r# 猫\r---\r# H",
        "> # inner\n\na  \nb\n---\n\n# root",
        "##### H5\n###### H6\n# H1",
        "````\n```\ncontent\n````\n## After",
        "    ```\n# not a heading\n    ```\n# heading\n",
        "# Already ATX\n---",
        "# Title\nBody",
        "a  \nb\n---",
        "No headings here\nJust text",
        "Para\n\n---\n\nNext",
        "````\n```\n## Not a heading\n````",
        "- item\n---",
        "> quote\n---",
        "| a | b |\n|---|---|",
    ] {
        for (empty_main, uncertain, prefix) in [
            (false, false, &[][..]),
            (true, false, &[EMPTY_MAIN]),
            (false, true, &[DECODE]),
            (true, true, &[EMPTY_MAIN, DECODE]),
        ] {
            let page = FetchResult::for_test("https://example.com", input, empty_main, uncertain);
            assert_eq!(
                fetch_output(page, None, Format::Markdown)
                    .unwrap()
                    .into_markdown(),
                format!("{}{input}", prefix.concat())
            );
        }
    }
}

struct FailingSerialize;

impl serde::Serialize for FailingSerialize {
    fn serialize<S>(&self, _serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        Err(S::Error::custom("forced serialize failure"))
    }
}

#[test]
fn serialization_failure_is_an_internal_error_with_exit_70() {
    let err = Format::Json
        .data(&FailingSerialize, "fetch result")
        .unwrap_err();
    err.assert_kind(ErrorCode::Internal);
    assert!(
        err.message().contains("failed to serialize fetch result"),
        "message should name the value, got: {}",
        err.message()
    );
}

#[tokio::test]
async fn fetch_shows_the_redirect_targets_announced_search_endpoint() {
    let server = mock_server_or_skip!("query::announced_search");
    let initial = "https://start.example/start";
    let final_url = "https://docs.example/article";
    let endpoint = format!("https://DOCS.example:443/{}?q={{query}}", "x".repeat(500));
    let html = format!(
        r#"<html><head><title>Scout Test</title>
        <meta name="agent:endpoint" content="{endpoint}"><meta name="agent:method" content="GET">
        </head><body><nav>Site navigation</nav><article><h1>Scout Test</h1>
        <p>This article explains how to search the documentation. It contains enough prose
        to distinguish the article from the surrounding navigation.</p>
        </article></body></html>"#
    );
    mount_get(&server, "/start", redirect(final_url)).await;
    mount_get(&server, "/article", body_ok(html, "text/html")).await;
    let scout = scout_with_pages(&server, &["start.example", "docs.example"]).await;

    let title = "---\ntitle: \"Scout Test\"\n";
    let block = format!("{title}agent:\n  endpoint: \"{endpoint}\"\n  method: \"GET\"\n---\n\n");
    for raw in [false, true] {
        let args = ["fetch", initial].into_iter().chain(raw.then_some("--raw"));
        let result = scout.run_cli(args).await.unwrap();
        let data = result.data();
        assert_eq!(data["url"], final_url);
        assert!(result.degraded_reasons().is_empty());
        for markdown in [result.markdown(), data["markdown"].as_str().unwrap()] {
            assert!(markdown.starts_with(&block), "{markdown:?}");
            assert!(markdown.contains("This article explains"));
            assert_eq!(markdown.contains("Site navigation"), raw);
        }
    }
}

#[tokio::test]
async fn fetch_of_a_body_mislabeled_utf8_succeeds_flagged_decode_uncertain() {
    let server = mock_server_or_skip!("query::fetch_decode_uncertain");
    mount_get(
        &server,
        "/page",
        body_ok(WINDOWS_1252_HTML, "text/html; charset=utf-8"),
    )
    .await;

    let (scout, url) = scout_reaching(&server, "/page");

    let output = scout.run_cli(["fetch", &url]).await.unwrap();

    assert!(
        output
            .degraded_reasons()
            .contains(&DegradedReason::DecodeUncertain),
        "undecodable body must surface DecodeUncertain in the partial result; got: {:?}",
        output.degraded_reasons()
    );
}

#[test]
fn fetch_output_keeps_plain_text_heading_syntax_and_trailing_blank_lines() {
    let result = plain_text_result(
        "Title\n=====\n# comment\n~~~\nbody\n~~~\t\n\n",
        "https://example.com".into(),
        false,
    );
    assert_eq!(
        fetch_output(result, None, Format::Markdown)
            .unwrap()
            .into_markdown(),
        "---\n---\n\nTitle\n=====\n# comment\n~~~\nbody\n~~~\t\n\n"
    );
}

#[tokio::test]
async fn an_empty_main_does_not_turn_the_site_footer_into_a_complete_source() {
    let server = mock_server_or_skip!("query::empty_main");
    let scout = scout_with_pages(&server, &["source.example"]).await;
    let url = "https://source.example/page";
    let html = "<title>Requested article</title><main><div hidden>Private</div></main><footer>About our catalog and the services we provide to our customers.</footer>";
    expect_get(&server, "/page", 3, body_ok(html, "text/html")).await;
    for args in [vec!["fetch", url], vec!["fetch", url, "--raw"]] {
        let output = scout.run_cli(args).await.unwrap();
        let (markdown, envelope) = output.emitted_formats(ExitCode::from(1));
        assert!(markdown.contains("main content") && markdown.contains("About our catalog"));
        assert!(!markdown.contains("Private"));
        assert_eq!(envelope["degraded_reasons"], json!(["EMPTY_MAIN"]));
    }
    let output = scout.run_cli(["fetch", url, "--evidence"]).await.unwrap();
    let evidence = &output.data()["evidence"];
    assert_eq!(evidence["quality"]["warnings"], json!(["EMPTY_MAIN"]));
    assert_eq!(evidence["citations"], json!([]));
    assert_eq!(evidence["citations_truncated"], false);
}

#[tokio::test]
async fn fetch_reports_interstitials_without_image_advice() {
    let server = mock_server_or_skip!("query::interstitials");
    let scout = scout_with_pages(&server, &["source.example"]).await;
    let url = "https://source.example/page";
    for (title, body, message) in [
        (
            "Amazon.com",
            "Click the button below to <a href='/'>continue shopping</a><footer>Conditions of Use</footer>",
            "Click the button below",
        ),
        (
            "Client Challenge",
            "A required part of this site couldn’t load. This may be due to a browser extension.",
            "required part",
        ),
        ("Notion", "This page couldn’t be found", "couldn’t be found"),
        ("404 您访问的页面找不到了_腾讯网", "404", "找不到了"),
        (
            "Preparing to download ...",
            "<a href='/hhs'>HHS Vulnerability Disclosure</a>",
            "HHS Vulnerability",
        ),
    ] {
        server.reset().await;
        let html =
            format!("<title>{title}</title><body><h1>{body}</h1><img src='/figure.png'></body>");
        expect_get(&server, "/page", 1, body_ok(html, "text/html")).await;
        let output = scout.run_cli(["fetch", url]).await.unwrap();
        let (stdout, envelope) = output.emitted_formats(ExitCode::from(1));
        assert!(
            stdout.contains(message)
                && stdout.contains("bot-check")
                && !stdout.contains("Save an image"),
            "{stdout}"
        );
        let reasons = envelope["degraded_reasons"].as_array().unwrap();
        assert!(
            reasons.contains(&json!("ACCESS_WALL")) && !reasons.contains(&json!("TEXT_IN_IMAGES")),
            "{envelope}"
        );
        assert_eq!(envelope["data"]["url"], url);
    }
}

#[tokio::test]
async fn source_fidelity_raw_json_keeps_decoded_input_before_markdown_conversion() {
    let server = mock_server_or_skip!("query::source_fidelity");
    let html = "<article hidden>秘密</article>\r\n<p> A  &amp; B </p><!-- note -->";
    let text = "---\r\n日本語  test\r\n...\r\n";
    let scout = scout_with_pages(&server, &["docs.example"]).await;
    for (path, content, mime) in [("/html", html, "text/html"), ("/text", text, "text/plain")] {
        mount_get(&server, path, body_ok(content, mime)).await;
        let url = format!("https://docs.example{path}");
        for flag in ["--json", "--evidence"] {
            let result = scout.run_cli(["fetch", &url, "--raw", flag]).await.unwrap();
            assert_eq!(result.data()["source"], content);
            let normal = scout.run_cli(["fetch", &url, flag]).await.unwrap();
            assert!(normal.data().get("source").is_none());
        }
    }
}
