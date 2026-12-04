use super::test_helpers::cli_command;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

use super::*;
use crate::envelope::ErrorCode;

const SLACK_URL: &str = "https://acme.slack.com/archives/C1/p1000000001";
const BUDGET: Duration = Duration::from_millis(200);
const HANG_GUARD: Duration = Duration::from_secs(10);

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
        let (started, mut lookups) = mpsc::unbounded_channel();
        let mut scout = ScoutBuilder {
            source: Some(Box::new(move |_| {
                let (finish, wait) = oneshot::channel();
                started.send(finish).unwrap();
                Box::pin(async move { wait.await.unwrap() })
            })),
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
        err.assert_kind(ErrorCode::Timeout);
        assert!(lookups.try_recv().unwrap().is_closed());
    }
}
