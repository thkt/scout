use std::slice;

use serde_json::Value;
use url::{Position, Url};

use super::{ExtractedArticle, Extraction, html, looks_like_access_wall};

const MIN_BODY: usize = 120;

fn substantial(text: &str) -> bool {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .nth(MIN_BODY - 1)
        .is_some()
}

fn collect_articles(mut value: Value, articles: &mut Vec<Value>) {
    if let Value::Array(items) = value {
        for item in items {
            collect_articles(item, articles);
        }
    } else if let Some(graph) = value.get_mut("@graph") {
        collect_articles(graph.take(), articles);
    } else if is_article(&value) {
        articles.push(value);
    }
}

pub(in crate::fetch) fn page_article(doc: &dom_query::Document, url: &Url) -> Option<Value> {
    let mut articles = Vec::new();
    for node in doc.root().descendants_it() {
        if node.has_name("script")
            && node
                .attr("type")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/ld+json"))
            && let Ok(data) = serde_json::from_str(&node.text())
        {
            collect_articles(data, &mut articles);
        }
    }
    let single = articles.len() == 1;
    let mut matching = articles.into_iter().filter(|article| {
        let target = ["mainEntityOfPage", "url", "@id"].iter().find_map(|key| {
            let value = article.get(*key)?;
            value.as_str().or_else(|| value["@id"].as_str())
        });
        target.map_or(single, |target| {
            url.join(target)
                .is_ok_and(|other| other[..Position::AfterQuery] == url[..Position::AfterQuery])
        })
    });
    let article = matching.next()?;
    matching.next().is_none().then_some(article)
}

fn metadata_value(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty() && value.len() <= 512).then_some(value)
}

pub(super) fn meta_field(node: dom_query::NodeRef<'_>) -> Option<(String, String)> {
    let key = node.attr("name").or_else(|| node.attr("property"))?;
    let content = node.attr("content")?;
    let value = metadata_value(&content)?;
    Some((key.to_ascii_lowercase(), value.to_owned()))
}

#[derive(Default)]
pub(in crate::fetch) struct Publication {
    pub(in crate::fetch) author: Option<String>,
    pub(in crate::fetch) date: Option<String>,
    pub(in crate::fetch) date_source: Option<String>,
}

pub(in crate::fetch) fn publication(
    doc: &dom_query::Document,
    article: Option<&Value>,
) -> Publication {
    let mut names = Vec::new();
    let mut published = None;
    for (key, value) in doc
        .select("head meta[content]")
        .nodes()
        .iter()
        .copied()
        .filter_map(meta_field)
    {
        match key.as_str() {
            "author" | "article:author" | "parsely-author" | "dc.creator" | "dcterms.creator"
            | "citation_author"
                if Url::parse(&value).is_err() && !names.contains(&value) =>
            {
                names.push(value);
            }
            "article:published_time"
            | "citation_publication_date"
            | "parsely-pub-date"
            | "dcterms.issued" => published = Some((value, format!("meta:{key}"))),
            _ => {}
        }
    }
    if let Some(data) = article {
        if names.is_empty() {
            let author = &data["author"];
            let authors = author
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_else(|| slice::from_ref(author));
            names.extend(
                authors
                    .iter()
                    .filter_map(|a| a.as_str().or_else(|| a["name"].as_str()))
                    .filter_map(metadata_value)
                    .filter(|s| Url::parse(s).is_err())
                    .map(str::to_owned),
            );
        }
        published = published.or_else(|| {
            data["datePublished"]
                .as_str()
                .and_then(metadata_value)
                .map(|date| (date.to_owned(), "json_ld:datePublished".to_owned()))
        });
    }
    let (date, date_source) = published.unzip();
    Publication {
        author: (!names.is_empty()).then(|| names.join(", ")),
        date,
        date_source,
    }
}

fn is_article(value: &Value) -> bool {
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

fn github_issue(doc: &dom_query::Document) -> Option<ExtractedArticle> {
    let opening = doc.select("#issue-body-viewer [data-testid=markdown-body]");
    let mut content_html = opening.nodes().first()?.html().to_string();
    let scripts = doc.select("script[type='application/ld+json' i]");
    let data = scripts.nodes().iter().find_map(|node| {
        let data: Value = serde_json::from_str(&node.text()).ok()?;
        (data["@type"] == "DiscussionForumPosting").then_some(data)
    })?;
    for reply in &doc.select("#issue-timeline > li") {
        let body = reply.select("[data-testid=markdown-body]");
        if !body.is_empty() {
            content_html.push_str(&reply.select("[data-testid=comment-header] h3").html());
            content_html.push_str(&body.html());
        }
    }
    Some(ExtractedArticle {
        title: data["headline"].as_str().map(str::to_owned),
        byline: data["author"]["name"].as_str().map(str::to_owned),
        published_time: data["datePublished"].as_str().map(str::to_owned),
        document: html::parse(&content_html),
        extraction: Extraction::GithubIssue,
    })
}

pub(in crate::fetch) fn recover(
    doc: &dom_query::Document,
    source: &str,
    url: &Url,
) -> Option<ExtractedArticle> {
    let route = (url.host_str(), url.path_segments()?.nth(2));
    let blob =
        route == (Some("github.com"), Some("blob")) && source.contains("react-app.embeddedData");
    if !blob && !source.contains("articleBody") {
        return None;
    }
    if route == (Some("github.com"), Some("issues")) {
        return github_issue(doc);
    }
    let title = html::document_title(doc);
    let raw = html::raw_text(doc.root());
    if (!blob && substantial(&raw))
        || looks_like_access_wall(title.as_deref().unwrap_or_default(), &raw, title.as_deref())
    {
        return None;
    }
    let mut publication_fields = Publication::default();
    let content_html = if blob {
        let scripts = doc.select("script[data-target='react-app.embeddedData']");
        let code = scripts
            .nodes()
            .iter()
            .find_map(|node| blob_code(&serde_json::from_str(&node.text()).ok()?))?;
        format!("<pre><code>{}</code></pre>", escape(&code))
    } else {
        let article = page_article(doc, url)?;
        let text = article["articleBody"]
            .as_str()
            .filter(|body| substantial(body))?;
        publication_fields = publication(doc, Some(&article));
        format!("<p>{}</p>", escape(text))
    };
    Some(ExtractedArticle {
        title,
        byline: publication_fields.author,
        published_time: publication_fields.date,
        document: html::parse(&content_html),
        extraction: if blob {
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

    fn recover(source: &str, url: &Url) -> Option<ExtractedArticle> {
        super::recover(&html::parse(source), source, url)
    }

    #[test]
    fn github_issue_keeps_the_opening_post_before_longer_replies() {
        let url = Url::parse("https://github.com/team/project/issues/42").unwrap();
        let page = r#"<title>Question</title>
            <script type="application/ld+json">{"@type":"DiscussionForumPosting","headline":"Question","author":{"name":"Alex"},"datePublished":"2026-01-02","articleBody":"Original request"}</script>
            <nav>Unrelated navigation</nav>
            <div id="issue-body-viewer"><div data-testid="markdown-body"><p>Original request</p></div>Reactions</div>
            <ol id="issue-timeline">
              <li><div data-testid="comment-header"><h3>Andy commented</h3></div>
                  <div data-testid="markdown-body"><p>First reply</p></div>Reactions</li>
              <li><div data-testid="comment-header"><h3>Hidden comment</h3></div></li>
              <li><div data-testid="markdown-body"><p>Second reply</p></div></li>
            </ol>"#;
        let source = page.replace("First reply", &"First reply. ".repeat(100));
        let article = recover(&source, &url).expect("issue");
        let result = convert(&article);
        let text = result.markdown();
        assert!(text.contains("Alex") && text.contains("2026-01-02"));
        assert!(!text.contains("Unrelated navigation") && !text.contains("Reactions"));
        assert!(text.contains("Andy commented") && !text.contains("Hidden comment"));
        let (_, replies) = text.split_once("Original request").unwrap();
        assert!(
            replies
                .split_once("First reply")
                .unwrap()
                .1
                .contains("Second reply")
        );
        let other = Url::parse("https://example.org/team/project/issues/42").unwrap();
        assert!(recover(&source, &other).is_none());
        assert!(recover(&source.replace("id=\"issue-body-viewer\"", "hidden"), &url).is_none());
    }

    #[test]
    fn unrelated_or_ambiguous_articles_do_not_replace_a_page() {
        let url = Url::parse("https://example.org/post?id=1").unwrap();
        let article = serde_json::json!({"@type":"Article","articleBody":"Text. ".repeat(40)});
        for data in [
            serde_json::json!([article, {"@type":"Article","articleBody":"Other. ".repeat(50)}]),
            serde_json::json!({"@type":"Article","url":"?id=2","articleBody":"Other. ".repeat(50)}),
            serde_json::json!({"@type":"Article","@id":"https://other.org/post","articleBody":"Other. ".repeat(50)}),
        ] {
            let source =
                format!(r#"<script type="application/ld+json">{data}</script><main></main>"#);
            assert!(recover(&source, &url).is_none());
        }
    }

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
