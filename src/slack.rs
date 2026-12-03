use crate::classify::{Classification, Classify};
use crate::envelope::ErrorCode;

mod client;
pub(crate) use client::{SlackClient, TOKEN_VAR};

mod format;
pub(crate) use format::truncate_slack_output;
pub(in crate::slack) use format::{
    Message, ResolvedMessage, format_slack_output, resolve_messages,
};

mod mention;
pub(in crate::slack) use mention::{mention_ids, resolved_display_name, substitute_mentions};

mod url;
pub(crate) use url::{SlackUrl, parse_slack_url};

#[derive(Debug, thiserror::Error)]
pub(crate) enum SlackError {
    #[error("SLACK_TOKEN is not set — export a User OAuth token (xoxp-…)")]
    TokenNotSet,

    #[error("SLACK_TOKEN must be a User OAuth token (xoxp-…)")]
    TokenWrongType,

    #[error("Slack API error: {error}")]
    Api { error: String },

    #[error("Slack API rate limit exceeded")]
    RateLimited { retry_after: Option<u64> },

    #[error("Slack API returned HTTP {0}")]
    Server(u16),

    #[error("Slack request failed: {0}")]
    Network(#[source] reqwest::Error),

    #[error("Slack fetch timed out: {0}")]
    Timeout(String),

    #[error("Slack response decode error: {0}")]
    Decode(String),
}

impl From<reqwest::Error> for SlackError {
    fn from(e: reqwest::Error) -> Self {
        Self::Network(e.without_url())
    }
}

impl Classify for SlackError {
    fn classify(&self) -> Classification {
        match self {
            Self::TokenNotSet => Classification::from(ErrorCode::UsageError).with_hint(
                "Export a User OAuth token (xoxp-…) to SLACK_TOKEN, or on macOS add it to the Keychain: security add-generic-password -s SLACK_TOKEN -a \"$USER\" -U -w",
            ),
            Self::TokenWrongType => Classification::from(ErrorCode::UsageError).with_hint(
                "Replace SLACK_TOKEN (env var, or the macOS Keychain item of that service name) with a User OAuth token (xoxp-…)",
            ),
            // source: https://docs.slack.dev/reference/methods/conversations.replies
            Self::Api { error } => match error.as_str() {
                "access_denied"
                | "accesslimited"
                | "account_inactive"
                | "ekm_access_denied"
                | "enterprise_is_restricted"
                | "invalid_auth"
                | "missing_scope"
                | "no_permission"
                | "not_allowed_token_type"
                | "not_authed"
                | "team_access_not_granted"
                | "token_expired"
                | "token_revoked"
                | "two_factor_setup_required" => Classification::from(ErrorCode::UsageError),
                "invalid_arguments" => Classification::from(ErrorCode::DataError),
                "channel_not_found" | "message_not_found" | "thread_not_found" => {
                    Classification::from(ErrorCode::NotFound)
                }
                s if s.starts_with("message ") && s.contains("not found") => {
                    Classification::from(ErrorCode::NotFound)
                }
                "internal_error" | "service_unavailable" | "fatal_error" | "team_added_to_org" => {
                    Classification::transient_retry()
                }
                "org_login_required" => Classification::from(ErrorCode::TempFailure)
                    .with_hint("Retry after the workspace's Enterprise migration completes"),
                "invalid_cursor" => Classification::from(ErrorCode::TempFailure)
                    .with_hint("Re-run to restart thread paging from the first page"),
                "invalid_arg_name" | "deprecated_endpoint" | "method_deprecated" => {
                    Classification::from(ErrorCode::Internal)
                }
                _ => Classification::from(ErrorCode::Unknown),
            },
            Self::RateLimited { retry_after } => Classification::transient_retry().with_retry_after(*retry_after),
            Self::Server(_) => Classification::transient_retry(),
            Self::Network(re) => Classification::from_reqwest(re),
            Self::Timeout(_) => Classification::timeout_retry(),
            Self::Decode(_) => Classification::from(ErrorCode::Internal),
        }
    }
}

#[cfg(test)]
mod classify_tests;
#[cfg(test)]
mod network_error_tests {
    use super::SlackError;
    use crate::test_support::connection_refused_error;

    #[tokio::test]
    async fn reqwest_conversion_drops_the_url() {
        let Some(err) = connection_refused_error("slack::url_strip").await else {
            return;
        };
        let with_url = err.to_string();

        let converted = SlackError::from(err).to_string();

        assert!(
            with_url.contains("should-refuse"),
            "the fixture must start out carrying its URL, got: {with_url}"
        );
        assert!(
            !converted.contains("should-refuse"),
            "the converted error must not carry the URL, got: {converted}"
        );
    }
}
