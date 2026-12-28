use super::*;
use crate::fetch::ssrf::StaticDnsResolver;
use futures_util::poll;
use std::assert_matches;
use std::future::Future;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::Barrier;
use tokio::time::{advance, timeout, timeout_at};
use tokio_tungstenite::accept_async;

pub(super) fn fixture_response(event: &PausedRequest) -> Option<Value> {
    use crate::test_support::BROWSER_FIXTURE;

    BROWSER_FIXTURE
        .try_with(|(url, html)| {
            assert_eq!(&event.request.url, url);
            json!({
                "requestId": event.request_id,
                "responseCode": 200,
                "responseHeaders": [{"name": "Content-Type", "value": "text/html; charset=utf-8"}],
                "body": STANDARD.encode(html),
            })
        })
        .ok()
}

type Peer = WebSocketStream<TcpStream>;

async fn announced_listener() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let announcement =
        format!("test $scope=note $level=note $msg=\"server running\" address={addr}\n");
    (listener, announcement)
}

#[tokio::test(start_paused = true)]
async fn announcement_deadline_ends_before_the_websocket_handshake() {
    let (listener, announcement) = announced_listener().await;
    let connect = Connection::from_announcement(
        announcement.as_bytes(),
        false,
        Arc::new(StaticDnsResolver::public()),
    );
    tokio::pin!(connect);
    let peer = tokio::select! {
        result = &mut connect => panic!("handshake completed before peer accepted: {:?}", result.err()),
        accepted = listener.accept() => accepted.unwrap().0,
    };
    advance(CDP_TIMEOUT + Duration::from_secs(1)).await;
    assert!(poll!(&mut connect).is_pending());
    drop(peer);
    assert_matches!(connect.await.err(), Some(BrowserError::ProcessFailed(_)));
}

async fn drive<A, B>(client: impl Future<Output = A>, peer: impl Future<Output = B>) -> (A, B) {
    timeout(Duration::from_secs(5), async { tokio::join!(client, peer) })
        .await
        .expect("client and peer must finish the protocol exchange")
}

async fn pair() -> (Connection, Peer) {
    pair_with(Arc::new(StaticDnsResolver::public())).await
}

async fn pair_with(resolver: Arc<dyn DnsResolver>) -> (Connection, Peer) {
    let (listener, announcement) = announced_listener().await;
    let client = Connection::from_announcement(announcement.as_bytes(), true, resolver);
    let server = async {
        let (stream, _) = listener.accept().await.unwrap();
        accept_async(stream).await.unwrap()
    };
    let (client, server) = tokio::join!(client, server);
    (client.unwrap(), server)
}

async fn receive(peer: &mut Peer, method: &str) -> Value {
    let message = peer.next().await.unwrap().unwrap();
    let value: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
    assert_eq!(value["method"], method);
    value
}

async fn send(peer: &mut Peer, value: Value) {
    peer.send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}

async fn reply(peer: &mut Peer, request: &Value, result: Value) {
    let mut response = json!({"id": request["id"], "result": result});
    if let Some(session) = request.get("sessionId") {
        response["sessionId"] = session.clone();
    }
    send(peer, response).await;
}

async fn exchange(peer: &mut Peer, method: &str, result: Value) {
    let request = receive(peer, method).await;
    reply(peer, &request, result).await;
}

#[test]
fn replies_and_known_events_decode_and_a_paused_event_without_its_request_is_rejected() {
    let reply: Envelope = serde_json::from_value(json!({"id": 1, "result": {}})).unwrap();
    assert_matches!(reply, Envelope::Reply(Reply { id: 1, .. }));
    let event: Envelope = serde_json::from_value(json!({"method": "Fetch.requestPaused", "sessionId": "s", "params": {"requestId": "r", "request": {"url": "https://example.com"}}})).unwrap();
    assert_matches!(event, Envelope::Event(_, Event::Paused(_)));
    assert!(serde_json::from_value::<Envelope>(json!({"sessionId": "page", "method": "Page.frameStartedLoading", "params": {"frameId": "frame"}})).is_ok());
    assert!(serde_json::from_value::<Envelope>(json!({"method": "DOM.documentUpdated"})).is_ok());
    assert!(
        serde_json::from_value::<Envelope>(
            json!({"method": "Fetch.requestPaused", "params": {"requestId": "r"}})
        )
        .is_err()
    );
}

#[test]
fn envelope_selection_preserves_wire_shapes_and_error_text() {
    for (text, expected) in [
        (r#"{"id":1,"method":"Fetch.requestPaused"}"#, "reply"),
        (
            r#"[null,"Page.lifecycleEvent",["load","f","l"]]"#,
            "root load f l",
        ),
        (r#"["s","Inspector.targetCrashed",42]"#, "s detached"),
        (r#"{"method":"DOM.updated","params":[1,2]}"#, "root other"),
        (
            r#"{"method":"Inspector.detached","params":{"unexpected":true}}"#,
            "root detached",
        ),
        (
            r#"{"method":"Page.lifecycleEvent","params":{"name":"before","name":"load","frameId":"f","loaderId":"l"}}"#,
            "root load f l",
        ),
        (r#"{"method":"Fetch.requestPaused","params":{}}"#, "invalid"),
        (
            r#"{"method":"unknown","method":"Inspector.detached"}"#,
            "invalid",
        ),
        (r#"{"method":"unknown","sessionId":true}"#, "invalid"),
    ] {
        let actual = match serde_json::from_str::<Envelope>(text) {
            Ok(Envelope::Reply(_)) => "reply".to_owned(),
            Ok(Envelope::Event(session, event)) => {
                let kind = match event {
                    Event::Lifecycle(e) => format!("{} {} {}", e.name, e.frame_id, e.loader_id),
                    Event::Detached => "detached".into(),
                    Event::Other => "other".into(),
                    Event::ApiStarted(_) | Event::RequestEnded(_) | Event::Paused(_) => {
                        panic!("unexpected request event")
                    }
                };
                format!("{} {kind}", session.as_deref().unwrap_or("root"))
            }
            Err(error) => {
                assert_eq!(
                    error.to_string(),
                    "data did not match any variant of untagged enum Envelope",
                    "{text}"
                );
                "invalid".into()
            }
        };
        assert_eq!(actual, expected, "{text}");
    }
}

fn navigation_result() -> Value {
    json!({"frameId": "main", "loaderId": "navigation"})
}

async fn navigation_request(peer: &mut Peer, page_ack: Value, lifecycle_ack: Value) -> Value {
    let create = receive(peer, "Target.createTarget").await;
    assert_eq!(create["params"]["url"], "about:blank");
    reply(peer, &create, json!({"targetId": "target"})).await;
    let attach = receive(peer, "Target.attachToTarget").await;
    assert_eq!(
        attach["params"],
        json!({"targetId":"target","flatten":true})
    );
    reply(peer, &attach, json!({"sessionId": "page"})).await;
    exchange(peer, "Page.enable", page_ack).await;
    exchange(peer, "Network.enable", json!({})).await;
    exchange(peer, "Page.setLifecycleEventsEnabled", lifecycle_ack).await;
    let enable = receive(peer, "Fetch.enable").await;
    assert_eq!(
        enable["params"]["patterns"],
        json!([{"urlPattern":"*","requestStage":"Request"}])
    );
    reply(peer, &enable, json!({})).await;
    receive(peer, "Page.navigate").await
}

fn lifecycle(name: &str, frame: &str, loader: &str) -> Value {
    json!({"sessionId": "page", "method": "Page.lifecycleEvent",
        "params": {"name": name, "frameId": frame, "loaderId": loader}})
}

async fn serve_dom(peer: &mut Peer, html: &str) {
    let document = receive(peer, "DOM.getDocument").await;
    assert_eq!(document["params"], json!({"depth":0}));
    reply(peer, &document, json!({"root":{"nodeId":1}})).await;
    let outer = receive(peer, "DOM.getOuterHTML").await;
    assert_eq!(outer["params"], json!({"nodeId":1}));
    reply(peer, &outer, json!({"outerHTML":html})).await;
}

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
async fn replies_from_other_sessions_are_ignored_and_pings_are_answered() {
    let (mut client, mut peer) = pair().await;
    client.session = Some("page".into());
    let command = client.command::<Value>("Page.enable", json!({}), true);
    let server = async {
        let request = receive(&mut peer, "Page.enable").await;
        assert_eq!(request["sessionId"], "page");
        send(
            &mut peer,
            json!({"id": request["id"], "sessionId": "other", "result": {"wrong": true}}),
        )
        .await;
        send(&mut peer, json!({"sessionId": "other", "method": "Fetch.requestPaused", "params": {"requestId": "r", "request": {"url": "https://example.com"}}})).await;
        peer.send(Message::Ping(vec![1, 2].into())).await.unwrap();
        assert_matches!(peer.next().await.unwrap().unwrap(), Message::Pong(_));
        reply(&mut peer, &request, json!({"correct": true})).await;
    };
    let (result, ()) = drive(command, server).await;
    assert_eq!(result.unwrap(), json!({"correct": true}));
}

#[tokio::test]
async fn command_result_missing_a_required_field_is_an_error_naming_it() {
    let (mut client, mut peer) = pair().await;
    let command = client.command::<Target>("Target.createTarget", json!({}), false);
    let server = exchange(&mut peer, "Target.createTarget", json!({}));
    let (result, ()) = drive(command, server).await;
    assert!(result.err().unwrap().to_string().contains("targetId"));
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

#[tokio::test]
async fn ordinary_command_rejects_invalid_frames() {
    for (frame, error) in [
        (Message::Text("not json".into()), "CDP invalid message:"),
        (
            Message::Binary(vec![0].into()),
            "CDP expected a text message",
        ),
    ] {
        let (mut client, mut peer) = pair().await;
        client.session = Some("page".into());
        let command = client.command::<Value>("Target.createTarget", json!({}), false);
        let server = async move {
            let request = receive(&mut peer, "Target.createTarget").await;
            assert!(!request.as_object().unwrap().contains_key("sessionId"));
            peer.send(frame).await.unwrap();
        };
        let (result, ()) = tokio::join!(command, server);
        assert!(result.unwrap_err().to_string().contains(error));
    }
}

#[tokio::test]
async fn setup_acknowledgements_require_a_result_and_prefer_command_errors() {
    for (fields, expected) in [
        (json!({}), "CDP Page.enable: missing result"),
        (json!({"result": null}), "CDP Page.enable: missing result"),
        (
            json!({"result": {}, "error": {"code": 7}}),
            r#"CDP Page.enable: {"code":7}"#,
        ),
    ] {
        let (mut client, mut peer) = pair().await;
        client.session = Some("page".into());
        let command = client.command::<IgnoredAny>("Page.enable", json!({}), true);
        let server = async {
            let request = receive(&mut peer, "Page.enable").await;
            let mut response = fields;
            response["id"] = request["id"].clone();
            response["sessionId"] = request["sessionId"].clone();
            send(&mut peer, response).await;
        };
        let (result, ()) = tokio::join!(command, server);
        assert_matches!(result, Err(BrowserError::ProcessFailed(message)) if message == expected);
    }
}

#[test]
fn command_result_structs_accept_positional_rows_and_name_missing_fields() {
    let target: Target = serde_json::from_value(json!(["t"])).unwrap();
    let session: Session = serde_json::from_value(json!({"sessionId": "s", "extra": 3})).unwrap();
    let document: Document = serde_json::from_value(json!([[42]])).unwrap();
    let html: Html = serde_json::from_value(json!(["<p>text"])).unwrap();
    assert_eq!(target.target_id, "t");
    assert_eq!(session.session_id, "s");
    assert_eq!(document.root.node_id, 42);
    assert_eq!(html.outer_html, "<p>text");

    let unexpected = json!({"sessionId": "present"});
    assert_eq!(
        serde_json::from_value::<Target>(unexpected)
            .err()
            .unwrap()
            .to_string(),
        "missing field `targetId`"
    );
}
