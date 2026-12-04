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

    #[test]
    fn search_results_keep_url_and_title_and_default_the_missing_description() {
        use serde_json::json;
        for (body, url, title, description) in [
            (
                json!({"web":{"results":[{"url":"https://example.com","title":"Example","description":"snippet"}]}}),
                "https://example.com",
                "Example",
                "snippet",
            ),
            (
                json!({"web":{"results":[{"url":"https://example.com","title":"Example"}]}}),
                "https://example.com",
                "Example",
                "",
            ),
            (
                json!({"type":"search","mixed":{"main":[]},"web":{"type":"search","results":[
                    {"url":"https://a.com","title":"A","description":"d","extra_field":"ignored"}
                ]}}),
                "https://a.com",
                "A",
                "d",
            ),
        ] {
            let response: WebSearchResponse = serde_json::from_str(&body.to_string()).unwrap();
            assert_eq!(
                serde_json::to_value(response.into_results()).unwrap(),
                json!([
                    {"url":url, "title":title, "description":description}
                ])
            );
        }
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
