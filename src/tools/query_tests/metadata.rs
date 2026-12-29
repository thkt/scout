use super::*;

#[tokio::test]
async fn evidence_uses_article_metadata_and_distinguishes_a_subscription_cutoff() {
    let server = mock_server_or_skip!("evidence::restricted_article");
    let scout = scout_with_pages(&server, &["source.example"]).await;
    for (ending, expected) in [
        ("End of article", json!(["PAYWALL"])),
        (
            "Subscribe to continue reading",
            json!(["PAYWALL", "PARTIAL_CONTENT"]),
        ),
    ] {
        server.reset().await;
        let html = format!(
            r#"<meta charset="utf-8"><meta name="citation_doi"><meta name="article:published_time" content=" ">
            <meta name="description" content="Preview"><meta property="article:modified_time" content="2026-10-13">
            <script type="application/ld+json">invalid</script>
            <script type="application/ld+json">{{"@graph":[{{"@type":"Person"}},{{"@type":"NewsArticle","datePublished":"2026-10-01","isAccessibleForFree":"False"}}]}}</script>
            <p>{}</p><p>{ending}</p>"#,
            "本文".repeat(80)
        );
        expect_get(&server, "/article", 1, body_ok(html, "text/html")).await;
        let result = scout
            .run_cli([
                "fetch",
                "https://source.example/article",
                "--raw",
                "--evidence",
            ])
            .await
            .unwrap();
        let (_, output) = result.emitted_formats(ExitCode::from(1));
        let evidence = &output["data"]["evidence"];
        assert_eq!(evidence["provenance"]["published_at"], "2026-10-01");
        assert_eq!(evidence["provenance"]["modified_at"], "2026-10-13");
        assert_eq!(evidence["quality"]["warnings"], expected);
        assert_eq!(output["degraded_reasons"], expected);
    }
}

#[tokio::test]
async fn recovered_text_dates_and_access_status_belong_to_the_requested_article() {
    let server = mock_server_or_skip!("evidence::identity");
    let scout = scout_with_pages(&server, &["source.example"]).await;
    let other = json!({"@type":"Article","url":"/other","articleBody":"Wrong article. ".repeat(100),
        "datePublished":"2024-01-01","isAccessibleForFree":false});
    let requested = json!({"@type":"Article","mainEntityOfPage":{"@id":"/article#page"},
        "articleBody":"Requested article. ".repeat(10),"datePublished":"2026-01-02"});
    for scripts in [
        vec![json!({"@graph":[other, requested]})],
        vec![other.clone(), requested.clone()],
    ] {
        server.reset().await;
        let html = scripts
            .iter()
            .map(|data| format!(r#"<script type="application/ld+json">{data}</script>"#))
            .collect::<String>();
        let result = article_evidence(&server, &scout, html).await;
        let data = result.data();
        let body = data["markdown"].as_str().unwrap();
        assert!(body.contains("Requested article") && !body.contains("Wrong article"));
        assert_eq!(data["evidence"]["provenance"]["published_at"], "2026-01-02");
        assert_eq!(data["evidence"]["quality"]["warnings"], json!([]));
    }
}

#[tokio::test]
async fn evidence_recovers_json_ld_and_ignores_unrelated_or_malformed_scripts() {
    let server = mock_server_or_skip!("evidence::json_ld");
    let scout = scout_with_pages(&server, &["source.example"]).await;
    let text = "復元した記事本文。".repeat(30);
    let data = json!({"@type":"Article","articleBody":text,"datePublished":"2026-01-02"});
    let html = format!(
        r#"<script type="text/javascript">void 0</script>
        <script type="application/ld+json">invalid</script>
        <script type="application/ld+json">{data}</script><div id="root">Loading</div>"#
    );
    let result = article_evidence(&server, &scout, html).await;
    let data = result.data();
    assert!(data["markdown"].as_str().unwrap().contains(&text));
    let p = &data["evidence"]["provenance"];
    assert_eq!(p["extraction"], "json_ld");
    assert_eq!(p["render_attempted"], false);
    assert_eq!(p["published_at"], "2026-01-02");
}

#[tokio::test]
async fn content_range_requires_a_valid_incomplete_span() {
    let server = mock_server_or_skip!("evidence::range");
    let scout = scout_with_pages(&server, &["source.example"]).await;
    for (i, header) in [
        "bytes 0-2/4",
        "bytes 1-3/4",
        "bytes 4-7/*",
        "bytes 9-2/*",
        "bytes a-b/*",
        "bytes 0-2/3",
        "bytes 0-3/3",
        "bytes 2-1/4",
        "bytes 0-2/*",
        "bytes 0-2",
        "bytes */3",
        "invalid",
        "items 0-2/4",
    ]
    .iter()
    .enumerate()
    {
        let path = format!("/{i}");
        expect_get(
            &server,
            &path,
            1,
            body_ok("abc", "text/plain").insert_header("Content-Range", *header),
        )
        .await;
        let out = scout
            .run_cli([
                "fetch",
                &format!("https://source.example{path}"),
                "--evidence",
            ])
            .await
            .unwrap();
        assert_eq!(
            out.data()["evidence"]["quality"]["warnings"],
            if i < 3 {
                json!(["PARTIAL_CONTENT"])
            } else {
                json!([])
            }
        );
    }
}
