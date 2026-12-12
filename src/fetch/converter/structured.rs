use serde_json::Value;
use url::Url;

use super::{ExtractedArticle, Extraction, html, looks_like_access_wall};

const MIN_BODY: usize = 120;

fn article_body(value: &Value) -> Option<&str> {
    if let Some(items) = value.as_array().or_else(|| value.get("@graph")?.as_array()) {
        return items
            .iter()
            .filter_map(article_body)
            .max_by_key(|s| s.len());
    }
    if !is_article(value) {
        return None;
    }
    value.get("articleBody")?.as_str().filter(|s| {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .nth(MIN_BODY - 1)
            .is_some()
    })
}

pub(super) fn is_article(value: &Value) -> bool {
    let Some(kind) = value.get("@type") else {
        return false;
    };
    let article = |v: &Value| {
        matches!(
            v.as_str(),
            Some("Article" | "NewsArticle" | "BlogPosting" | "ScholarlyArticle" | "TechArticle")
        )
    };
    article(kind)
        || kind
            .as_array()
            .is_some_and(|types| types.iter().any(article))
}

fn blob_code(value: &Value) -> Option<String> {
    let payload = value.get("payload")?;
    let blob = payload
        .get("codeViewBlobLayoutRoute.StyledBlob")
        .or_else(|| payload.pointer("/codeViewBlobLayoutRoute/StyledBlob"))
        .or_else(|| payload.get("blob"))?;
    let lines = blob.get("rawLines")?.as_array()?;
    let source = lines
        .iter()
        .map(Value::as_str)
        .collect::<Option<Vec<_>>>()?
        .join("\n");
    (!source.trim().is_empty()).then_some(source)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

pub(in crate::fetch) fn recover(source: &str, url: &Url) -> Option<ExtractedArticle> {
    let github = url.host_str() == Some("github.com")
        && url.path_segments()?.nth(2) == Some("blob")
        && source.contains("react-app.embeddedData");
    if !github && !source.contains("articleBody") {
        return None;
    }
    let doc = html::parse(source);
    let title = html::document_title(&doc);
    let raw = html::raw_text(doc.root());
    if (!github
        && raw
            .chars()
            .filter(|c| !c.is_whitespace())
            .nth(MIN_BODY - 1)
            .is_some())
        || looks_like_access_wall(title.as_deref().unwrap_or_default(), &raw, title.as_deref())
    {
        return None;
    }
    let content_html = doc
        .root()
        .descendants_it()
        .filter(|node| node.has_name("script"))
        .find_map(|node| {
            if github {
                if node.attr("data-target").as_deref() != Some("react-app.embeddedData") {
                    return None;
                }
            } else if !node
                .attr("type")
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/ld+json"))
            {
                return None;
            }
            let data: Value = serde_json::from_str(&node.text()).ok()?;
            if github {
                let code = blob_code(&data)?;
                Some(format!("<pre><code>{}</code></pre>", escape(&code)))
            } else {
                Some(format!("<p>{}</p>", escape(article_body(&data)?)))
            }
        })?;
    Some(ExtractedArticle {
        title,
        byline: None,
        published_time: None,
        content_html,
        extraction: if github {
            Extraction::GithubBlob
        } else {
            Extraction::JsonLd
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::converter::test_helpers::convert;

    #[test]
    fn recover_only_substantial_article_text_from_thin_pages() {
        let url = Url::parse("https://example.org/post").unwrap();
        for (kind, count, visible, expected) in [
            ("Article", 120, "Loading", true),
            ("Article", 119, "", false),
            ("Organization", 120, "", false),
            ("NewsArticle", 120, "Access denied", false),
            ("BlogPosting", 120, &"字".repeat(120), false),
        ] {
            let data = serde_json::json!({"@graph":[{"@type":["Thing", kind], "articleBody":"語".repeat(count)}]});
            let source = format!(
                r#"<title>Title</title><script type="application/ld+json">{data}</script><p>{visible}</p>"#
            );
            let result = recover(&source, &url);
            assert_eq!(result.is_some(), expected);
            if let Some(article) = result {
                assert!(convert(&article).markdown().contains(&"語".repeat(count)));
            }
        }
    }

    #[test]
    fn github_code_is_literal_and_scoped_to_blob_pages() {
        let source = r#"<script data-target="react-app.embeddedData">{"payload":{"blob":{"rawLines":["<b>&amp;</b>","second"]}}}</script>"#;
        for host in ["github.com", "example.org"] {
            let url = Url::parse(&format!("https://{host}/org/repo/blob/main/file")).unwrap();
            let result = recover(source, &url);
            assert_eq!(result.is_some(), host == "github.com");
            if let Some(article) = result {
                assert!(
                    convert(&article)
                        .body()
                        .contains("```\n<b>&amp;</b>\nsecond\n```")
                );
            }
        }
    }
}
