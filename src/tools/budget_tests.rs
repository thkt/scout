use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

use super::*;
use crate::envelope::ErrorCode;

const BUDGET: Duration = Duration::from_millis(200);
const HANG_GUARD: Duration = Duration::from_secs(10);

#[tokio::test]
async fn credential_lookup_time_counts_against_the_command_deadline() {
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
    scout.config.research_timeout = BUDGET;
    let err = timeout(
        HANG_GUARD,
        scout.run_cli(["research", "rust", "--depth", "1", "--provider", "brave"]),
    )
    .await
    .expect("command deadline must stop credential lookup")
    .unwrap_err();
    assert_eq!(err.message(), "research timed out after 0s");
    err.assert_kind(ErrorCode::Timeout);
    assert!(lookups.try_recv().unwrap().is_closed());
}
