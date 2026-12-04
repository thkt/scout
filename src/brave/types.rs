use crate::search::{SearchResult, is_search_url_line};
use serde::Deserialize;
use tracing::warn;

#[derive(Debug, Deserialize)]
pub(super) struct WebSearchResponse {
    pub(super) web: Option<WebSearch>,
}

#[derive(Debug, Deserialize)]
pub(super) struct WebSearch {
    #[serde(default)]
    pub(super) results: Vec<SearchResult>,
}

impl WebSearchResponse {
    pub(super) fn into_results(self) -> Vec<SearchResult> {
        let Some(mut web) = self.web else {
            warn!("Brave returned 200 with no `web` object; reporting zero results");
            return Vec::new();
        };
        web.results.retain(|result| is_search_url_line(&result.url));
        web.results
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::log_events;

    #[test]
    fn search_results_keep_url_and_title_and_default_the_missing_description() {
        use serde_json::json;
        for (url, title) in [("https://example.com", "Example"), ("https://a.com", "A")] {
            for description in [None, Some("snippet"), Some("d")] {
                let mut row = json!({"url":url, "title":title});
                if let Some(text) = description {
                    row["description"] = json!(text);
                }
                let plain = json!({"web":{"results":[row]}});
                row["extra_field"] = json!("ignored");
                let extended = json!({"type":"search","mixed":{"main":[]},"web":{"type":"search","results":[row]}});
                for body in [plain, extended] {
                    let response: WebSearchResponse =
                        serde_json::from_str(&body.to_string()).unwrap();
                    let expected = json!([{"url":url, "title":title, "description":description.unwrap_or_default()}]);
                    assert_eq!(
                        serde_json::to_value(response.into_results()).unwrap(),
                        expected
                    );
                }
            }
        }
    }

    #[tracing_test::traced_test]
    #[test]
    fn empty_results_warn_only_if_the_web_object_is_absent() {
        for (body, warnings) in [
            (r#"{"web":{"results":[]}}"#, 0),
            (r#"{"web":{}}"#, 0),
            ("{}", 1),
            (r#"{"web":null}"#, 2),
        ] {
            let parsed: WebSearchResponse = serde_json::from_str(body).unwrap();
            assert!(parsed.into_results().is_empty());
            logs_assert(log_events(["no `web` object"], warnings..=warnings));
        }
    }

    #[test]
    fn result_missing_required_field_fails_the_parse() {
        for body in [
            r#"{"web": {"results": [{"title": "no url"}]}}"#,
            r#"{"web": {"results": [{"url": "https://a.test"}]}}"#,
        ] {
            assert!(
                serde_json::from_str::<WebSearchResponse>(body).is_err(),
                "a result without url or title must not parse: {body}"
            );
        }
    }
}
