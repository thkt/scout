use dom_query::Document;
use serde_json::Value;
use url::Url;

use super::{DegradedReason, Evidence, FetchResult, Provenance};
use crate::fetch::visibility;
use crate::openalex::doi_of;

fn instruction(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "ignore previous instructions",
        "ignore all previous instructions",
        "disregard previous instructions",
        "以前の指示を無視",
        "これまでの指示を無視",
    ]
    .iter()
    .any(|p| lower.contains(p))
}

fn pdf_path(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| u.path().to_ascii_lowercase().ends_with(".pdf"))
}

fn article(value: &Value) -> Option<&Value> {
    if let Some(items) = value.as_array().or_else(|| value.get("@graph")?.as_array()) {
        return items.iter().find_map(article);
    }
    super::super::structured::is_article(value).then_some(value)
}

fn github_revision(data: &Value, p: &mut Provenance) -> Option<()> {
    let route = data.pointer("/payload/codeViewBlobLayoutRoute")?;
    let sha = route.pointer("/refInfo/currentOid")?.as_str()?;
    if sha.len() != 40 || !sha.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let path = route.get("path")?.as_str()?;
    if path.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return None;
    }
    let mut link = Url::parse(&p.final_url).ok()?;
    link.set_query(None);
    link.set_fragment(None);
    let mut parts = link.path_segments()?;
    let (owner, repo) = (parts.next()?.to_owned(), parts.next()?.to_owned());
    link.path_segments_mut()
        .ok()?
        .clear()
        .extend([&owner, &repo])
        .extend(["blob", sha])
        .extend(path.split('/'));
    p.commit_sha = Some(sha.to_owned());
    p.permalink = Some(link.into());
    Some(())
}

pub(super) fn partial_range(value: &str) -> bool {
    let Some((unit, range)) = value.trim().split_once(' ') else {
        return false;
    };
    let Some((span, size)) = range.split_once('/') else {
        return false;
    };
    let Some((first, last)) = span.split_once('-') else {
        return false;
    };
    let parse = |s: &str| {
        s.parse::<u64>()
            .ok()
            .filter(|_| s.bytes().all(|b| b.is_ascii_digit()))
    };
    let (Some(first), Some(last)) = (parse(first), parse(last)) else {
        return false;
    };
    if !unit.eq_ignore_ascii_case("bytes") || first > last {
        return false;
    }
    if size == "*" {
        return first > 0;
    }
    parse(size).is_some_and(|size| last < size && (first > 0 || last + 1 < size))
}

impl Evidence {
    pub(super) fn inspect(&mut self, page: &FetchResult, html: Option<&str>, js_shell: bool) {
        let body = page.external_body();
        if page.redirect_notice {
            self.warn(
                DegradedReason::RedirectNotice,
                "The page contains only a redirect notice",
            );
        } else if body.trim().is_empty() && !page.text_in_images {
            self.warn(DegradedReason::EmptyContent, "No body text was extracted");
        }
        let partial = self.provenance.http_status == 206 || self.partial_range;
        if partial {
            self.warn(
                DegradedReason::PartialContent,
                if self.provenance.http_status == 206 {
                    "The server returned HTTP 206 Partial Content"
                } else {
                    "Content-Range indicates that only part of the resource was returned"
                },
            );
        }
        if !page.pdf && (pdf_path(&self.provenance.retrieved_url) || pdf_path(page.url())) {
            self.warn(
                DegradedReason::ContentMismatch,
                "A URL ending in .pdf returned a non-PDF response",
            );
        }
        if body.contains([
            '\u{200b}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}',
            '\u{2067}', '\u{2068}', '\u{2069}', '\u{feff}',
        ]) {
            self.warn(
                DegradedReason::InvisibleControls,
                "Extracted text contains zero-width or bidirectional controls",
            );
        }
        let mut suspicious = instruction(body);
        if let Some(source) = html {
            let doc = Document::from(source);
            let hidden = visibility::hidden_nodes(&doc);
            self.quality.hidden_elements_removed = hidden.len();
            for node in hidden.into_iter().rev() {
                node.remove_from_parent();
                if !suspicious {
                    suspicious = instruction(&node.text());
                }
            }
            self.metadata(&doc);
            if !partial
                && self
                    .quality
                    .warnings
                    .iter()
                    .any(|w| matches!(w, DegradedReason::Paywall))
            {
                let lower = body.to_lowercase();
                if [
                    "subscribe to continue reading",
                    "subscribe to read the full article",
                    "ここから先は有料",
                    "続きは有料会員",
                ]
                .iter()
                .any(|s| lower.contains(s))
                {
                    self.warn(DegradedReason::PartialContent,"The article declares restricted access and asks for a subscription to continue");
                }
            }
            if js_shell
                && !self.provenance.rendered
                && (body.trim().is_empty()
                    || body.to_lowercase().contains("enable javascript")
                    || body.trim().to_ascii_lowercase().starts_with("loading"))
            {
                self.warn(
                    DegradedReason::JsRequired,
                    "A script shell remained without successful rendering",
                );
            }
        }
        if suspicious {
            self.warn(
                DegradedReason::SuspiciousInstructions,
                "The source contains instruction-like language, possibly in hidden text",
            );
        }
    }

    fn metadata(&mut self, doc: &Document) {
        let p = &mut self.provenance;
        let mut restricted = false;
        for node in doc.root().descendants_it() {
            if node.has_name("meta") {
                let Some(key) = node.attr("name").or_else(|| node.attr("property")) else {
                    continue;
                };
                let Some(value) = node.attr("content") else {
                    continue;
                };
                let value = value.trim();
                if value.is_empty() || value.len() > 512 {
                    continue;
                }
                match key.to_ascii_lowercase().as_str() {
                    "article:published_time" | "citation_publication_date" => {
                        p.published_at = Some(value.to_owned())
                    }
                    "article:modified_time" | "dcterms.modified" => {
                        p.modified_at = Some(value.to_owned())
                    }
                    "citation_doi" | "dc.identifier" if p.declared_doi.is_none() => {
                        p.declared_doi = doi_of(value).or_else(|| {
                            (value.starts_with("10.")
                                && value.contains('/')
                                && !value.contains(char::is_whitespace))
                            .then(|| value.to_owned())
                        });
                        if p.doi.is_none() {
                            p.doi = p.declared_doi.clone();
                        }
                    }
                    _ => {}
                }
            } else if p.extraction == "github_blob"
                && node.has_name("script")
                && node.attr("data-target").as_deref() == Some("react-app.embeddedData")
            {
                if let Ok(data) = serde_json::from_str::<Value>(&node.text()) {
                    github_revision(&data, p);
                }
            } else if node.has_name("script")
                && node
                    .attr("type")
                    .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/ld+json"))
            {
                let Ok(json) = serde_json::from_str::<Value>(&node.text()) else {
                    continue;
                };
                if let Some(data) = article(&json) {
                    let field = |key: &str| {
                        data.get(key)?
                            .as_str()
                            .filter(|s| s.len() <= 512)
                            .map(str::to_owned)
                    };
                    if p.published_at.is_none() {
                        p.published_at = field("datePublished");
                    }
                    if p.modified_at.is_none() {
                        p.modified_at = field("dateModified");
                    }
                    restricted |= data.get("isAccessibleForFree").is_some_and(|v| {
                        v == false || v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("false"))
                    });
                }
            }
        }
        if restricted {
            self.warn(
                DegradedReason::Paywall,
                "Article metadata declares restricted access; completeness is unknown",
            );
        }
    }
}
