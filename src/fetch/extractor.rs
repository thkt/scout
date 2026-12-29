use dom_query::{Document, NodeId, NodeRef};
use serde::Serialize;
use url::Url;

use super::converter::{html, structured};

mod byline;
mod toc;

pub(super) struct ExtractedArticle {
    pub(super) title: Option<String>,
    pub(super) byline: Option<String>,
    pub(super) published_time: Option<String>,
    pub(super) body: ArticleBody,
    pub(super) extraction: Extraction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Extraction {
    PlainText,
    PdfText,
    Document,
    JsonLd,
    GithubBlob,
    GithubIssue,
    #[serde(rename = "raw")]
    EmptyMain,
    #[serde(rename = "raw")]
    RawRequested,
}

pub(super) fn extract_document(
    document: Document,
    url: &Url,
    raw: bool,
    publication: &structured::Publication,
) -> ExtractedArticle {
    let title = html::document_title(&document);
    let empty = super::converter::empty_main(&document);
    if raw || empty {
        return ExtractedArticle {
            title,
            byline: None,
            published_time: None,
            body: if raw {
                ArticleBody::whole(document)
            } else {
                ArticleBody::select(document)
            },
            extraction: if empty {
                Extraction::EmptyMain
            } else {
                Extraction::RawRequested
            },
        };
    }
    let byline = publication
        .author
        .clone()
        .or_else(|| byline::article_signature(&document));

    document.select("nav").remove();
    let base = super::document_base(&document, url);
    let base = base.as_ref().unwrap_or(url);
    let body = ArticleBody::select(document);
    let area = body.reading_area();
    area.normalize();
    let mut links = Vec::new();
    let mut indexes = Vec::new();
    for node in area.descendants_it() {
        let Some(name) = node.qual_name_ref() else {
            continue;
        };
        match name.local.as_ref() {
            "ol" | "ul" => indexes.extend(toc::sidebar_index(node)),
            "a" => links.push((node, "href")),
            "img" => links.push((node, "src")),
            _ => {}
        }
    }
    toc::remove_repeated_indexes(area, indexes);
    for (node, attr) in links {
        if let Some(value) = node.attr(attr)
            && !value.starts_with('#')
            && !value.is_empty()
            && Url::parse(&value).is_err()
            && let Ok(target) = base.join(&value)
            && matches!(target.scheme(), "http" | "https")
        {
            node.set_attr(attr, target.as_str());
        }
    }
    ExtractedArticle {
        title,
        byline,
        published_time: publication.date.clone(),
        body,
        extraction: Extraction::Document,
    }
}

#[cfg(test)]
pub(super) fn extract_article(html: &str, url: &str, raw: bool) -> ExtractedArticle {
    let doc = html::parse(html);
    let url = Url::parse(url).unwrap();
    let publication = structured::publication(&doc, &url);
    extract_document(doc, &url, raw, &publication)
}

pub(super) struct ArticleBody {
    document: Document,
    area: NodeId,
}

impl ArticleBody {
    pub(super) fn whole(document: Document) -> Self {
        Self {
            area: document.root().id,
            document,
        }
    }

    pub(super) fn select(document: Document) -> Self {
        for selector in ["main, [role=main i]", "article"] {
            match document.select(selector).nodes() {
                [node] => {
                    return Self {
                        area: node.id,
                        document,
                    };
                }
                [] => continue,
                _ => break,
            }
        }
        Self::whole(document)
    }

    pub(super) fn reading_area(&self) -> NodeRef<'_> {
        self.document
            .tree
            .get(&self.area)
            .expect("selected reading area")
    }
}

impl ExtractedArticle {
    pub(super) fn document(&self) -> &Document {
        &self.body.document
    }

    pub(super) fn content(&self) -> NodeRef<'_> {
        if matches!(
            self.extraction,
            Extraction::RawRequested | Extraction::EmptyMain
        ) {
            self.document().root()
        } else {
            self.body.reading_area()
        }
    }

    #[cfg(test)]
    fn content_html(&self) -> String {
        self.content().html().to_string()
    }
}

#[cfg(test)]
mod tests;
