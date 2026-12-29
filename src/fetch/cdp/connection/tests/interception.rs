use super::*;

#[tokio::test]
async fn short_budget_stops_saturated_dns_checks_without_releasing_requests() {
    let dns = |_: &str, _| async { pending().await };
    let (mut client, mut peer) = pair_with(Arc::new(dns)).await;
    let url = ValidatedUrl::for_test("https://example.com");
    let deadline = Instant::now() + Duration::from_secs(1);
    let server = async {
        let navigation = navigation_request(&mut peer, json!({}), json!({})).await;
        reply(&mut peer, &navigation, navigation_result()).await;
        send(&mut peer, lifecycle("load", "main", "navigation")).await;
        for id in 0..=MAX_CONCURRENT_CHECKS {
            send(&mut peer, json!({"sessionId":"page", "method":"Fetch.requestPaused",
                "params":{"requestId":id.to_string(),"request":{"url":"https://example.com/slow"}}})).await;
        }
        serve_dom(&mut peer, "<p>Available now</p>").await;
    };
    let (html, ()) = timeout_at(deadline, drive(client.navigate(&url, deadline), server))
        .await
        .unwrap();
    assert_eq!(html.unwrap(), "<p>Available now</p>");
}

#[tokio::test]
async fn missing_interception_ack_does_not_hold_navigation_or_snapshot_replies() {
    for early_load in [false, true] {
        let (mut client, mut peer) = pair().await;
        let url = ValidatedUrl::for_test("https://example.com");
        let deadline = Instant::now() + Duration::from_secs(1);
        let server = async {
            let navigation = navigation_request(&mut peer, json!({}), json!({})).await;
            if !early_load {
                reply(&mut peer, &navigation, navigation_result()).await;
            }
            send(&mut peer, lifecycle("load", "main", "navigation")).await;
            send(&mut peer, json!({"sessionId":"page","method":"Fetch.requestPaused","params":{"requestId":"late","request":{"url":"file:///dummy"}}})).await;
            let rejected = receive(&mut peer, "Fetch.failRequest").await;
            assert_eq!(rejected["params"]["requestId"], "late");
            if early_load {
                reply(&mut peer, &navigation, navigation_result()).await;
            }
            serve_dom(&mut peer, "<p>Available</p>").await;
        };
        let (html, ()) = timeout_at(deadline, drive(client.navigate(&url, deadline), server))
            .await
            .unwrap();
        assert_eq!(html.unwrap(), "<p>Available</p>");
    }
}

#[tokio::test]
async fn interception_errors_during_snapshot_are_still_reported() {
    let (mut client, mut peer) = pair().await;
    let url = ValidatedUrl::for_test("https://example.com");
    let deadline = Instant::now() + Duration::from_secs(1);
    let server = async {
        let navigation = navigation_request(&mut peer, json!({}), json!({})).await;
        reply(&mut peer, &navigation, navigation_result()).await;
        send(&mut peer, lifecycle("load", "main", "navigation")).await;
        send(&mut peer, json!({"sessionId":"page","method":"Fetch.requestPaused","params":{"requestId":"late","request":{"url":"https://example.com/late"}}})).await;
        let intercept = receive(&mut peer, "Fetch.continueRequest").await;
        receive(&mut peer, "DOM.getDocument").await;
        send(&mut peer, json!({"sessionId":"page","id":intercept["id"],"error":{"code":-32000,"message":"late error"}})).await;
    };
    let (result, ()) = drive(client.navigate(&url, deadline), server).await;
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("intercept execute failed")
    );
}

#[tokio::test]
async fn navigation_reports_interception_failure_after_navigate_reply() {
    let (mut client, mut peer) = pair().await;
    let url = ValidatedUrl::for_test("https://example.com");
    let server = async {
        let navigation = navigation_request(&mut peer, json!({}), json!({})).await;
        send(&mut peer, json!({"sessionId": "page", "method": "Fetch.requestPaused", "params": {"requestId": "r", "request": {"url": "https://example.com"}}})).await;
        let intercept = receive(&mut peer, "Fetch.continueRequest").await;
        reply(&mut peer, &navigation, navigation_result()).await;
        send(&mut peer, lifecycle("load", "main", "navigation")).await;
        send(&mut peer, lifecycle("networkIdle", "main", "navigation")).await;
        send(&mut peer, json!({"sessionId": "page", "id": intercept["id"], "error": {"code": -32000, "message": "interception failed"}})).await;
    };
    let (result, ()) = drive(client.navigate(&url, Instant::now() + CDP_TIMEOUT), server).await;
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("intercept execute failed")
    );
}

#[tokio::test]
async fn navigation_checks_subrequests_concurrently_before_allowing_them() {
    let barrier = Arc::new(Barrier::new(2));
    let dns = move |_: &str, _| {
        let barrier = barrier.clone();
        async move {
            barrier.wait().await;
            Ok(vec!["93.184.216.34".parse().unwrap()])
        }
    };
    let (mut client, mut peer) = pair_with(Arc::new(dns)).await;
    let url = ValidatedUrl::for_test("https://example.com");
    let navigate = client.navigate(&url, Instant::now() + CDP_TIMEOUT);
    let server = async {
        let navigation = navigation_request(&mut peer, json!({}), json!({})).await;
        send(&mut peer, json!({"sessionId": "page", "method": "Fetch.requestPaused", "params": {"requestId": "one", "request": {"url": "https://one.example/asset"}}})).await;
        send(&mut peer, json!({"sessionId": "page", "method": "Fetch.requestPaused", "params": {"requestId": "two", "request": {"url": "https://two.example/asset"}}})).await;
        exchange(&mut peer, "Fetch.continueRequest", json!({})).await;
        exchange(&mut peer, "Fetch.continueRequest", json!({})).await;
        reply(&mut peer, &navigation, navigation_result()).await;
        send(&mut peer, json!({"sessionId": "page", "method": "Page.lifecycleEvent", "params": {"name": "load", "frameId": "main", "loaderId": "navigation"}})).await;
        send(&mut peer, lifecycle("networkIdle", "main", "navigation")).await;
        serve_dom(&mut peer, "<p>Both assets loaded</p>").await;
    };
    let (html, ()) = drive(navigate, server).await;
    assert_eq!(html.unwrap(), "<p>Both assets loaded</p>");
}
