use crate::test_support::{
    get_route, https_fixture_client, json_ok, mock_server_or_skip, mount_get, try_spawn_mock_server,
};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use serde::ser::Error as _;

use super::query::to_data_value;
use super::test_helpers::*;
use super::*;
use crate::envelope::ErrorCode;
use crate::fetch::StaticDnsResolver;
use crate::fetch::converter::plain_text_result;
use serde_json::json;
use wiremock::matchers::{method, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn expect_auto_search(
    server: &MockServer,
    query: &str,
    response: ResponseTemplate,
    attempts: u64,
) {
    get_route("/")
        .and(query_param("q", query))
        .and(query_param_is_missing("search_lang"))
        .respond_with(response)
        .expect(attempts)
        .mount(server)
        .await;
}

#[tokio::test]
async fn search_returns_plain_url_list_and_exact_source_data() {
    for (query, sources, markdown) in [
        (
            "What is Rust?",
            json!([
                {"url":"https://rust-lang.org","title":"Rust","description":"snippet"},
                {"url":"https://doc.rust-lang.org","title":"Docs","description":"more"}
            ]),
            "https://rust-lang.org\nhttps://doc.rust-lang.org",
        ),
        (
            "foo",
            json!([{"url":"https://a.com","title":"A","description":"d"}]),
            "https://a.com",
        ),
        ("foo", json!([]), ""),
    ] {
        let Some(server) = try_spawn_mock_server("tools::search_results").await else {
            continue;
        };
        expect_auto_search(
            &server,
            query,
            json_ok(json!({"web":{"results":sources}})),
            1,
        )
        .await;
        let result = scout_with_brave(&server.uri())
            .run(cli_command(["search", query]))
            .await
            .unwrap();
        assert_eq!(result.markdown(), markdown);
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            json!({"data":{"query":query,"sources":sources},"degraded":false,"notes":[]})
        );
    }
}

fn emitted(result: CommandOutput, json_mode: bool, expected: ExitCode) -> String {
    let mut stdout = Vec::new();
    assert_eq!(
        crate::emit_success(result, json_mode, &mut stdout),
        expected
    );
    String::from_utf8(stdout).unwrap()
}

#[tokio::test]
async fn search_discards_empty_and_multiline_urls_from_stdout_and_json() {
    let server = mock_server_or_skip!("tools::multiline_search_urls");
    let first = json!({"url":"https://a.example/%0A", "title":"A\nB", "description":"first"});
    let second = json!({"url":"https://b.example/", "title":"B", "description":"last"});
    let empty = json!({"url":"", "title":"Empty URL", "description":""});
    let lf = json!({"url":"https://one.example/\nhttps://two.example/", "title":"one result"});
    let cr = json!({"url":"https://three.example/\rfour", "title":"CR"});
    let crlf = json!({"url":"https://five.example/\r\nsix", "title":"CRLF"});
    for (received, expected_sources, expected_stdout) in [
        (
            json!([first, lf, cr, crlf, second]),
            json!([first, second]),
            "https://a.example/%0A\nhttps://b.example/\n",
        ),
        (json!([lf]), json!([]), ""),
        (json!([empty]), json!([]), ""),
        (
            json!([empty, second, empty]),
            json!([second]),
            "https://b.example/\n",
        ),
    ] {
        server.reset().await;
        expect_auto_search(
            &server,
            "query",
            json_ok(json!({"web":{"results":received}})),
            1,
        )
        .await;
        let result = scout_with_brave(&server.uri())
            .run(cli_command(["search", "query"]))
            .await
            .unwrap();
        let envelope: serde_json::Value =
            serde_json::from_str(&emitted(result.clone(), true, ExitCode::SUCCESS)).unwrap();
        let stdout = emitted(result, false, ExitCode::SUCCESS);
        assert_eq!(envelope["data"]["sources"], expected_sources);
        assert_eq!(stdout, expected_stdout);
        server.verify().await;
    }
}

#[tokio::test]
async fn research_search_failure_is_distinct_from_successful_zero_results() {
    const WARNING: &str = "> Warning: Brave search failed; this is a degraded report, not a successful search with no results.\n\n";
    let server = mock_server_or_skip!("tools::research_search");
    let scout = scout_with_brave(&server.uri());
    let empty = json!({"web": {"results": []}});
    let unavailable = ResponseTemplate::new(503).set_body_json(&empty);
    for (query, depth, status, attempts) in [
        ("foo", 1, 503, 3),
        ("foo", 1, 200, 1),
        ("foo", 1, 401, 1),
        ("型安全 TypeScript", 3, 200, 1),
    ] {
        server.reset().await;
        let mut response = ResponseTemplate::new(status);
        if status != 401 {
            response = response.set_body_json(&empty);
        }
        expect_auto_search(&server, query, response, attempts).await;
        let result = scout
            .run(cli_command([
                "research",
                query,
                "--depth",
                &depth.to_string(),
            ]))
            .await;
        server.verify().await;
        if status == 401 {
            let err = result.unwrap_err();
            assert_eq!(err.exit_code(), 64);
            assert_eq!(err.error_kind(), ErrorCode::UsageError);
            let error: serde_json::Value = serde_json::from_str(&err.json_line()).unwrap();
            assert_eq!(error["error"]["code"], "USAGE_ERROR");
            assert_eq!(error["error"]["retryable"], false);
            assert!(error.get("data").is_none());
            continue;
        }
        let result = result.unwrap();
        let expected_exit = if status == 503 {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        };
        let data = json!({"query":query,"sources":[],"fetched_pages":[],"failed_urls":[]});
        let envelope: serde_json::Value =
            serde_json::from_str(&emitted(result.clone(), true, expected_exit)).unwrap();
        let prefix = if status == 503 {
            let note = "Brave search failed: Brave API server error (HTTP 503)";
            assert_eq!(
                envelope,
                json!({"data":data, "degraded":true, "degraded_reasons":["BRAVE_SEARCH_FAILED"], "notes":[note]})
            );
            WARNING
        } else {
            assert_eq!(envelope, json!({"data":data, "degraded":false, "notes":[]}));
            ""
        };
        assert_eq!(
            emitted(result, false, expected_exit),
            format!("{prefix}# Research: {query}\n\n## Sources\n\n(no results)\n")
        );
    }
    server.reset().await;
    expect_auto_search(&server, "foo", unavailable, 3).await;
    let err = scout.run(cli_command(["search", "foo"])).await.unwrap_err();
    server.verify().await;
    assert_eq!(err.error_kind(), ErrorCode::TempFailure);
    assert_eq!(err.exit_code(), 75);
}

#[test]
fn fetch_output_places_notes_before_shifted_headings() {
    const RAW: &str = "> Note: Readability extraction failed. Showing raw page conversion.\n\n";
    const DECODE: &str = "> Note: Character encoding could not be determined; the body is a best-effort decode and may be garbled.\n\n";
    for (raw, uncertain, prefix, input, expected) in [
        (
            false,
            false,
            &[][..],
            "# Title\n## Section\nContent",
            "### Title\n#### Section\nContent",
        ),
        (
            true,
            false,
            &[RAW],
            "# Raw Title\nBody",
            "### Raw Title\nBody",
        ),
        (false, true, &[DECODE], "# Title\nBody", "### Title\nBody"),
        (
            true,
            true,
            &[RAW, DECODE],
            "# Title\nBody",
            "### Title\nBody",
        ),
    ] {
        let page = FetchResult::for_test("https://example.com".into(), input.into(), raw)
            .with_decode_uncertain(uncertain);
        assert_eq!(
            format_fetch_output(&page),
            format!("{}{expected}", prefix.concat())
        );
    }
}

#[test]
fn fetch_output_truncates_long_content() {
    let result = FetchResult::for_test(
        "https://example.com".into(),
        format!("# Title\n{}", "x".repeat(150_000)),
        false,
    );
    let output = format_fetch_output(&result);
    assert!(
        output.len() < 150_000,
        "output should be truncated, got {} bytes",
        output.len()
    );
    assert!(
        output.contains("(truncated: showing"),
        "should include truncation message"
    );
    assert!(
        output.contains("### Title"),
        "headings should still be shifted"
    );
}

#[test]
fn fetch_output_truncated_inside_a_closed_fence_leaves_no_live_marker() {
    let filler = "x".repeat(80) + "\n";
    let markdown = format!(
        "# Title\n```\n---\nevil: true\n{}```\n",
        filler.repeat(1_300)
    );
    let result = FetchResult::for_test("https://example.com".into(), markdown, false);

    let output = format_fetch_output(&result);

    assert!(
        output.contains("(truncated: showing"),
        "output must actually be truncated for this scenario to be \
         meaningful, got:\n{output}"
    );
    assert!(
        !output.lines().any(|l| l == "---"),
        "a marker that survived verbatim only because its fence looked \
         closed must be re-neutralized once truncation removes that fence's \
         own closing delimiter, got output:\n{output}"
    );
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
    let err = to_data_value(&FailingSerialize, "fetch result").unwrap_err();
    assert_eq!(err.error_kind(), ErrorCode::Internal);
    assert_eq!(err.exit_code(), 70, "expected EX_SOFTWARE (70)");
    assert!(
        err.message().contains("failed to serialize fetch result"),
        "message should name the value, got: {}",
        err.message()
    );
}

#[tokio::test]
async fn fetch_shows_the_redirect_targets_announced_search_endpoint_and_research_omits_it() {
    let server = mock_server_or_skip!("query::announced_search");
    let initial = "https://start.example/start";
    let final_url = "https://docs.example/article";
    let endpoint = format!("https://DOCS.example:443/{}?q={{query}}", "x".repeat(500));
    let html = format!(
        r#"<html><head><title>Scout Test</title>
        <meta name="agent:endpoint" content="{endpoint}"><meta name="agent:method" content="GET">
        </head><body><nav>Site navigation</nav><article><h1>Scout Test</h1>
        <p>This article explains how to search the documentation. It contains enough prose
        for Readability to extract the article and discard the surrounding navigation.</p>
        </article></body></html>"#
    );
    mount_get(
        &server,
        "/start",
        ResponseTemplate::new(302).insert_header("Location", final_url),
    )
    .await;
    mount_get(
        &server,
        "/article",
        ResponseTemplate::new(200).set_body_raw(html, "text/html"),
    )
    .await;
    expect_auto_search(
        &server,
        "docs",
        json_ok(json!({
            "web":{"results":[{"url":initial,"title":"Scout Test"}]}
        })),
        1,
    )
    .await;
    let scout = ScoutBuilder {
        brave_endpoint: Some(server.uri()),
        fetch_http: Some(https_fixture_client(&server, &["start.example", "docs.example"]).await),
        dns: Some(Arc::new(StaticDnsResolver::public())),
        ..ScoutBuilder::with_secrets(&[("BRAVE_SEARCH_API_KEY", "test-key")])
    }
    .build();

    let title = "---\ntitle: \"Scout Test\"\n";
    let block = format!("{title}agent:\n  endpoint: \"{endpoint}\"\n  method: \"GET\"\n---\n\n");
    for raw in [false, true] {
        let result = scout
            .run(Command::Fetch(FetchParams {
                raw,
                ..FetchParams::for_test(initial)
            }))
            .await
            .unwrap();
        let data = result.data();
        assert_eq!(data["url"], final_url);
        assert!(result.degraded_reasons().is_empty());
        for markdown in [result.markdown(), data["markdown"].as_str().unwrap()] {
            assert!(markdown.starts_with(&block), "{markdown:?}");
            assert!(markdown.contains("This article explains"));
            assert_eq!(markdown.contains("Site navigation"), raw);
        }
    }

    let report = scout
        .run(cli_command(["research", "docs", "--depth", "1"]))
        .await
        .unwrap();
    let page = &report.data()["fetched_pages"][0];
    assert_eq!(page["url"], final_url);
    assert!(
        page["markdown"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{title}---\n\n"))
    );
    for markdown in [report.markdown(), page["markdown"].as_str().unwrap()] {
        assert!(!markdown.contains("agent:"));
        assert!(markdown.contains("This article explains"));
    }

    let requests = server.received_requests().await.unwrap();
    let paths: Vec<_> = requests.iter().map(|r| r.url.path()).collect();
    assert_eq!(
        paths,
        [
            "/start", "/article", "/start", "/article", "/", "/start", "/article"
        ]
    );
}

#[tokio::test]
async fn fetch_of_a_body_mislabeled_utf8_succeeds_flagged_decode_uncertain() {
    let server = mock_server_or_skip!("query::fetch_decode_uncertain");
    let mut body = b"<html><body><p>It\x92s a fine day, isn\x92t it? ".to_vec();
    body.extend_from_slice(
        b"\x93Quoted\x94 text and an \x97 em dash, with plenty more prose.</p></body></html>",
    );
    mount_get(
        &server,
        "/page",
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/html; charset=utf-8")
            .set_body_bytes(body),
    )
    .await;

    let addr = *server.address();
    let scout = scout_reaching(addr);

    let params = super::params::FetchParams::for_test(&format!(
        "http://scout-test.example:{}/page",
        addr.port()
    ));
    let output = scout.fetch(params).await.expect("fetch should succeed");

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
        format_fetch_output(&result),
        "---\n---\n\nTitle\n=====\n# comment\n~~~\nbody\n~~~\t\n\n"
    );
}

#[tokio::test]
async fn search_exits_124_when_brave_does_not_answer_within_the_search_timeout() {
    let server = mock_server_or_skip!("tools::search_timeout");
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
        .mount(&server)
        .await;

    let mut s = ScoutBuilder {
        brave_endpoint: Some(server.uri()),
        ..ScoutBuilder::with_secrets(&[("BRAVE_SEARCH_API_KEY", "test-key")])
    }
    .build();
    s.config.search_timeout = Duration::from_millis(200);
    let err = s
        .run(cli_command(["search", "rust"]))
        .await
        .expect_err("a slow Brave must trip the outer search_timeout");

    assert_eq!(err.message(), "Brave search timed out after 0s");
    assert_eq!(err.exit_code(), 124);
}

#[test]
fn fetch_byte_budget_includes_notes_and_chooses_the_last_complete_line() {
    for (raw, uncertain) in [(true, false), (false, true), (true, true)] {
        let render = |markdown: String| {
            let page = FetchResult::for_test("https://example.com".into(), markdown, raw)
                .with_decode_uncertain(uncertain);
            format_fetch_output(&page)
        };
        let notes = render(String::new());
        let room = MAX_FETCH_OUTPUT_BYTES - notes.len();
        let fill = "x".repeat(room - 1);
        for (body, kept) in [
            (format!("{fill}x"), format!("{fill}x")),
            (format!("{fill}xy"), String::new()),
            (format!("{fill}猫"), String::new()),
            (format!("{fill}\r\nend"), String::new()),
            (format!("{fill}\rend"), format!("{fill}\r")),
            (format!("ok\r\n{fill}"), "ok\r\n".into()),
        ] {
            let total = notes.len() + body.len();
            let mut expected = format!("{notes}{kept}");
            if total > MAX_FETCH_OUTPUT_BYTES {
                let shown = expected.len();
                expected.push_str(&format!("\n\n(truncated: showing {shown} / {total} bytes)"));
            }
            assert_eq!(render(body), expected);
        }
    }
}

#[tokio::test]
async fn auto_search_keeps_distinct_query_values_without_a_language_filter() {
    let server = mock_server_or_skip!("tools::japanese_search");
    Mock::given(method("GET"))
        .and(query_param_is_missing("search_lang"))
        .respond_with(json_ok(json!({"web":{"results":[
            {"url":"ftp://example.org/article","title":"FTP"},
            {"url":"/article","title":"Relative"},
            {"url":"http://example.org/article?id=1","title":"first"},
            {"url":"https://example.org/article?utm_source=feed&id=1","title":"duplicate"},
            {"url":"http://example.org:8080/article?id=2","title":"second"}
        ]}})))
        .mount(&server)
        .await;
    let result = scout_with_brave(&server.uri())
        .run(cli_command(["search", "Rust Kani 形式検証 使い方"]))
        .await
        .unwrap();
    assert_eq!(
        result.markdown(),
        "https://example.org/article?id=1\nhttps://example.org:8080/article?id=2"
    );
}

#[tokio::test]
async fn search_prefers_english_cloud_docs_and_removes_anthropic_spm() {
    let Some(server) = try_spawn_mock_server("tools::localized_search").await else {
        return;
    };
    let english = json!({"url":"https://docs.cloud.google.com/doc?id=1&hl=en","title":"English","description":"English snippet"});
    let japanese = json!({"url":"https://docs.cloud.google.com/doc?hl=ja&id=1","title":"日本語","description":"日本語の説明"});
    let extra = [
        "https://cloud.google.com/other?hl=ja",
        "https://docs.cloud.google.com/doc?hl=ja&id=2",
        "https://docs.cloud.google.com/doc?id=1&hl=fr",
        "https://other.example/doc?hl=ja&spm=1",
        "https://other.example/doc?hl=en&spm=1",
    ];
    for (first, later, section) in [
        (&japanese, &english, "engineering"),
        (&english, &japanese, "research"),
    ] {
        let article =
            format!("https://www.anthropic.com/{section}/demystifying-evals-for-ai-agents");
        let tracked = format!("{article}?spm=a2c6h.13046898.publish-article.12.4fe66ffaDTZza4");
        server.reset().await;
        let mut sources = vec![
            first.clone(),
            json!({"url":tracked,"title":"Article"}),
            later.clone(),
            json!({"url": article, "title":"duplicate"}),
            json!({"url": english["url"], "title":"Later English"}),
            json!({"url": japanese["url"], "title":"Later Japanese"}),
        ];
        sources.extend(extra.iter().map(|url| json!({"url":url,"title":"Other"})));
        expect_auto_search(
            &server,
            "evals",
            ResponseTemplate::new(200).set_body_json(json!({"web":{"results":sources}})),
            1,
        )
        .await;
        let result = ScoutBuilder {
            brave_endpoint: Some(server.uri()),
            dns: Some(Arc::new(StaticDnsResolver(Vec::new()))),
            ..ScoutBuilder::with_secrets(&[("BRAVE_SEARCH_API_KEY", "test-key")])
        }
        .build()
        .run(cli_command(["search", "evals"]))
        .await
        .unwrap();
        let data = result.data();
        assert_eq!(data["sources"][0], english);
        assert_eq!(data["sources"][1]["title"], "Article");
        let expected: Vec<_> = [english["url"].as_str().unwrap(), article.as_str()]
            .into_iter()
            .chain(extra)
            .collect();
        assert_eq!(result.markdown(), expected.join("\n"));
    }
}

#[tokio::test]
async fn confirmed_aliases_preserve_rank_and_refill_research_depth() {
    use wiremock::matchers::path;
    let server = mock_server_or_skip!("search::canonical");
    let host = "https://pages.example";
    let rows = [
        ("/article", "First title"),
        ("/article?read=full", "Full text"),
        ("/engineering/old", "First title"),
        ("/other", "First title"),
        ("/unavailable", "First title"),
        ("/old-link", "Redirect"),
        ("/target", "Redirect"),
        ("/engineering/guide", "Guide"),
        ("/research/guide/", ""),
        ("/current/setup", "New setup"),
        ("/old/setup", "Old setup"),
        ("/old/install", "Installer"),
        ("/new/install", "Installation"),
        ("/a/overview", "First title"),
        ("/b/overview", "Redirect"),
        ("/external/guide", "Syndicated"),
        ("/another/guide", "Reprint"),
        ("/solo?q=1", "Singleton"),
    ];
    let client = https_fixture_client(&server, &["pages.example"]).await;
    let scout = ScoutBuilder {
        brave_endpoint: Some(server.uri()),
        fetch_http: Some(client),
        dns: Some(Arc::new(StaticDnsResolver::public())),
        ..ScoutBuilder::with_secrets(&[("BRAVE_SEARCH_API_KEY", "test-key")])
    }
    .build();
    for cmd in ["search", "research"] {
        server.reset().await;
        let sources: Vec<_> = rows
            .iter()
            .map(|(path, title)| json!({"url":format!("{host}{path}"), "title":title}))
            .collect();
        expect_auto_search(
            &server,
            "evals",
            json_ok(json!({"web":{"results":sources}})),
            1,
        )
        .await;
        let html = |head: &str| {
            ResponseTemplate::new(200).set_body_raw(
                format!(
                    "<html><head>{head}</head><body><article><p>{}</p></article></body></html>",
                    "Readable article content. ".repeat(30)
                ),
                "text/html",
            )
        };
        for (route, count, response) in [
            (
                "/article",
                2,
                html("<link rel='canonical' href='/research/article'>"),
            ),
            (
                "/engineering/old",
                1,
                html("<base href='/research/'><link rel='alternate CANONICAL' href='article'>"),
            ),
            ("/other", 1, html("<link rel='canonical' href='/other'>")),
            ("/unavailable", 1, ResponseTemplate::new(503)),
            (
                "/old-link",
                1,
                ResponseTemplate::new(302).insert_header("Location", "/target"),
            ),
            ("/target", 2, html("")),
            (
                "/engineering/guide",
                1,
                html("<link rel='canonical' href='/docs/guide'>"),
            ),
            (
                "/research/guide/",
                1,
                html("<link rel='canonical' href='/docs/guide'>"),
            ),
            (
                "/old/setup",
                1,
                ResponseTemplate::new(302).insert_header("Location", "/current/setup"),
            ),
            ("/current/setup", 2, html("")),
            (
                "/old/install",
                1,
                ResponseTemplate::new(302).insert_header("Location", "/new/install"),
            ),
            ("/new/install", 2, html("")),
            (
                "/a/overview",
                1,
                ResponseTemplate::new(302).insert_header("Location", "/login"),
            ),
            (
                "/b/overview",
                1,
                ResponseTemplate::new(302).insert_header("Location", "/login"),
            ),
            ("/login", 2, html("<link rel='canonical' href='/login'>")),
            (
                "/external/guide",
                1,
                html("<link rel='canonical' href='https://other.example/guide'>"),
            ),
            (
                "/another/guide",
                1,
                html("<link rel='canonical' href='https://other.example/guide'>"),
            ),
            ("/solo", 0, html("")),
        ] {
            Mock::given(method("GET"))
                .and(path(route))
                .respond_with(response)
                .expect(count)
                .mount(&server)
                .await;
        }
        let mut args = vec![cmd, "evals"];
        if cmd == "research" {
            args.extend(["--depth", "2"]);
        }
        let result = scout.run(cli_command(args)).await.unwrap();
        let data = result.data();
        let urls: Vec<_> = data["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["url"].as_str().unwrap())
            .collect();
        let expected = [
            "/article",
            "/other",
            "/unavailable",
            "/old-link",
            "/engineering/guide",
            "/current/setup",
            "/old/install",
            "/a/overview",
            "/b/overview",
            "/external/guide",
            "/another/guide",
            "/solo?q=1",
        ]
        .map(|path| format!("{host}{path}"));
        assert_eq!(urls, expected);
        assert_eq!(data["sources"][0]["title"], "First title");
        if cmd == "research" {
            let pages = data["fetched_pages"].as_array().unwrap();
            assert_eq!(pages.len(), 2);
            assert_eq!(pages[1]["url"], expected[1]);
            assert_eq!(data["failed_urls"], json!([]));
        } else {
            assert_eq!(result.markdown(), expected.join("\n"));
        }
        server.verify().await;
    }
}

#[tokio::test]
async fn optional_canonical_check_at_command_deadline_keeps_search_results() {
    let server = mock_server_or_skip!("tools::canonical_timeout");
    let urls = [
        "https://pages.example/article",
        "https://pages.example/article?read=full",
    ];
    let sources: Vec<_> = urls
        .iter()
        .map(|url| json!({"url":url,"title":"Same title"}))
        .collect();
    expect_auto_search(
        &server,
        "aliases",
        json_ok(json!({"web":{"results":sources}})),
        1,
    )
    .await;
    get_route("/article")
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(10)))
        .expect(2)
        .mount(&server)
        .await;
    let mut scout = ScoutBuilder {
        brave_endpoint: Some(server.uri()),
        fetch_http: Some(https_fixture_client(&server, &["pages.example"]).await),
        dns: Some(Arc::new(StaticDnsResolver::public())),
        ..ScoutBuilder::with_secrets(&[("BRAVE_SEARCH_API_KEY", "test-key")])
    }
    .build();
    scout.config.search_timeout = Duration::from_millis(300);
    let result = scout.run(cli_command(["search", "aliases"])).await.unwrap();
    assert_eq!(result.markdown(), urls.join("\n"));
    server.verify().await;
}
