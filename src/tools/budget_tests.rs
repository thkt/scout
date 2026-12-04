use super::test_helpers::cli_command;
use std::future::pending;
use std::time::Duration;

use tokio::time::timeout;

use super::*;
use crate::envelope::ErrorCode;
use crate::secret_source::SecretFuture;

const SLACK_URL: &str = "https://acme.slack.com/archives/C1/p1000000001";
const BUDGET: Duration = Duration::from_millis(200);
const HANG_GUARD: Duration = Duration::from_secs(10);

struct NeverAnswers;

impl SecretSource for NeverAnswers {
    fn fetch(&self, _: Credential) -> SecretFuture<'_> {
        Box::pin(pending())
    }
}

#[tokio::test]
async fn credential_lookup_time_counts_against_the_command_deadline() {
    for (args, message) in [
        (
            &["research", "rust", "--depth", "1", "--provider", "brave"][..],
            "research timed out after 0s",
        ),
        (
            &["fetch", SLACK_URL],
            "Slack fetch timed out: no response within 0s",
        ),
    ] {
        let mut scout = ScoutBuilder {
            source: Some(Arc::new(NeverAnswers)),
            ..ScoutBuilder::default()
        }
        .build();
        if args[0] == "research" {
            scout.config.research_timeout = BUDGET;
        } else {
            scout.config.slack_timeout = BUDGET;
        }
        let err = timeout(HANG_GUARD, scout.run(cli_command(args.iter().copied())))
            .await
            .expect("command deadline must stop credential lookup")
            .unwrap_err();
        assert_eq!(err.message(), message);
        assert_eq!(err.error_kind(), ErrorCode::Timeout);
        assert_eq!(err.exit_code(), 124);
    }
}
