use serde::{Deserialize, Serialize};
use tracing::warn;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub(crate) struct SearchResult {
    pub(crate) url: String,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) description: String,
}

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
        match self.web {
            Some(mut web) => {
                web.results
                    .retain(|result| !result.url.contains(['\r', '\n']));
                web.results
            }
            None => {
                warn!("Brave returned 200 with no `web` object; reporting zero results");
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_results() {
        let body = r#"{
            "web": {
                "results": [
                    {"url": "https://example.com", "title": "Example", "description": "snippet"}
                ]
            }
        }"#;
        let parsed: WebSearchResponse = serde_json::from_str(body).unwrap();
        let results = parsed.into_results();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].url, "https://example.com");
        assert_eq!(results[0].title, "Example");
        assert_eq!(results[0].description, "snippet");
    }

    #[test]
    fn tolerates_missing_description() {
        let body = r#"{
            "web": {
                "results": [
                    {"url": "https://example.com", "title": "Example"}
                ]
            }
        }"#;
        let parsed: WebSearchResponse = serde_json::from_str(body).unwrap();
        let results = parsed.into_results();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].description, "");
    }

    #[test]
    fn tolerates_unknown_fields() {
        let body = r#"{
            "type": "search",
            "mixed": {"main": []},
            "web": {
                "type": "search",
                "results": [
                    {"url": "https://a.com", "title": "A", "description": "d", "extra_field": "ignored"}
                ]
            }
        }"#;
        let parsed: WebSearchResponse = serde_json::from_str(body).unwrap();
        let results = parsed.into_results();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].url, "https://a.com");
    }

    #[tracing_test::traced_test]
    #[test]
    fn missing_web_object_warns() {
        let parsed: WebSearchResponse = serde_json::from_str("{}").unwrap();

        assert!(parsed.into_results().is_empty());
        assert!(
            logs_contain("no `web` object"),
            "a missing web object must be visible to the operator"
        );
    }

    #[tracing_test::traced_test]
    #[test]
    fn genuinely_empty_results_do_not_warn() {
        let body = r#"{"web": {"results": []}}"#;
        let parsed: WebSearchResponse = serde_json::from_str(body).unwrap();

        assert!(parsed.into_results().is_empty());
        assert!(
            !logs_contain("no `web` object"),
            "an ordinary empty search must not warn"
        );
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
