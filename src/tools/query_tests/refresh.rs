use super::*;

#[tokio::test]
async fn immediate_refresh_uses_the_final_base_and_keeps_the_requested_url() {
    let server = mock_server_or_skip!("refresh::article");
    let scout = scout_with_pages(&server, &["source.example"]).await;
    let url = "https://source.example/start";
    let target = "https://source.example/docs/current";
    mount_get(&server, "/start", redirect("/docs/index")).await;
    mount_get(
        &server,
        "/docs/index",
        body_ok(
            r#"<meta http-equiv="Refresh" content="0; URL='current'">"#,
            "text/html",
        ),
    )
    .await;
    mount_get(
        &server,
        "/docs/current",
        body_ok("Original article", "text/plain"),
    )
    .await;
    let out = scout.run_cli(["fetch", url, "--evidence"]).await.unwrap();
    let page = out.data();
    assert_eq!(page["url"], target);
    assert!(
        page["markdown"]
            .as_str()
            .unwrap()
            .contains("Original article")
    );
    let provenance = &page["evidence"]["provenance"];
    assert_eq!(provenance["requested_url"], url);
    assert_eq!(provenance["final_url"], target);
    assert!(out.degraded_reasons().is_empty());
}

#[tokio::test]
async fn immediate_refresh_checks_origin_after_resolving_the_document_base() {
    let server = mock_server_or_skip!("refresh::base");
    let scout = scout_with_pages(&server, &["source.example", "other.example"]).await;
    let url = "https://source.example/start";
    for (base, expected) in [
        ("/docs/", "https://source.example/docs/article"),
        ("//other.example/docs/", url),
    ] {
        server.reset().await;
        let html =
            format!("<base href='{base}'><meta http-equiv='refresh' content='0;url=article'>");
        mount_get(&server, "/start", body_ok(html, "text/html")).await;
        mount_get(&server, "/docs/article", body_ok("Article", "text/plain")).await;
        let out = scout.run_cli(["fetch", url, "--raw"]).await.unwrap();
        assert_eq!(out.data()["url"], expected);
    }
}

#[tokio::test]
async fn immediate_refresh_preserves_notices_and_never_replaces_readable_text() {
    let server = mock_server_or_skip!("refresh::notice");
    let mut scout = scout_with_pages(&server, &["source.example", "other.example"]).await;
    scout.config.fetch_timeout = Duration::from_millis(500);
    let url = "https://source.example/start";
    let notice = |value: &str| {
        body_ok(
            format!("<meta http-equiv='refresh' content='{value}'>"),
            "text/html",
        )
    };
    for value in [
        "2;url=/article",
        "0;url=//other.example/article",
        "0;url=/chain",
        "0;url=/missing",
        "0;url=/empty",
        "0;url=/bounce",
        "0;url=/slow",
    ] {
        server.reset().await;
        mount_get(&server, "/start", notice(value)).await;
        mount_get(&server, "/chain", notice("0;url=/article")).await;
        mount_get(
            &server,
            "/bounce",
            redirect("https://other.example/article"),
        )
        .await;
        mount_get(
            &server,
            "/slow",
            body_ok("Late article", "text/plain").set_delay(Duration::from_secs(3)),
        )
        .await;
        mount_get(&server, "/empty", body_ok(" ", "text/plain")).await;
        mount_get(&server, "/article", body_ok("Replacement", "text/plain")).await;
        let out = scout.run_cli(["fetch", url, "--evidence"]).await.unwrap();
        assert_eq!(out.data()["url"], url, "{value}");
        assert_eq!(
            out.data()["evidence"]["quality"]["warnings"],
            json!(["REDIRECT_NOTICE"]),
            "{value}"
        );
    }
    server.reset().await;
    mount_get(
        &server,
        "/start",
        body_ok(
            "<meta http-equiv='refresh' content='0;url=/article'><p>Existing text</p>",
            "text/html",
        ),
    )
    .await;
    mount_get(&server, "/article", body_ok("Replacement", "text/plain")).await;
    let out = scout.run_cli(["fetch", url, "--raw"]).await.unwrap();
    assert!(out.markdown().contains("Existing text"));
}
