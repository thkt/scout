use super::*;
use wiremock::matchers::body_partial_json;

async fn expect_auto_search(
    server: &MockServer,
    query: &str,
    response: ResponseTemplate,
    attempts: u64,
) {
    let route = any_path("POST").and(body_partial_json(json!({"search_queries":[query]})));
    expect_route(server, route, attempts, response).await;
}

async fn expect_search_results(server: &MockServer, query: &str, rows: impl serde::Serialize) {
    let mut rows = json!(rows);
    for row in rows.as_array_mut().unwrap() {
        row["excerpts"] = json!([row["description"].as_str().unwrap_or_default()]);
    }
    expect_auto_search(server, query, json_ok(json!({"results":rows})), 1).await;
}

#[tokio::test]
async fn search_keeps_complete_source_rows_and_emits_one_url_per_line() {
    let server = mock_server_or_skip!("tools::multiline_search_urls");
    let first = json!({"url":"https://a.example/%0A", "title":"A\nB", "description":"first"});
    let second = json!({"url":"https://b.example/", "title":"B", "description":"last"});
    let empty = json!({"url":"", "title":"Empty URL", "description":""});
    let lf = json!({"url":"https://one.example/\nhttps://two.example/", "title":"one result"});
    let cr = json!({"url":"https://three.example/\rfour", "title":"CR"});
    let crlf = json!({"url":"https://five.example/\r\nsix", "title":"CRLF"});
    let rust = json!({"url":"https://rust-lang.org","title":"Rust","description":"snippet"});
    let docs = json!({"url":"https://doc.rust-lang.org","title":"Docs","description":"more"});
    let simple = json!({"url":"https://a.com","title":"A","description":"d"});
    let scout = scout_with_parallel(&server.uri());
    for (query, received, kept) in [
        ("What is Rust?", json!([rust, docs]), vec![&rust, &docs]),
        ("foo", json!([simple]), vec![&simple]),
        ("foo", json!([]), vec![]),
        (
            "query",
            json!([first, lf, cr, crlf, second]),
            vec![&first, &second],
        ),
        ("query", json!([lf]), vec![]),
        ("query", json!([empty]), vec![]),
        ("query", json!([empty, second, empty]), vec![&second]),
    ] {
        server.reset().await;
        expect_search_results(&server, query, received).await;
        let result = scout.run_cli(["search", query]).await.unwrap();
        let urls: Vec<_> = kept
            .iter()
            .map(|row| row["url"].as_str().unwrap())
            .collect();
        let markdown = urls.join("\n");
        assert_eq!(result.markdown(), markdown);
        let expected = json!({"data":{"query":query,"queries":[query],"sources":kept},"degraded":false,"notes":[]});
        let (stdout, envelope) = result.emitted_formats(ExitCode::SUCCESS);
        assert_eq!(envelope, expected);
        assert_eq!(
            stdout,
            if markdown.is_empty() {
                String::new()
            } else {
                format!("{markdown}\n")
            }
        );
        server.verify().await;
    }
}

#[tokio::test]
async fn search_exits_124_when_parallel_does_not_answer_within_the_search_timeout() {
    let server = mock_server_or_skip!("tools::search_timeout");
    expect_route(&server, any_path("POST"), .., ok_after_secs(30)).await;

    let mut s = ScoutBuilder::with_parallel_endpoint(server.uri()).build();
    s.config.search_timeout = Duration::from_millis(200);
    let err = s
        .run_cli(["search", "rust"])
        .await
        .expect_err("a slow Parallel must trip the outer search_timeout");

    assert_eq!(err.message(), "search timed out after 0s");
    assert_eq!(err.error_kind().exit_code(), 124);
}

#[tokio::test]
async fn auto_search_keeps_distinct_query_values_without_a_language_filter() {
    let server = mock_server_or_skip!("tools::japanese_search");
    let query = "Rust Kani 形式検証 使い方";
    expect_search_results(
        &server,
        query,
        json!([
            {"url":"ftp://example.org/article","title":"FTP"},
            {"url":"/article","title":"Relative"},
            {"url":"http://example.org/article?id=1","title":"first"},
            {"url":"https://example.org/article?utm_source=feed&id=1","title":"duplicate"},
            {"url":"http://example.org:8080/article?id=2","title":"second"},
            {"url":"https://example.org/bare?","title":"empty query first"},
            {"url":"https://example.org/bare","title":"absent query second"},
            {"url":"https://example.org/raw?x=%2f&&q=a+b","title":"raw spelling"},
            {"url":"https://example.org/raw?UTM_ID=1&x=%2f&&q=a+b","title":"tracking duplicate"}
        ]),
    )
    .await;
    let result = scout_with_parallel(&server.uri())
        .run_cli(["search", query])
        .await
        .unwrap();
    assert_eq!(
        result.markdown(),
        "https://example.org/article?id=1\nhttps://example.org:8080/article?id=2\nhttps://example.org/bare?\nhttps://example.org/raw?x=%2f&&q=a+b"
    );
}

#[tokio::test]
async fn search_prefers_english_cloud_docs_and_removes_anthropic_spm() {
    let server = mock_server_or_skip!("tools::localized_search");
    let english = json!({"url":"https://docs.cloud.google.com/doc?id=1&hl=en","title":"English","description":"English snippet"});
    let japanese = json!({"url":"https://docs.cloud.google.com/doc?hl=ja&id=1","title":"日本語","description":"日本語の説明"});
    let mut encoded_japanese = japanese.clone();
    encoded_japanese["url"] = json!("https://docs.cloud.google.com/doc?%68l=ja&id=1");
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
        (&encoded_japanese, &english, "encoded"),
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
        expect_search_results(&server, "evals", &sources).await;
        let result = ScoutBuilder {
            dns: Some(Arc::new(StaticDnsResolver(Vec::new()))),
            ..ScoutBuilder::with_parallel_endpoint(server.uri())
        }
        .build()
        .run_cli(["search", "evals"])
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
async fn canonical_dedup_preserves_requested_cloud_docs_language_and_rank() {
    let server = mock_server_or_skip!("tools::cloud_canonical");
    let scout = scout_with_pages(&server, &["docs.cloud.google.com"]).await;
    let fr = json!({"url":"https://docs.cloud.google.com/guide?hl=fr","title":"French"});
    let ja = json!({"url":"https://docs.cloud.google.com/guide?hl=ja","title":"Japanese"});
    let en = json!({"url":"https://docs.cloud.google.com/guide?hl=en","title":"English"});
    let alias = json!({"url":"https://docs.cloud.google.com/old","title":"Japanese"});
    let other = json!({"url":"https://other.example/news","title":"News"});
    for (lang, rows, expected) in [
        ("auto", [&fr, &other, &ja, &en], &fr),
        ("en", [&fr, &other, &ja, &en], &en),
        ("ja", [&fr, &other, &ja, &en], &ja),
        ("ja", [&fr, &other, &ja, &alias], &ja),
        ("ja", [&fr, &other, &alias, &ja], &ja),
        ("ja", [&alias, &other, &fr, &ja], &ja),
    ] {
        server.reset().await;
        expect_search_results(&server, "term", rows).await;
        mount_get(
            &server,
            "/guide",
            body_ok("<link rel='canonical' href='/guide'>", "text/html"),
        )
        .await;
        if rows.contains(&&alias) {
            mount_get(&server, "/old", redirect("/guide?hl=ja")).await;
        }
        let result = scout
            .run_cli(["search", "term", "--lang", lang])
            .await
            .unwrap();
        assert_eq!(
            result.markdown(),
            format!(
                "{}\nhttps://other.example/news",
                expected["url"].as_str().unwrap()
            )
        );
        assert_eq!(result.data()["sources"][0]["title"], expected["title"]);
    }
}

#[tokio::test]
async fn search_keeps_the_highest_ranked_alias_and_the_next_distinct_source() {
    let server = mock_server_or_skip!("tools::search_candidates");
    let first = "https://pages.example/guide?highlight=term";
    let second = "https://pages.example/guide";
    let third = "https://other.example/reference";
    expect_search_results(
        &server,
        "term",
        json!([
            {"url":first,"title":"Guide","description":"first"},
            {"url":second,"title":"Other title","description":"second"},
            {"url":third,"title":"Reference","description":"third"}
        ]),
    )
    .await;
    mount_get(
        &server,
        "/guide",
        body_ok("<link rel='canonical' href='/guide'>", "text/html"),
    )
    .await;
    let scout = scout_with_pages(&server, &["pages.example"]).await;
    let result = scout.run_cli(["search", "term"]).await.unwrap();
    assert_eq!(result.markdown(), format!("{first}\n{third}"));
    assert_eq!(result.data()["sources"][0]["description"], "first");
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
    expect_search_results(&server, "aliases", &sources).await;
    expect_get(&server, "/article", 2, ok_after_secs(10)).await;
    let mut scout = scout_with_pages(&server, &["pages.example"]).await;
    scout.config.search_timeout = Duration::from_millis(300);
    let result = scout.run_cli(["search", "aliases"]).await.unwrap();
    assert_eq!(result.markdown(), urls.join("\n"));
    server.verify().await;
}

#[tokio::test]
async fn confirmed_aliases_preserve_rank_and_distinct_paths() {
    let server = mock_server_or_skip!("search::canonical");
    let host = "https://pages.example";
    let rows = [
        ("/article", "First title", true),
        ("/article?read=full", "Full text", false),
        ("/engineering/old", "First title", true),
        ("/other", "First title", true),
        ("/unavailable", "First title", true),
        ("/old-link", "Redirect", true),
        ("/target", "Redirect", false),
        ("/engineering/guide", "Guide", true),
        ("/research/guide/", "", true),
        ("/current/setup", "New setup", true),
        ("/old/setup", "Old setup", false),
        ("/old/install", "Installer", true),
        ("/new/install", "Installation", false),
        ("/a/overview", "First title", true),
        ("/b/overview", "Redirect", true),
        ("/external/guide", "Syndicated", true),
        ("/another/guide", "Reprint", true),
        ("/solo?q=1", "Singleton", true),
    ];
    let expected: Vec<_> = rows
        .iter()
        .filter(|(_, _, retained)| *retained)
        .map(|(path, _, _)| format!("{host}{path}"))
        .collect();
    let sources =
        rows.map(|(path, title, _)| json!({"url":format!("{host}{path}"), "title":title}));
    let scout = scout_with_pages(&server, &["pages.example"]).await;

    expect_search_results(&server, "evals", &sources).await;
    let html = |head: &str| {
        body_ok(
            format!(
                "<html><head>{head}</head><body><article><p>{}</p></article></body></html>",
                "Readable article content. ".repeat(30)
            ),
            "text/html",
        )
    };
    let canonical = |url: &str| html(&format!("<link rel='canonical' href='{url}'>"));
    for (route, count, response) in [
        ("/article", 2, canonical("/research/article")),
        (
            "/engineering/old",
            1,
            html("<base href='/research/'><link rel='alternate CANONICAL' href='article'>"),
        ),
        ("/other", 1, canonical("/other")),
        ("/unavailable", 1, ResponseTemplate::new(503)),
        ("/old-link", 1, redirect("/target")),
        ("/target", 2, html("")),
        ("/engineering/guide", 1, canonical("/docs/guide")),
        ("/research/guide/", 1, canonical("/docs/guide")),
        ("/old/setup", 1, redirect("/current/setup")),
        ("/current/setup", 2, html("")),
        ("/old/install", 1, redirect("/new/install")),
        ("/new/install", 2, html("")),
        ("/a/overview", 1, redirect("/login")),
        ("/b/overview", 1, redirect("/login")),
        ("/login", 2, canonical("/login")),
        (
            "/external/guide",
            1,
            canonical("https://other.example/guide"),
        ),
        (
            "/another/guide",
            1,
            canonical("https://other.example/guide"),
        ),
        ("/solo", 0, html("")),
    ] {
        expect_get(&server, route, count, response).await;
    }
    let result = scout.run_cli(["search", "evals"]).await.unwrap();
    assert_eq!(result.data()["sources"][0]["title"], "First title");
    assert_eq!(result.markdown(), expected.join("\n"));
    server.verify().await;
}

#[tokio::test]
async fn invalid_query_and_objective_combinations_are_usage_errors_before_any_request() {
    let server = mock_server_or_skip!("tools::search_input_errors");
    let scout = scout_with_parallel(&server.uri());
    let long = "a".repeat(4_001);
    let fitting = "猫".repeat(4_000);
    for (args, message) in [
        (
            vec!["search", "words", "-"],
            Some("`-` reads a single query from stdin and cannot be combined with other queries"),
        ),
        (
            vec!["search", "words", "--objective", " "],
            Some("--objective is empty"),
        ),
        (
            vec!["search", "words", "--objective", &long],
            Some("--objective exceeds 4000 characters"),
        ),
        (vec!["search", "words", "--objective", &fitting], None),
    ] {
        server.reset().await;
        let expected = u64::from(message.is_none());
        expect_auto_search(&server, "words", json_ok(json!({"results":[]})), expected).await;
        let result = scout.run_cli(args).await;
        if let Some(message) = message {
            result
                .unwrap_err()
                .assert_diagnostic(ErrorCode::UsageError, message, None);
            checked_requests(&server, 0).await;
        } else {
            result.unwrap();
            let request = &checked_requests(&server, 1).await[0];
            let payload: serde_json::Value = request.body_json().unwrap();
            assert_eq!(payload["objective"], fitting);
        }
    }
}
