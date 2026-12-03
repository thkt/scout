#[cfg(test)]
mod command_model;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::AsyncBufRead;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};
use tracing::warn;

use super::launch::parse_ws_url_from_lines;
use super::{BrowserError, CDP_TIMEOUT};
use crate::fetch::ssrf::{DnsResolver, RedactedLogUrl, ValidatedUrl, check_browser_request};

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(untagged)]
enum Envelope {
    Reply(Reply),
    Event(EventEnvelope),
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
    if checks == 0 && interceptions == 0 {
        saved.take()
    } else {
        None
    }
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(try_from = "WireEvent")]
struct EventEnvelope {
    session_id: Option<String>,
    event: Event,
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
    Detached,
    Other,
}

impl TryFrom<WireEvent> for EventEnvelope {
    type Error = serde_json::Error;

    fn try_from(wire: WireEvent) -> Result<Self, Self::Error> {
        let event = match wire.method.as_str() {
            "Fetch.requestPaused" => Event::Paused(serde_json::from_value(wire.params)?),
            "Page.lifecycleEvent" => Event::Lifecycle(serde_json::from_value(wire.params)?),
            "Inspector.detached" | "Inspector.targetCrashed" => Event::Detached,
            _ => Event::Other,
        };
        Ok(Self {
            session_id: wire.session_id,
            event,
        })
    }
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(rename_all = "camelCase")]
struct PausedRequest {
    request_id: String,
    request: RequestUrl,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug))]
struct RequestUrl {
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

struct CheckedRequest {
    request_id: String,
    url: String,
    allowed: bool,
}

pub(super) struct Connection {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    session: Option<String>,
    resolver: Arc<dyn DnsResolver>,
    interceptions: HashSet<u64>,
    checks: FuturesUnordered<BoxFuture<'static, CheckedRequest>>,
    loads: HashSet<(String, String)>,
}

impl Connection {
    pub(super) async fn from_announcement(
        reader: impl AsyncBufRead + Unpin,
        resolver: Arc<dyn DnsResolver>,
    ) -> Result<Self, BrowserError> {
        let url = timeout(CDP_TIMEOUT, parse_ws_url_from_lines(reader))
            .await
            .map_err(|_| BrowserError::TimedOut)??;
        let (socket, _) = connect_async(url)
            .await
            .map_err(|error| failed(format!("browser connect: {error}")))?;
        Ok(Self {
            socket,
            next_id: 0,
            session: None,
            resolver,
            interceptions: HashSet::new(),
            checks: FuturesUnordered::new(),
            loads: HashSet::new(),
        })
    }

    pub(super) async fn navigate(&mut self, url: &ValidatedUrl) -> Result<String, BrowserError> {
        let target: Target = self
            .command("Target.createTarget", json!({"url": "about:blank"}), false)
            .await?;
        let attached: Session = self
            .command(
                "Target.attachToTarget",
                json!({"targetId": target.target_id, "flatten": true}),
                false,
            )
            .await?;
        self.session = Some(attached.session_id);
        self.command::<Value>("Page.enable", json!({}), true)
            .await?;
        self.command::<Value>(
            "Page.setLifecycleEventsEnabled",
            json!({"enabled": true}),
            true,
        )
        .await?;
        self.command::<Value>(
            "Fetch.enable",
            json!({"patterns": [{"urlPattern": "*", "requestStage": "Request"}]}),
            true,
        )
        .await?;
        self.loads.clear();
        let navigation: Navigation = self
            .command("Page.navigate", json!({"url": url.as_str()}), true)
            .await?;
        if let Some(error) = navigation.error_text {
            return Err(failed(format!("navigation: {error}")));
        }
        if navigation.is_download {
            return Err(failed("navigation started a download"));
        }
        let loader = navigation
            .loader_id
            .ok_or_else(|| failed("CDP navigation reply missing loaderId"))?;
        let this_navigation_loaded = (navigation.frame_id, loader);
        while !self.loads.contains(&this_navigation_loaded) {
            self.receive_and_dispatch().await?;
        }
        let document: Document = self
            .command("DOM.getDocument", json!({"depth": 0}), true)
            .await?;
        let html: Html = self
            .command(
                "DOM.getOuterHTML",
                json!({"nodeId": document.root.node_id}),
                true,
            )
            .await?;
        Ok(html.outer_html)
    }

    pub(super) async fn close(&mut self) -> Result<(), BrowserError> {
        self.checks.clear();
        self.interceptions.clear();
        let id = self.send("Browser.close", json!({}), false).await?;
        loop {
            let text = match self.socket.next().await {
                Some(Ok(Message::Text(text))) => text,
                Some(Ok(Message::Ping(payload))) => {
                    let _ = self.socket.send(Message::Pong(payload)).await;
                    continue;
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => return Ok(()),
                Some(Ok(_)) => continue,
            };
            let Ok(reply) = serde_json::from_str::<Reply>(&text) else {
                continue;
            };
            if reply.id != id || reply.session_id.is_some() {
                continue;
            }
            return match reply.error {
                Some(error) => Err(failed(format!("CDP Browser.close: {error}"))),
                None => Ok(()),
            };
        }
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
        let expected_session = if page { self.session.clone() } else { None };
        let mut reply = None;
        loop {
            if let Some(reply) =
                take_ready_reply(&mut reply, self.checks.len(), self.interceptions.len())
            {
                return serde_json::from_value(reply)
                    .map_err(|error| failed(format!("CDP {method} reply: {error}")));
            }
            if let Some(message) = self.receive_and_dispatch().await? {
                message.save_for_command(id, expected_session.as_deref(), method, &mut reply)?;
            }
        }
    }

    async fn receive_and_dispatch(&mut self) -> Result<Option<Reply>, BrowserError> {
        let envelope = loop {
            let message = tokio::select! {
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
        let message = match envelope {
            Envelope::Reply(reply) => {
                reply.process_interception(self.session.as_deref(), &mut self.interceptions)?;
                return Ok(Some(reply));
            }
            Envelope::Event(event) => event,
        };
        if message.session_id != self.session || self.session.is_none() {
            return Ok(None);
        }
        match message.event {
            Event::Paused(event) => {
                if self.checks.len() == MAX_CONCURRENT_CHECKS {
                    let checked = self.checks.next().await.expect("checks are non-empty");
                    self.complete_check(checked).await?;
                }
                let resolver = Arc::clone(&self.resolver);
                let request_id = event.request_id;
                let url = event.request.url;
                self.checks.push(Box::pin(async move {
                    let allowed = check_browser_request(&url, resolver.as_ref()).await;
                    CheckedRequest {
                        request_id,
                        url,
                        allowed,
                    }
                }));
            }
            Event::Lifecycle(event) if event.name == "load" => {
                self.loads.insert((event.frame_id, event.loader_id));
            }
            Event::Detached => {
                return Err(failed("CDP page disconnected"));
            }
            _ => {}
        }
        Ok(None)
    }

    async fn complete_check(&mut self, checked: CheckedRequest) -> Result<(), BrowserError> {
        let (method, params) = if checked.allowed {
            (
                "Fetch.continueRequest",
                json!({"requestId": checked.request_id}),
            )
        } else {
            warn!(blocked_url = %RedactedLogUrl(&checked.url), "SSRF: blocked browser subrequest");
            (
                "Fetch.failRequest",
                json!({"requestId": checked.request_id, "errorReason": "BlockedByClient"}),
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
