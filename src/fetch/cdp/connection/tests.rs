mod commands;
mod interception;
mod navigation;

use super::*;
use crate::fetch::ssrf::{StaticDnsResolver, ValidatedUrl};
use futures_util::poll;
use std::assert_matches;
use std::future::Future;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::Barrier;
use tokio::time::{Instant, advance, timeout, timeout_at};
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
