use std::future::pending;
use std::time::Duration;

use tokio::time::timeout;

use super::*;
use crate::envelope::ErrorCode;
use crate::search::{Lang, Provider};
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
async fn research_budget_runs_out_while_the_brave_key_lookup_hangs() {
    let scout = ScoutBuilder::for_test()
        .with_secret_source(Arc::new(NeverAnswers))
        .with_research_timeout(BUDGET)
        .build();
    let run = scout.run(Command::Research(ResearchParams {
        depth: 1,
        search: SearchParams {
            provider: Some(Provider::Brave),
            query: Some("rust".into()),
            lang: Lang::Auto,
        },
    }));
    let err = timeout(HANG_GUARD, run)
        .await
        .expect("the research budget must stop a hanging key lookup")
        .expect_err("a hanging key lookup must exhaust the research budget");

    assert_eq!(err.message(), "research timed out after 0s");
    assert_eq!(err.error_kind(), ErrorCode::Timeout);
    assert_eq!(err.exit_code(), 124);
}

#[tokio::test]
async fn slack_budget_runs_out_while_the_slack_token_lookup_hangs() {
    let scout = ScoutBuilder::for_test()
        .with_secret_source(Arc::new(NeverAnswers))
        .with_slack_timeout(BUDGET)
        .build();
    let run = scout.run(Command::Fetch(FetchParams::for_test(SLACK_URL)));
    let err = timeout(HANG_GUARD, run)
        .await
        .expect("the Slack budget must stop a hanging token lookup")
        .expect_err("a hanging token lookup must exhaust the Slack budget");

    assert_eq!(
        err.message(),
        "Slack fetch timed out: no response within 0s"
    );
    assert_eq!(err.error_kind(), ErrorCode::Timeout);
    assert_eq!(err.exit_code(), 124);
}
