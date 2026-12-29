use super::{
    BrowserError, Connection, Document, Html, Lifecycle, LoadState, Navigation, Phase, Session,
    Target, failed,
};
use crate::fetch::ssrf::ValidatedUrl;
use serde::de::IgnoredAny;
use serde_json::{Value, json};
use std::future::pending;
use std::time::Duration;
use tokio::time::{Instant, sleep_until, timeout_at};
use tracing::warn;

const DOM_RESERVE: Duration = Duration::from_millis(250);
pub(super) const POST_LOAD_WAIT: Duration = Duration::from_secs(3);

impl Connection {
    pub(in crate::fetch::cdp) async fn navigate(
        &mut self,
        url: &ValidatedUrl,
        navigation_deadline: Instant,
    ) -> Result<String, BrowserError> {
        self.setup_page().await?;
        self.phase = Phase::Navigating;
        self.loads.clear();
        self.pending_api.clear();
        let navigation: Navigation = self
            .command("Page.navigate", json!({"url": url.as_str()}), true)
            .await?;
        self.wait_for_load(navigation, navigation_deadline).await?;
        self.capture_dom().await
    }

    async fn setup_page(&mut self) -> Result<(), BrowserError> {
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
        let mut enable =
            async |method, params| self.command::<IgnoredAny>(method, params, true).await;
        enable("Page.enable", json!({})).await?;
        // why-not: we need request events only. Lightpanda treats a zero POST limit as unlimited.
        enable(
            "Network.enable",
            json!({"maxResourceBufferSize": 0, "maxPostDataSize": 1}),
        )
        .await?;
        enable("Page.setLifecycleEventsEnabled", json!({"enabled": true})).await?;
        enable(
            "Fetch.enable",
            json!({"patterns": [{"urlPattern": "*", "requestStage": "Request"}]}),
        )
        .await?;
        Ok(())
    }

    pub(super) fn record_lifecycle(&mut self, event: Lifecycle) {
        let key = (event.frame_id, event.loader_id);
        match event.name.as_str() {
            "init" => {
                self.loads.remove(&key);
            }
            "load" => {
                self.loads.insert(key, LoadState::Loaded);
            }
            "settled" | "networkIdle" => {
                if let Some(state @ LoadState::Loaded) = self.loads.get_mut(&key) {
                    *state = if event.name == "settled" {
                        LoadState::Settled
                    } else {
                        LoadState::Idle
                    };
                }
            }
            _ => {}
        }
    }

    async fn wait_for_load(
        &mut self,
        navigation: Navigation,
        navigation_deadline: Instant,
    ) -> Result<(), BrowserError> {
        if let Some(error) = navigation.error_text {
            return Err(failed(format!("navigation: {error}")));
        }
        if navigation.is_download {
            return Err(failed("navigation started a download"));
        }
        let loader = navigation
            .loader_id
            .ok_or_else(|| failed("CDP navigation reply missing loaderId"))?;
        let key = (navigation.frame_id, loader);
        while !self.loads.contains_key(&key) {
            self.receive_and_dispatch(pending()).await?;
        }
        // why-not: sleeping here would stall intercepted requests that populate the page after load.
        let now = Instant::now();
        let remaining = navigation_deadline.saturating_duration_since(now);
        let deadline = now + POST_LOAD_WAIT.min(remaining.saturating_sub(DOM_RESERVE));
        while Instant::now() < deadline
            && (matches!(self.loads.get(&key), None | Some(LoadState::Loaded))
                || !self.checks.is_empty()
                || !self.interceptions.is_empty())
        {
            self.receive_and_dispatch(sleep_until(deadline)).await?;
        }
        if self.loads.get(&key) == Some(&LoadState::Settled) && !self.pending_api.is_empty() {
            self.wait_for_body(deadline).await?;
        }
        Ok(())
    }

    async fn capture_dom(&mut self) -> Result<String, BrowserError> {
        // why-not: awaiting more DNS checks delays the snapshot. Unapproved requests stay paused until browser teardown.
        self.phase = Phase::Capturing;
        self.checks.clear();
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
        if !self.interceptions.is_empty() {
            warn!(
                pending = self.interceptions.len(),
                "CDP snapshot completed before interception acknowledgements"
            );
        }
        Ok(html.outer_html)
    }

    async fn wait_for_body(&mut self, deadline: Instant) -> Result<(), BrowserError> {
        const POLL_INTERVAL: Duration = Duration::from_millis(40);
        while Instant::now() < deadline {
            let params = json!({
                "expression": r#"/^(?:\s*\S){400}/.test(document.body?.innerText || '')"#,
                "returnByValue": true,
            });
            let probe = self.command::<Value>("Runtime.evaluate", params, true);
            let Ok(reply) = timeout_at(deadline, probe).await else {
                break;
            };
            if reply?["result"]["value"].as_bool() != Some(false) {
                break;
            }
            // why-not: stopping on loadingFinished can miss the subsequent DOM update.
            let next = deadline.min(Instant::now() + POLL_INTERVAL);
            while Instant::now() < next {
                self.receive_and_dispatch(sleep_until(next)).await?;
            }
        }
        Ok(())
    }
}
