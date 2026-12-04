use super::*;
use crate::fetch::ssrf::StaticDnsResolver;
use futures_util::poll;
use std::assert_matches;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::time::{advance, timeout};
use tokio_tungstenite::accept_async;

type Peer = WebSocketStream<TcpStream>;

#[tokio::test(start_paused = true)]
async fn announcement_deadline_ends_before_the_websocket_handshake() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let announcement = format!(
        "listening on ws://{}/devtools/browser/test\n",
        listener.local_addr().unwrap()
    );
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

async fn pair() -> (Connection, Peer) {
    pair_with(Arc::new(StaticDnsResolver::public())).await
}

async fn pair_with(resolver: Arc<dyn DnsResolver>) -> (Connection, Peer) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let announcement = format!(
        "DevTools listening on ws://{}/devtools/browser/test\n",
        listener.local_addr().unwrap()
    );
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
                    Event::Paused(_) => panic!("unexpected paused request"),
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

#[tokio::test]
async fn navigation_gates_subrequests_and_extracts_html_in_either_load_order() {
    for load_before_reply in [false, true] {
        let (mut client, mut peer) = pair().await;
        let url = ValidatedUrl::for_test("https://example.com");
        let navigate = client.navigate(&url);
        let server = async {
            exchange(
                &mut peer,
                "Target.createTarget",
                json!({"targetId": "target"}),
            )
            .await;
            let attach = receive(&mut peer, "Target.attachToTarget").await;
            assert_eq!(attach["params"]["flatten"], true);
            reply(&mut peer, &attach, json!({"sessionId": "page"})).await;
            exchange(
                &mut peer,
                "Page.enable",
                json!({"extra": [1, {"nested": true}]}),
            )
            .await;
            exchange(&mut peer, "Page.setLifecycleEventsEnabled", json!(false)).await;
            let enable = receive(&mut peer, "Fetch.enable").await;
            assert_eq!(enable["params"]["patterns"][0]["urlPattern"], "*");
            reply(&mut peer, &enable, json!({})).await;
            let navigation = receive(&mut peer, "Page.navigate").await;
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
            }
            reply(
                &mut peer,
                &navigation,
                json!({"frameId": "main", "loaderId": "navigation"}),
            )
            .await;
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
            }
            exchange(&mut peer, "DOM.getDocument", json!({"root": {"nodeId": 1}})).await;
            exchange(
                &mut peer,
                "DOM.getOuterHTML",
                json!({"outerHTML": "<html>rendered</html>"}),
            )
            .await;
        };
        let (html, ()) = timeout(Duration::from_secs(5), async {
            tokio::join!(navigate, server)
        })
        .await
        .unwrap();
        assert_eq!(html.unwrap(), "<html>rendered</html>");
    }
}

#[tokio::test]
async fn interception_failure_is_not_hidden_by_a_ready_command_reply() {
    let (mut client, mut peer) = pair().await;
    client.session = Some("page".into());
    let command = client.command::<Value>("Page.navigate", json!({}), true);
    let server = async {
        let navigation = receive(&mut peer, "Page.navigate").await;
        send(&mut peer, json!({"sessionId": "page", "method": "Fetch.requestPaused", "params": {"requestId": "r", "request": {"url": "https://example.com"}}})).await;
        let intercept = receive(&mut peer, "Fetch.continueRequest").await;
        reply(&mut peer, &navigation, json!({})).await;
        send(&mut peer, json!({"sessionId": "page", "id": intercept["id"], "error": {"code": -32000, "message": "interception failed"}})).await;
    };
    let (result, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(command, server)
    })
    .await
    .unwrap();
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
    let (result, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(command, server)
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap(), json!({"correct": true}));
}

#[tokio::test]
async fn command_result_missing_a_required_field_is_an_error_naming_it() {
    let (mut client, mut peer) = pair().await;
    let command = client.command::<Target>("Target.createTarget", json!({}), false);
    let server = exchange(&mut peer, "Target.createTarget", json!({}));
    let (result, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(command, server)
    })
    .await
    .unwrap();
    assert!(result.err().unwrap().to_string().contains("targetId"));
}

#[tokio::test]
async fn navigation_checks_subrequests_concurrently_before_allowing_them() {
    use crate::fetch::FetchError;
    use std::future::Future;
    use std::net::IpAddr;
    use std::pin::Pin;
    use tokio::sync::Barrier;

    struct ConcurrentDns(Barrier);
    impl DnsResolver for ConcurrentDns {
        fn lookup(
            &self,
            _: &str,
            _: u16,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, FetchError>> + Send + '_>> {
            Box::pin(async {
                self.0.wait().await;
                Ok(vec!["93.184.216.34".parse().unwrap()])
            })
        }
    }

    let (mut client, mut peer) = pair_with(Arc::new(ConcurrentDns(Barrier::new(2)))).await;
    let url = ValidatedUrl::for_test("https://example.com");
    let navigate = client.navigate(&url);
    let server = async {
        exchange(
            &mut peer,
            "Target.createTarget",
            json!({"targetId": "target"}),
        )
        .await;
        exchange(
            &mut peer,
            "Target.attachToTarget",
            json!({"sessionId": "page"}),
        )
        .await;
        exchange(&mut peer, "Page.enable", json!({})).await;
        exchange(&mut peer, "Page.setLifecycleEventsEnabled", json!({})).await;
        exchange(&mut peer, "Fetch.enable", json!({})).await;
        let navigation = receive(&mut peer, "Page.navigate").await;
        send(&mut peer, json!({"sessionId": "page", "method": "Fetch.requestPaused", "params": {"requestId": "one", "request": {"url": "https://one.example/asset"}}})).await;
        send(&mut peer, json!({"sessionId": "page", "method": "Fetch.requestPaused", "params": {"requestId": "two", "request": {"url": "https://two.example/asset"}}})).await;
        exchange(&mut peer, "Fetch.continueRequest", json!({})).await;
        exchange(&mut peer, "Fetch.continueRequest", json!({})).await;
        reply(
            &mut peer,
            &navigation,
            json!({"frameId": "main", "loaderId": "navigation"}),
        )
        .await;
        send(&mut peer, json!({"sessionId": "page", "method": "Page.lifecycleEvent", "params": {"name": "load", "frameId": "main", "loaderId": "navigation"}})).await;
        exchange(&mut peer, "DOM.getDocument", json!({"root": {"nodeId": 1}})).await;
        exchange(
            &mut peer,
            "DOM.getOuterHTML",
            json!({"outerHTML": "<p>Both assets loaded</p>"}),
        )
        .await;
    };
    let (html, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(navigate, server)
    })
    .await
    .expect("subrequest validation must progress concurrently");
    assert_eq!(html.unwrap(), "<p>Both assets loaded</p>");
}

#[tokio::test]
async fn ordinary_command_rejects_frames_ignored_during_close() {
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
async fn close_returns_on_its_reply_and_answers_no_paused_request() {
    let (mut client, mut peer) = pair().await;
    client.session = Some("page".into());
    client.interceptions.insert(u64::MAX);
    client.checks.push(Box::pin(async {
        CheckedRequest {
            request_id: "pending".into(),
            blocked_url: None,
        }
    }));
    let close = client.close();
    let server = async {
        let request = receive(&mut peer, "Browser.close").await;
        assert!(!request.as_object().unwrap().contains_key("sessionId"));
        send(&mut peer, json!({"sessionId": "page", "method": "Fetch.requestPaused", "params": {"requestId": "late", "request": {"url": "https://example.com"}}})).await;
        peer.send(Message::Text("not json".into())).await.unwrap();
        peer.send(Message::Binary(vec![0].into())).await.unwrap();
        peer.send(Message::Ping(vec![1].into())).await.unwrap();
        send(&mut peer, json!({"sessionId": "page", "id": request["id"], "error": {"message": "not the close reply"}})).await;
        reply(&mut peer, &request, json!({})).await;
        let mut commands = Vec::new();
        while let Ok(Some(Ok(frame))) = timeout(Duration::from_millis(200), peer.next()).await {
            if frame.is_text() {
                commands.push(frame);
            }
        }
        commands
    };
    let (result, commands) = timeout(Duration::from_secs(5), async {
        tokio::join!(close, server)
    })
    .await
    .expect("close must return once its reply arrives");
    result.expect("a browser that acknowledged the close has closed");
    assert!(
        commands.is_empty(),
        "close must send no command after Browser.close, got: {commands:?}"
    );
}

#[tokio::test]
async fn close_error_reply_surfaces_as_an_error_naming_browser_close() {
    let (mut client, mut peer) = pair().await;
    let close = client.close();
    let server = async {
        let request = receive(&mut peer, "Browser.close").await;
        send(
            &mut peer,
            json!({"id": request["id"], "error": {"code": -32000, "message": "refused"}}),
        )
        .await;
    };
    let (result, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(close, server)
    })
    .await
    .unwrap();
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("CDP Browser.close")
    );
}

#[tokio::test]
async fn close_treats_a_dropped_connection_as_closed() {
    let (mut client, mut peer) = pair().await;
    let close = client.close();
    let server = async {
        receive(&mut peer, "Browser.close").await;
        drop(peer);
    };
    let (result, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(close, server)
    })
    .await
    .unwrap();
    result.expect("the browser going away is what close asked for");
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
