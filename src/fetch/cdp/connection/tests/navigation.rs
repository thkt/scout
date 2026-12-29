use super::*;
use crate::fetch::cdp::connection::navigation::POST_LOAD_WAIT;

#[tokio::test]
async fn only_the_first_matching_document_can_use_the_downloaded_html() {
    let (mut client, mut peer) = pair().await;
    let url = ValidatedUrl::for_test("https://example.com/#section");
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        "text/html; charset=shift_jis".parse().unwrap(),
    );
    headers.insert("content-length", "500".parse().unwrap());
    client.initial_document = InitialDocument::new(url.as_url(), &headers, "本文".into());
    let navigate = client.navigate(&url, Instant::now() + CDP_TIMEOUT);
    let server = async {
        let navigation = navigation_request(&mut peer, json!({}), json!({})).await;
        for expected in ["Fetch.fulfillRequest", "Fetch.continueRequest"] {
            send(
                &mut peer,
                json!({"sessionId":"page","method":"Fetch.requestPaused",
                "params":{"requestId":expected,"resourceType":"Document",
                "request":{"method":"GET","url":"https://example.com/"}}}),
            )
            .await;
            let intercepted = receive(&mut peer, expected).await;
            if expected == "Fetch.fulfillRequest" {
                assert_eq!(intercepted["params"]["body"], STANDARD.encode("本文"));
                assert_eq!(
                    intercepted["params"]["responseHeaders"],
                    json!([{"name":"content-type","value":"text/html; charset=utf-8"}])
                );
            }
            reply(&mut peer, &intercepted, json!({})).await;
        }
        reply(&mut peer, &navigation, navigation_result()).await;
        for name in ["load", "settled"] {
            send(&mut peer, lifecycle(name, "main", "navigation")).await;
        }
        serve_dom(&mut peer, "<html>本文</html>").await;
    };
    let (html, ()) = drive(navigate, server).await;
    assert_eq!(html.unwrap(), "<html>本文</html>");
}

#[tokio::test]
async fn navigation_gates_subrequests_and_extracts_html_in_either_load_order() {
    for load_before_reply in [false, true] {
        let (mut client, mut peer) = pair().await;
        let url = ValidatedUrl::for_test("https://example.com");
        let navigate = client.navigate(&url, Instant::now() + CDP_TIMEOUT);
        let server = async {
            let navigation = navigation_request(
                &mut peer,
                json!({"extra":[1, {"nested":true}]}),
                json!(false),
            )
            .await;
            for (url, expected) in [
                ("https://example.com/script.js", "Fetch.continueRequest"),
                ("http://example.com/public", "Fetch.failRequest"),
                ("http://127.0.0.1/private", "Fetch.failRequest"),
                ("file:///etc/passwd", "Fetch.failRequest"),
            ] {
                send(&mut peer, json!({"sessionId": "page", "method": "Fetch.requestPaused", "params": {"requestId": "request", "request": {"url": url}}})).await;
                let intercepted = receive(&mut peer, expected).await;
                assert_eq!(intercepted["params"]["requestId"], "request");
                if expected == "Fetch.failRequest" {
                    assert_eq!(intercepted["params"]["errorReason"], "BlockedByClient");
                }
                reply(&mut peer, &intercepted, json!({})).await;
            }
            let load = json!({"sessionId": "page", "method": "Page.lifecycleEvent", "params": {"name": "load", "frameId": "main", "loaderId": "navigation"}});
            if load_before_reply {
                send(&mut peer, load.clone()).await;
                send(&mut peer, lifecycle("networkIdle", "main", "navigation")).await;
            }
            reply(&mut peer, &navigation, navigation_result()).await;
            if !load_before_reply {
                send(&mut peer, json!({"sessionId": "page", "method": "Page.lifecycleEvent", "params": {"name": "load", "frameId": "iframe", "loaderId": "navigation"}})).await;
                send(&mut peer, json!({"sessionId": "page", "method": "Page.lifecycleEvent", "params": {"name": "load", "frameId": "main", "loaderId": "old-loader"}})).await;
                assert!(
                    timeout(Duration::from_millis(25), peer.next())
                        .await
                        .is_err(),
                    "unrelated loads must not start DOM extraction"
                );
                send(&mut peer, load).await;
                send(&mut peer, lifecycle("networkIdle", "main", "navigation")).await;
            }
            serve_dom(&mut peer, "<html>rendered</html>").await;
        };
        let (html, ()) = drive(navigate, server).await;
        assert_eq!(html.unwrap(), "<html>rendered</html>");
    }
}

#[tokio::test]
async fn post_load_requests_are_checked_until_settled_or_network_idle() {
    for ready in ["settled", "networkIdle"] {
        check_post_load_requests(ready).await;
    }
}

async fn check_post_load_requests(ready: &str) {
    let (mut client, mut peer) = pair().await;
    let url = ValidatedUrl::for_test("https://example.com");
    let server = async {
        let navigation = navigation_request(&mut peer, json!({}), json!({})).await;
        for name in ["load", ready, "init", ready, "load"] {
            send(&mut peer, lifecycle(name, "main", "navigation")).await;
        }
        reply(&mut peer, &navigation, navigation_result()).await;
        send(&mut peer, lifecycle(ready, "iframe", "navigation")).await;
        send(&mut peer, lifecycle(ready, "main", "old")).await;
        send(
            &mut peer,
            lifecycle("networkAlmostIdle", "main", "navigation"),
        )
        .await;
        for (resource, command) in [
            ("https://example.com/posts", "Fetch.continueRequest"),
            ("http://127.0.0.1/private", "Fetch.failRequest"),
        ] {
            send(
                &mut peer,
                json!({"sessionId":"page", "method":"Fetch.requestPaused",
                "params":{"requestId":"late", "request":{"url":resource}}}),
            )
            .await;
            exchange(&mut peer, command, json!({})).await;
        }
        start_request(&mut peer, "Fetch").await;
        if ready == "settled" {
            end_request(&mut peer, "Fetch", "Network.loadingFailed").await;
            start_request(&mut peer, "XHR").await;
            end_request(&mut peer, "XHR", "Network.loadingFinished").await;
            start_request(&mut peer, "Script").await;
        }
        send(&mut peer, lifecycle(ready, "main", "navigation")).await;
        serve_dom(&mut peer, "<article>Late post</article>").await;
    };
    let (html, ()) = timeout(
        Duration::from_secs(2),
        drive(client.navigate(&url, Instant::now() + CDP_TIMEOUT), server),
    )
    .await
    .unwrap();
    assert_eq!(html.unwrap(), "<article>Late post</article>");
}

async fn start_request(peer: &mut Peer, kind: &str) {
    send(
        peer,
        json!({"sessionId":"page","method":"Network.requestWillBeSent",
        "params":{"requestId":kind,"type":kind}}),
    )
    .await;
}

async fn end_request(peer: &mut Peer, kind: &str, method: &str) {
    send(
        peer,
        json!({"sessionId":"page","method":method,"params":{"requestId":kind}}),
    )
    .await;
}

async fn settle_with_pending_api(peer: &mut Peer, kind: &str) {
    let navigation = navigation_request(peer, json!({}), json!({})).await;
    reply(peer, &navigation, navigation_result()).await;
    send(peer, lifecycle("load", "main", "navigation")).await;
    start_request(peer, kind).await;
    send(peer, lifecycle("settled", "main", "navigation")).await;
}

#[tokio::test]
async fn settled_with_a_pending_api_waits_for_text_even_after_the_response_arrives() {
    let (mut client, mut peer) = pair().await;
    let url = ValidatedUrl::for_test("https://example.com");
    let server = async {
        settle_with_pending_api(&mut peer, "XHR").await;
        exchange(
            &mut peer,
            "Runtime.evaluate",
            json!({"result":{"value":false}}),
        )
        .await;
        end_request(&mut peer, "XHR", "Network.loadingFinished").await;
        exchange(
            &mut peer,
            "Runtime.evaluate",
            json!({"result":{"value":true}}),
        )
        .await;
        serve_dom(&mut peer, "<article>Loaded</article>").await;
    };
    let (html, ()) = drive(client.navigate(&url, Instant::now() + CDP_TIMEOUT), server).await;
    assert_eq!(html.unwrap(), "<article>Loaded</article>");
}

#[tokio::test]
async fn a_stalled_body_probe_preserves_the_dom_reserve() {
    let (mut client, mut peer) = pair().await;
    let url = ValidatedUrl::for_test("https://example.com");
    let deadline = Instant::now() + Duration::from_secs(1);
    let server = async {
        settle_with_pending_api(&mut peer, "Fetch").await;
        let probe = receive(&mut peer, "Runtime.evaluate").await;
        let document = receive(&mut peer, "DOM.getDocument").await;
        reply(&mut peer, &probe, json!({"result":{"value":false}})).await;
        reply(&mut peer, &document, json!({"root":{"nodeId":1}})).await;
        exchange(
            &mut peer,
            "DOM.getOuterHTML",
            json!({"outerHTML":"<p>Available</p>"}),
        )
        .await;
    };
    let (html, ()) = timeout_at(deadline, drive(client.navigate(&url, deadline), server))
        .await
        .unwrap();
    assert_eq!(html.unwrap(), "<p>Available</p>");
}

#[tokio::test]
async fn a_page_without_network_idle_still_returns_its_dom() {
    let (mut client, mut peer) = pair().await;
    let url = ValidatedUrl::for_test("https://example.com");
    let server = async {
        let navigation = navigation_request(&mut peer, json!({}), json!({})).await;
        reply(&mut peer, &navigation, navigation_result()).await;
        let start = Instant::now();
        send(&mut peer, lifecycle("load", "main", "navigation")).await;
        serve_dom(&mut peer, "<p>Live feed</p>").await;
        assert!(start.elapsed() >= POST_LOAD_WAIT);
    };
    let (html, ()) = drive(client.navigate(&url, Instant::now() + CDP_TIMEOUT), server).await;
    assert_eq!(html.unwrap(), "<p>Live feed</p>");
}
