use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures_util::stream::{self, StreamExt};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tracing::{info, warn};

use crate::body_limit::{MAX_API_RESPONSE_BYTES, read_body_capped};
use crate::clock::{Clock, SystemClock};
use crate::envelope::{Degradation, DegradedReason};
use crate::redacted::Redacted;
#[cfg(test)]
use crate::retry::DEFAULT_MAX_RETRIES;
use crate::retry::{parse_retry_after, retry_with_rate_limit};

use super::{
    Message, ResolvedMessage, SlackError, SlackUrl, format_slack_output, mention_ids,
    resolve_messages,
};

struct FetchedThread {
    messages: Vec<Message>,
    is_thread: bool,
    truncated: Option<Truncation>,
}

#[derive(Clone, Copy)]
enum Truncation {
    PageCap,
    MissingCursor,
}

impl Truncation {
    fn note(self) -> &'static str {
        match self {
            Self::PageCap => "Thread truncated: reply page cap reached, some replies are omitted.",
            Self::MissingCursor => {
                "Thread truncated: Slack reported more replies without a cursor, some replies are omitted."
            }
        }
    }

    fn not_found_error(self, ts: &str) -> String {
        match self {
            Self::PageCap => format!(
                "message {ts} not found in thread (paging stopped at the {SLACK_MAX_REPLY_PAGES}-page cap, so later replies were never fetched)"
            ),
            Self::MissingCursor => format!(
                "message {ts} not found in thread (paging stopped because Slack reported more replies without a cursor, so later replies were never fetched)"
            ),
        }
    }
}

struct ResolvedThread {
    target: ResolvedMessage,
    replies: Vec<ResolvedMessage>,
    degradation: Degradation,
    user_lookup_failed: bool,
}

pub(crate) struct SlackFetchOutcome {
    pub(crate) markdown: String,
    pub(crate) degradation: Degradation,
}

pub(crate) struct SlackClient {
    http: Client,
    token: Redacted,
    base_url: Url,
    max_retries: u32,
    clock: Arc<dyn Clock>,
}

const API_BASE: &str = "https://slack.com/api";
pub(crate) const TOKEN_VAR: &str = "SLACK_TOKEN";

// source: https://api.slack.com/concepts/token-types#user
const USER_TOKEN_PREFIX: &str = "xoxp-";

const SLACK_REPLIES_LIMIT: &str = "200";

const SLACK_USERS_CONCURRENCY: usize = 5;

const SLACK_MAX_REPLY_PAGES: usize = 50;

const SLACK_MAX_USER_LOOKUPS: usize = 50;

impl SlackClient {
    fn new(http: Client, token: Redacted, max_retries: u32) -> Self {
        Self {
            http,
            token,
            base_url: api_base(),
            max_retries,
            clock: Arc::new(SystemClock),
        }
    }

    pub(crate) fn from_secret(
        http: Client,
        max_retries: u32,
        token: Option<Redacted>,
    ) -> Result<Self, SlackError> {
        let token = token.ok_or(SlackError::TokenNotSet)?;
        if !token.expose().starts_with(USER_TOKEN_PREFIX) {
            return Err(SlackError::TokenWrongType);
        }
        Ok(Self::new(http, token, max_retries))
    }

    #[cfg(test)]
    pub(crate) fn with_base_url(http: Client, base_url: &str) -> Self {
        Self {
            http,
            token: Redacted::new("xoxp-test").expect("static literal is non-empty"),
            base_url: Url::parse(base_url).expect("test base URL must parse"),
            max_retries: DEFAULT_MAX_RETRIES,
            clock: Arc::new(SystemClock),
        }
    }

    #[cfg(test)]
    pub(crate) fn at_base_url(mut self, base_url: &str) -> Self {
        self.base_url = Url::parse(base_url).expect("test base URL must parse");
        self
    }

    pub(crate) fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    async fn api_get<T: DeserializeOwned>(
        &self,
        method: &str,
        params: &[(&str, &str)],
    ) -> Result<T, SlackError> {
        retry_with_rate_limit(
            || self.api_get_once(method, params),
            self.max_retries,
            SlackError::classify,
        )
        .await
    }

    async fn api_get_once<T: DeserializeOwned>(
        &self,
        method: &str,
        params: &[(&str, &str)],
    ) -> Result<T, SlackError> {
        let resp = self
            .http
            .get(method_url(&self.base_url, method, params))
            .header("Authorization", format!("Bearer {}", self.token.expose()))
            .send()
            .await?;

        let retry_after = parse_retry_after(resp.headers(), self.clock.as_ref());
        let rate_limited = || {
            warn!(retry_after_secs = retry_after, "Slack API rate limited");
            SlackError::RateLimited { retry_after }
        };
        if resp.status() == 429 {
            return Err(rate_limited());
        }

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            warn!(status, "Slack API returned a non-success status");
            return Err(SlackError::Server(status));
        }

        let bytes = read_body_capped(
            resp,
            MAX_API_RESPONSE_BYTES,
            || {
                SlackError::Decode(format!(
                    "response too large (>{MAX_API_RESPONSE_BYTES} bytes)"
                ))
            },
            SlackError::from,
        )
        .await?;
        let body: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|e| SlackError::Decode(e.to_string()))?;

        if body.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
            let Some(error) = body.get("error").and_then(|v| v.as_str()) else {
                return Err(SlackError::Decode(
                    "Slack response had `ok: false` without an `error` field".into(),
                ));
            };
            if error == "ratelimited" {
                return Err(rate_limited());
            }
            return Err(SlackError::Api {
                error: error.to_owned(),
            });
        }

        serde_json::from_value(body).map_err(|e| SlackError::Decode(e.to_string()))
    }
}

fn api_base() -> Url {
    Url::parse(API_BASE).expect("API_BASE is a valid URL literal")
}

fn method_url(base_url: &Url, method: &str, params: &[(&str, &str)]) -> Url {
    let mut url = base_url.clone();
    url.set_path(&format!(
        "{}/{method}",
        base_url.path().trim_end_matches('/')
    ));
    for (k, v) in params {
        url.query_pairs_mut().append_pair(k, v);
    }
    url
}

#[derive(Deserialize)]
struct ChannelBody {
    channel: Option<ChannelInfo>,
}

#[derive(Deserialize)]
struct ChannelInfo {
    name: Option<String>,
}

impl SlackClient {
    async fn resolve_channel(&self, id: &str) -> (String, bool) {
        match self
            .api_get_once::<ChannelBody>("conversations.info", &[("channel", id)])
            .await
        {
            Ok(b) => (
                b.channel
                    .and_then(|c| c.name)
                    .map(|n| format!("#{n}"))
                    .unwrap_or_else(|| {
                        warn!(channel_id = %id, "channel name missing in response, using raw ID");
                        id.to_owned()
                    }),
                false,
            ),
            Err(e) => {
                warn!(channel_id = %id, error = %e, "channel resolution failed, using raw ID");
                (id.to_owned(), true)
            }
        }
    }
}

#[derive(Deserialize)]
struct UserBody {
    user: Option<UserDetail>,
}

#[derive(Deserialize)]
struct UserDetail {
    real_name: Option<String>,
    profile: Option<Profile>,
}

#[derive(Deserialize)]
struct Profile {
    display_name: Option<String>,
}

impl SlackClient {
    async fn fetch_user_name(&self, id: &str) -> (String, bool) {
        match self
            .api_get_once::<UserBody>("users.info", &[("user", id)])
            .await
        {
            Ok(b) => (
                b.user
                    .and_then(|u| {
                        u.profile
                            .and_then(|p| p.display_name.filter(|n| !n.is_empty()))
                            .or(u.real_name)
                    })
                    .unwrap_or_else(|| {
                        warn!(user_id = %id, "user name missing in response, using raw ID");
                        id.to_owned()
                    }),
                false,
            ),
            Err(e) => {
                warn!(user_id = %id, error = %e, "user resolution failed, using raw ID");
                (id.to_owned(), true)
            }
        }
    }

    async fn prefetch_users(&self, ids: HashSet<String>) -> (HashMap<String, String>, bool) {
        let mut lookups_failed = false;
        let names = stream::iter(ids)
            .map(|id| async move {
                let lookup = self.fetch_user_name(&id).await;
                (id, lookup)
            })
            .buffer_unordered(SLACK_USERS_CONCURRENCY)
            .map(|(id, (name, failed))| {
                lookups_failed |= failed;
                (id, name)
            })
            .collect()
            .await;
        (names, lookups_failed)
    }
}

#[derive(Deserialize)]
struct MessagesBody {
    #[serde(default)]
    messages: Vec<Message>,
    #[serde(default)]
    has_more: bool,
    response_metadata: Option<ResponseMetadata>,
}

enum ReplyPage {
    Last,
    Next(String),
    MoreWithoutCursor,
}

impl MessagesBody {
    fn reply_page(&self) -> ReplyPage {
        if !self.has_more {
            return ReplyPage::Last;
        }
        self.response_metadata
            .as_ref()
            .and_then(|m| m.next_cursor.as_deref())
            .filter(|c| !c.is_empty())
            .map_or(ReplyPage::MoreWithoutCursor, |c| {
                ReplyPage::Next(c.to_owned())
            })
    }
}

#[derive(Deserialize)]
struct ResponseMetadata {
    next_cursor: Option<String>,
}

impl SlackClient {
    async fn fetch_replies(
        &self,
        channel: &str,
        ts: &str,
    ) -> Result<(Vec<Message>, Option<Truncation>), SlackError> {
        let mut messages = Vec::new();
        let mut seen_ts: HashSet<String> = HashSet::new();
        let mut cursor: Option<String> = None;
        for _ in 0..SLACK_MAX_REPLY_PAGES {
            let body: MessagesBody = {
                let mut params = vec![
                    ("channel", channel),
                    ("ts", ts),
                    ("limit", SLACK_REPLIES_LIMIT),
                ];
                if let Some(c) = cursor.as_deref() {
                    params.push(("cursor", c));
                }
                self.api_get("conversations.replies", &params).await?
            };
            let page = body.reply_page();
            for msg in body.messages {
                match &msg.ts {
                    Some(t) if !seen_ts.insert(t.clone()) => continue,
                    _ => messages.push(msg),
                }
            }
            match page {
                ReplyPage::Next(c) => cursor = Some(c),
                ReplyPage::Last => return Ok((messages, None)),
                ReplyPage::MoreWithoutCursor => {
                    warn!(
                        channel = %channel,
                        ts = %ts,
                        "conversations.replies advertised more replies without a cursor, thread truncated"
                    );
                    return Ok((messages, Some(Truncation::MissingCursor)));
                }
            }
        }
        warn!(
            channel = %channel,
            ts = %ts,
            max_pages = SLACK_MAX_REPLY_PAGES,
            "conversations.replies hit the page cap, thread truncated"
        );
        Ok((messages, Some(Truncation::PageCap)))
    }

    async fn fetch_thread(&self, slack_url: &SlackUrl) -> Result<FetchedThread, SlackError> {
        let ch = &slack_url.channel;
        let thread_ts = if let Some(ts) = &slack_url.thread_ts {
            ts
        } else {
            let history: MessagesBody = self
                .api_get(
                    "conversations.history",
                    &[
                        ("channel", ch),
                        ("latest", &slack_url.ts),
                        ("inclusive", "true"),
                        ("limit", "1"),
                    ],
                )
                .await?;
            let has_replies = history
                .messages
                .first()
                .is_some_and(|m| m.reply_count.unwrap_or(0) > 0);
            if !has_replies {
                return Ok(FetchedThread {
                    messages: history.messages,
                    is_thread: false,
                    truncated: None,
                });
            }
            &slack_url.ts
        };
        let (messages, truncated) = self.fetch_replies(ch, thread_ts).await?;
        Ok(FetchedThread {
            messages,
            is_thread: true,
            truncated,
        })
    }

    async fn resolve_thread(&self, slack_url: &SlackUrl) -> Result<ResolvedThread, SlackError> {
        let fetched = self.fetch_thread(slack_url).await?;
        if fetched.messages.is_empty() {
            return Err(SlackError::Api {
                error: "message not found".into(),
            });
        }

        let target_index = fetched
            .messages
            .iter()
            .position(|message| message.ts.as_deref() == Some(&slack_url.ts))
            .ok_or_else(|| SlackError::Api {
                error: fetched.truncated.map_or_else(
                    || format!("message {} not found in thread", slack_url.ts),
                    |truncation| truncation.not_found_error(&slack_url.ts),
                ),
            })?;

        let mut seen = HashSet::new();
        let messages = &fetched.messages;
        let authors = messages.iter().filter_map(|m| m.user.as_deref());
        let mentions = messages.iter().flat_map(|m| mention_ids(&m.text));
        let mut user_ids: Vec<_> = authors
            .chain(mentions)
            .filter(|id| seen.insert(*id))
            .collect();

        let mut degradation = Degradation::default();
        if let Some(truncation) = fetched.truncated {
            degradation.push(
                truncation.note().into(),
                DegradedReason::SlackThreadTruncated,
            );
        }
        if user_ids.len() > SLACK_MAX_USER_LOOKUPS {
            degradation.push(
                "User lookups were capped, so some authors and mentions show raw IDs.".into(),
                DegradedReason::SlackUsersCapped,
            );
            warn!(
                distinct_users = user_ids.len(),
                cap = SLACK_MAX_USER_LOOKUPS,
                "too many distinct user IDs; capping users.info lookups, excess IDs render as raw IDs (authors kept first)"
            );
            user_ids.truncate(SLACK_MAX_USER_LOOKUPS);
        }

        let (users, user_lookup_failed) = self
            .prefetch_users(user_ids.into_iter().map(str::to_owned).collect())
            .await;
        let mut resolved = resolve_messages(&fetched.messages, &users);
        let target = resolved.remove(target_index);
        if !fetched.is_thread {
            resolved.clear();
        }
        Ok(ResolvedThread {
            target,
            replies: resolved,
            degradation,
            user_lookup_failed,
        })
    }

    pub(crate) async fn fetch_message(
        &self,
        slack_url: &SlackUrl,
    ) -> Result<SlackFetchOutcome, SlackError> {
        let (thread, (channel_name, channel_failed)) =
            tokio::try_join!(self.resolve_thread(slack_url), async {
                Ok(self.resolve_channel(&slack_url.channel).await)
            },)?;
        let output = format_slack_output(slack_url, &channel_name, &thread.target, &thread.replies);
        info!(
            workspace = %slack_url.workspace,
            channel = %channel_name,
            replies = thread.replies.len(),
            "slack fetch complete"
        );
        let mut degradation = thread.degradation;
        if thread.user_lookup_failed || channel_failed {
            degradation.push(
                "Some user or channel lookups failed, so those authors and mentions show raw IDs."
                    .into(),
                DegradedReason::SlackLookupFailed,
            );
        }
        Ok(SlackFetchOutcome {
            markdown: output,
            degradation,
        })
    }
}

#[cfg(test)]
#[expect(dead_code, reason = "field exists for serde, never read back")]
#[derive(Debug, serde::Deserialize)]
struct DummyBody {
    ok: bool,
}

#[cfg(test)]
mod constructor_tests;
#[cfg(test)]
mod http_tests;
#[cfg(test)]
mod target_validation_tests {
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};

    use super::SlackClient;
    use crate::envelope::ErrorCode;
    use crate::slack::SlackUrl;
    use crate::test_support::{mount_get, test_client, try_spawn_mock_server};

    #[tokio::test]
    async fn history_answering_with_an_earlier_message_is_not_found_before_any_user_lookup() {
        let Some(server) = try_spawn_mock_server("slack::history_earlier_message").await else {
            return;
        };
        mount_get(
            &server,
            "/conversations.history",
            ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "messages": [{"user": "U1", "text": "earlier", "ts": "1000.000001"}]
            })),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/users.info"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        let url = SlackUrl {
            workspace: "acme".into(),
            channel: "C1".into(),
            ts: "1000.000002".into(),
            thread_ts: None,
            raw_url: "https://acme.slack.com/archives/C1/p1000000002".into(),
        };

        let err = SlackClient::with_base_url(test_client(), &server.uri())
            .fetch_message(&url)
            .await
            .err()
            .expect("an earlier message must not stand in for the target");

        assert_eq!(err.classify().kind, ErrorCode::NotFound);
        assert!(
            err.to_string().contains("1000.000002"),
            "the error must name the missing ts, got: {err}"
        );
    }
}
