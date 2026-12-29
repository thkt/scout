#[cfg(test)]
mod command_model;
mod navigation;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::future::pending;
use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use futures_util::{SinkExt, StreamExt};
use reqwest::header::HeaderMap;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use tokio::io::AsyncBufRead;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};
use tracing::warn;

use super::BrowserError;
use super::launch::{CDP_TIMEOUT, parse_ws_url_from_lines};
use crate::fetch::ssrf::{DnsResolver, RedactedLogUrl, check_browser_request};

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(untagged)]
enum Envelope {
    Reply(Reply),
    #[serde(deserialize_with = "decode_event")]
    Event(Option<String>, Event),
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(rename_all = "camelCase")]
struct Reply {
    id: u64,
    session_id: Option<String>,
    result: Option<Value>,
    error: Option<Value>,
}

impl Reply {
    fn process_interception(
        &self,
        session: Option<&str>,
        interceptions: &mut HashSet<u64>,
    ) -> Result<(), BrowserError> {
        if self.session_id.as_deref() == session && interceptions.remove(&self.id) {
            if let Some(error) = &self.error {
                return Err(failed(format!("CDP intercept execute failed: {error}")));
            }
            if self.result.is_none() {
                return Err(failed("CDP intercept reply missing result"));
            }
        }
        Ok(())
    }

    fn save_for_command(
        self,
        id: u64,
        session: Option<&str>,
        method: &str,
        saved: &mut Option<Value>,
    ) -> Result<(), BrowserError> {
        if self.id == id && self.session_id.as_deref() == session {
            if let Some(error) = self.error {
                return Err(failed(format!("CDP {method}: {error}")));
            }
            *saved = Some(
                self.result
                    .ok_or_else(|| failed(format!("CDP {method}: missing result")))?,
            );
        }
        Ok(())
    }
}

fn take_ready_reply(
    saved: &mut Option<Value>,
    checks: usize,
    interceptions: usize,
) -> Option<Value> {
    saved.take_if(|_| checks == 0 && interceptions == 0)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireEvent {
    session_id: Option<String>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[cfg_attr(test, derive(Debug))]
enum Event {
    Paused(PausedRequest),
    Lifecycle(Lifecycle),
    ApiStarted(String),
    RequestEnded(String),
    Detached,
    Other,
}

fn decode_event<'de, D: Deserializer<'de>>(input: D) -> Result<(Option<String>, Event), D::Error> {
    use serde::de::Error;
    let wire = WireEvent::deserialize(input)?;
    let event = match wire.method.as_str() {
        "Fetch.requestPaused" => serde_json::from_value(wire.params).map(Event::Paused),
        "Network.requestWillBeSent"
            if matches!(wire.params["type"].as_str(), Some("Fetch" | "XHR")) =>
        {
            String::deserialize(&wire.params["requestId"]).map(Event::ApiStarted)
        }
        "Network.loadingFinished" | "Network.loadingFailed" => {
            String::deserialize(&wire.params["requestId"]).map(Event::RequestEnded)
        }
        "Page.lifecycleEvent" => serde_json::from_value(wire.params).map(Event::Lifecycle),
        "Inspector.detached" | "Inspector.targetCrashed" => Ok(Event::Detached),
        _ => Ok(Event::Other),
    };
    Ok((wire.session_id, event.map_err(D::Error::custom)?))
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(rename_all = "camelCase")]
struct PausedRequest {
    resource_type: Option<String>,
    request_id: String,
    request: RequestUrl,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug))]
struct RequestUrl {
    method: Option<String>,
    url: String,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(rename_all = "camelCase")]
struct Lifecycle {
    name: String,
    frame_id: String,
    loader_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    target_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Navigation {
    frame_id: String,
    loader_id: Option<String>,
    error_text: Option<String>,
    #[serde(default)]
    is_download: bool,
}

#[derive(Deserialize)]
struct Document {
    root: DocumentNode,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DocumentNode {
    node_id: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Html {
    #[serde(rename = "outerHTML")]
    outer_html: String,
}

const MAX_CONCURRENT_CHECKS: usize = 5;

pub(in crate::fetch) struct InitialDocument {
    url: String,
    headers: Vec<Value>,
    html: String,
}

impl InitialDocument {
    pub(in crate::fetch) fn new(url: &url::Url, headers: &HeaderMap, html: String) -> Option<Self> {
        let mut url = url.clone();
        url.set_fragment(None);
        let mut fields = Vec::new();
        for (name, value) in headers {
            match name.as_str() {
                "content-length" | "content-encoding" | "transfer-encoding" | "connection" => {
                    continue;
                }
                "content-type" => {
                    let mime = value.to_str().ok()?.split(';').next()?.trim();
                    fields.push(
                        json!({"name": name.as_str(), "value":format!("{mime}; charset=utf-8")}),
                    );
                }
                _ => fields.push(json!({"name":name.as_str(), "value":value.to_str().ok()?})),
            }
        }
        Some(Self {
            url: url.into(),
            headers: fields,
            html,
        })
    }

    fn matches(&self, event: &PausedRequest) -> bool {
        event.resource_type.as_deref() == Some("Document")
            && event.request.method.as_deref() == Some("GET")
            && event.request.url == self.url
    }
}

struct CheckedRequest {
    document: Option<InitialDocument>,
    request_id: String,
    blocked_url: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoadState {
    Loaded,
    Settled,
    Idle,
}

#[derive(PartialEq, Eq)]
enum Phase {
    Setup,
    Navigating,
    Capturing,
}

pub(super) struct Connection {
    pub(super) initial_document: Option<InitialDocument>,
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    https_only: bool,
    session: Option<String>,
    resolver: Arc<dyn DnsResolver>,
    interceptions: HashSet<u64>,
    checks: FuturesUnordered<BoxFuture<'static, CheckedRequest>>,
    phase: Phase,
    pending_api: HashSet<String>,
    loads: HashMap<(String, String), LoadState>,
}

impl Connection {
    pub(super) async fn from_announcement(
        reader: impl AsyncBufRead + Unpin,
        https_only: bool,
        resolver: Arc<dyn DnsResolver>,
    ) -> Result<Self, BrowserError> {
        let url = timeout(CDP_TIMEOUT, parse_ws_url_from_lines(reader))
            .await
            .map_err(|_| BrowserError::TimedOut)??;
        let (socket, _) = connect_async(url)
            .await
            .map_err(|error| failed(format!("browser connect: {error}")))?;
        Ok(Self {
            initial_document: None,
            socket,
            next_id: 0,
            https_only,
            session: None,
            resolver,
            interceptions: HashSet::new(),
            checks: FuturesUnordered::new(),
            phase: Phase::Setup,
            pending_api: HashSet::new(),
            loads: HashMap::new(),
        })
    }

    async fn send(&mut self, method: &str, params: Value, page: bool) -> Result<u64, BrowserError> {
        self.next_id += 1;
        let mut message = json!({"id": self.next_id, "method": method, "params": params});
        if page {
            message["sessionId"] = json!(self.session);
        }
        self.socket
            .send(Message::Text(message.to_string().into()))
            .await
            .map_err(|error| failed(format!("CDP send: {error}")))?;
        Ok(self.next_id)
    }

    async fn command<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: Value,
        page: bool,
    ) -> Result<T, BrowserError> {
        let id = self.send(method, params, page).await?;
        let mut reply = None;
        loop {
            // why-not: navigation drains interceptions once, within the post-load deadline.
            let ready = match self.phase {
                Phase::Setup => {
                    take_ready_reply(&mut reply, self.checks.len(), self.interceptions.len())
                }
                Phase::Navigating | Phase::Capturing => reply.take(),
            };
            if let Some(reply) = ready {
                return serde_json::from_value(reply)
                    .map_err(|error| failed(format!("CDP {method} reply: {error}")));
            }
            if let Some(message) = self.receive_and_dispatch(pending()).await? {
                let session = self.session.as_deref().filter(|_| page);
                message.save_for_command(id, session, method, &mut reply)?;
            }
        }
    }

    async fn receive_and_dispatch(
        &mut self,
        stop: impl Future<Output = ()>,
    ) -> Result<Option<Reply>, BrowserError> {
        tokio::pin!(stop);
        let envelope = loop {
            let message = tokio::select! {
                _ = &mut stop => return Ok(None),
                Some(checked) = self.checks.next() => {
                    self.complete_check(checked).await?;
                    continue;
                }
                message = self.socket.next() => message,
            };
            match message {
                Some(Ok(Message::Text(text))) => {
                    break serde_json::from_str(&text)
                        .map_err(|error| failed(format!("CDP invalid message: {error}")))?;
                }
                Some(Ok(Message::Ping(payload))) => {
                    self.socket
                        .send(Message::Pong(payload))
                        .await
                        .map_err(|error| failed(format!("CDP pong: {error}")))?;
                }
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | None => return Err(failed("CDP connection closed")),
                Some(Ok(_)) => return Err(failed("CDP expected a text message")),
                Some(Err(error)) => return Err(failed(format!("CDP receive: {error}"))),
            }
        };
        let (session, event) = match envelope {
            Envelope::Reply(reply) => {
                reply.process_interception(self.session.as_deref(), &mut self.interceptions)?;
                return Ok(Some(reply));
            }
            Envelope::Event(session, event) => (session, event),
        };
        if session != self.session || self.session.is_none() {
            return Ok(None);
        }
        match event {
            Event::Paused(event) if self.phase != Phase::Capturing => {
                self.handle_paused(event, stop).await?;
            }
            Event::ApiStarted(id) if self.phase == Phase::Navigating => {
                self.pending_api.insert(id);
            }
            Event::RequestEnded(id) => {
                self.pending_api.remove(&id);
            }
            Event::Lifecycle(event) => self.record_lifecycle(event),
            Event::Detached => {
                return Err(failed("CDP page disconnected"));
            }
            _ => {}
        }
        Ok(None)
    }

    async fn handle_paused(
        &mut self,
        event: PausedRequest,
        stop: impl Future<Output = ()>,
    ) -> Result<(), BrowserError> {
        #[cfg(test)]
        if let Some(params) = tests::fixture_response(&event) {
            let id = self.send("Fetch.fulfillRequest", params, true).await?;
            self.interceptions.insert(id);
            return Ok(());
        }
        if self.checks.len() == MAX_CONCURRENT_CHECKS {
            let checked = tokio::select! {
                _ = stop => return Ok(()),
                checked = self.checks.next() => checked.expect("checks are non-empty"),
            };
            self.complete_check(checked).await?;
        }
        let document = self
            .initial_document
            .take()
            .filter(|d| self.phase == Phase::Navigating && d.matches(&event));
        let resolver = Arc::clone(&self.resolver);
        let https_only = self.https_only;
        self.checks.push(Box::pin(async move {
            let allowed = !(https_only
                && (event.request.url.starts_with("http:")
                    || event.request.url.starts_with("ws:")))
                && check_browser_request(&event.request.url, resolver.as_ref()).await;
            CheckedRequest {
                document,
                request_id: event.request_id,
                blocked_url: (!allowed).then_some(event.request.url),
            }
        }));
        Ok(())
    }

    async fn complete_check(&mut self, checked: CheckedRequest) -> Result<(), BrowserError> {
        let (method, params) = if let Some(url) = checked.blocked_url {
            warn!(blocked_url = %RedactedLogUrl(&url), "SSRF: blocked browser subrequest");
            (
                "Fetch.failRequest",
                json!({"requestId": checked.request_id, "errorReason": "BlockedByClient"}),
            )
        } else if let Some(doc) = checked.document {
            (
                "Fetch.fulfillRequest",
                json!({
                    "requestId": checked.request_id, "responseCode": 200,
                    "responseHeaders": doc.headers, "body": STANDARD.encode(doc.html)
                }),
            )
        } else {
            (
                "Fetch.continueRequest",
                json!({"requestId": checked.request_id}),
            )
        };
        let id = self.send(method, params, true).await?;
        self.interceptions.insert(id);
        Ok(())
    }
}

fn failed(message: impl Into<String>) -> BrowserError {
    BrowserError::ProcessFailed(message.into())
}
