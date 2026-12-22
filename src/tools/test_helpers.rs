use crate::test_support::test_client_builder;
use std::process::ExitCode;
use std::sync::Arc;

use reqwest::redirect::Policy;
use wiremock::MockServer;

use super::*;
use crate::fetch::StaticDnsResolver;
use crate::secret_source::fixed_key;

impl CommandOutput {
    #[track_caller]
    pub(super) fn emitted_formats(self, expected_exit: ExitCode) -> (String, serde_json::Value) {
        let emit = |result, json_mode| {
            let mut stdout = Vec::new();
            let exit = crate::emit_success(result, json_mode, &mut stdout);
            assert_eq!(exit, expected_exit, "json_mode={json_mode}: {stdout:?}");
            stdout
        };
        let json = serde_json::from_slice(&emit(self.clone(), true)).unwrap();
        assert_eq!(json, serde_json::to_value(&self).unwrap());
        (String::from_utf8(emit(self, false)).unwrap(), json)
    }

    #[track_caller]
    pub(super) fn urls(&self, field: &str) -> Vec<&str> {
        self.data()[field]
            .as_array()
            .expect("array of result rows")
            .iter()
            .map(|row| row["url"].as_str().expect("result row URL"))
            .collect()
    }
}

impl Scout {
    pub(super) fn run_cli<'a>(
        &self,
        args: impl IntoIterator<Item = &'a str>,
    ) -> impl Future<Output = Result<CommandOutput, ScoutError>> {
        use crate::cli::Cli;
        use clap::Parser;
        use std::iter::once;
        let cli = Cli::try_parse_from(once("scout").chain(args)).expect("valid test command");
        self.run(cli.command)
    }
}

pub(super) fn scout_with_parallel(endpoint: &str) -> Scout {
    ScoutBuilder::with_parallel_endpoint(endpoint.into()).build()
}

impl ScoutBuilder {
    pub(super) fn with_parallel_endpoint(endpoint: String) -> Self {
        Self {
            parallel_endpoint: Some(endpoint),
            source: Some(fixed_key(Some("test-key"))),
            ..Self::default()
        }
    }

    pub(super) fn with_page_client(mut self, client: reqwest::Client) -> Self {
        self.fetch_http = Some(client);
        self.dns = Some(Arc::new(StaticDnsResolver::public()));
        self
    }
}

pub(super) fn scout_reaching(server: &MockServer, path: &str) -> (Scout, String) {
    let host = "scout-test.example";
    let addr = *server.address();
    let fetch_http = test_client_builder()
        .redirect(Policy::none())
        .resolve(host, addr)
        .build()
        .expect("test client builds");
    let scout = ScoutBuilder::default().with_page_client(fetch_http).build();
    (scout, format!("http://{host}:{}{path}", addr.port()))
}
