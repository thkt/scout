use super::*;
use serde::de::IgnoredAny;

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
