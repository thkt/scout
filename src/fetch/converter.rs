use std::borrow::Cow;

pub(crate) mod evidence;
mod garble;
pub(super) mod html;
mod signals;
pub(super) mod structured;
use dom_query::{Document, NodeRef};
use serde_json::{Map, Value};

use super::PdfPages;
use super::extractor::{ExtractedArticle, Extraction};
use crate::envelope::DegradedReason;
use crate::yaml::{neutralize_yaml_markers, write_yaml_str, write_yaml_str_whole};
use signals::{WallSignal, content_image, html_signals};

#[derive(Debug)]
pub(crate) struct FetchResult {
    pub(crate) evidence: Option<Box<evidence::Evidence>>,
    url: String,
    pub(super) source: Option<String>,
    markdown: String,
    extraction: Extraction,
    body_start_byte: usize,
    decode_uncertain: bool,
    access_wall: WallSignal,
    pub(super) doi_warning: Option<DegradedReason>,
    redirect_notice: Option<Refresh>,
    text_in_images: bool,
    pdf_garbled: bool,
    pub(super) incomplete_range: bool,
}

impl FetchResult {
    fn new(
        url: String,
        extraction: Extraction,
        fields: &str,
        text: &str,
        decode_uncertain: bool,
    ) -> Self {
        let mut markdown = format!("---\n{fields}---\n\n");
        let body_start_byte = markdown.len();
        let text = if text.contains('\r') {
            Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
        } else {
            Cow::Borrowed(text)
        };
        markdown.push_str(&neutralize_yaml_markers(&text));
        Self {
            evidence: None,
            source: None,
            url,
            markdown,
            extraction,
            body_start_byte,
            decode_uncertain,
            access_wall: WallSignal::None,
            doi_warning: None,
            redirect_notice: None,
            text_in_images: false,
            pdf_garbled: false,
            incomplete_range: false,
        }
    }

    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    // why-not: serde_json::to_value(&self) copies both the full source and Markdown. Evidence output also relies on field order.
    pub(crate) fn into_json(self) -> serde_json::Result<Value> {
        let mut data = Map::new();
        if let Some(evidence) = self.evidence {
            data.insert("evidence".into(), serde_json::to_value(evidence)?);
        }
        data.insert("url".into(), Value::String(self.url));
        if let Some(source) = self.source {
            data.insert("source".into(), Value::String(source));
        }
        data.insert("markdown".into(), Value::String(self.markdown));
        Ok(Value::Object(data))
    }

    pub(crate) fn into_markdown(self) -> String {
        self.markdown
    }

    pub(crate) fn markdown(&self) -> &str {
        &self.markdown
    }

    pub(crate) fn external_body(&self) -> &str {
        &self.markdown[self.body_start_byte..]
    }

    pub(crate) fn has_no_body(&self) -> bool {
        self.extraction == Extraction::EmptyMain || blank(self.external_body())
    }

    pub(crate) fn needs_open_access_copy(&self) -> bool {
        self.access_wall == WallSignal::Blocked || self.redirect_notice.is_some()
    }

    pub(super) fn immediate_refresh(&self) -> Option<&str> {
        match &self.redirect_notice {
            Some(Refresh::Immediate(target)) => Some(target),
            _ => None,
        }
    }

    pub(crate) fn pdf(&self) -> bool {
        self.extraction == Extraction::PdfText
    }

    pub(crate) fn degradations(&self) -> impl Iterator<Item = &'static PageDegradation> {
        PAGE_DEGRADATIONS.iter().filter(|d| (d.applies_to)(self))
    }

    #[cfg(test)]
    pub(crate) fn for_test(
        url: &str,
        markdown: impl Into<String>,
        empty_main: bool,
        decode_uncertain: bool,
    ) -> Self {
        Self {
            markdown: markdown.into(),
            body_start_byte: 0,
            extraction: if empty_main {
                Extraction::EmptyMain
            } else {
                Extraction::Document
            },
            ..plain_text_result("", url.into(), decode_uncertain)
        }
    }
}

pub(crate) struct PageDegradation {
    pub(crate) reason: DegradedReason,
    pub(crate) applies_to: fn(&FetchResult) -> bool,
    pub(crate) markdown: &'static str,
    pub(crate) fetch_note: &'static str,
}

const PAGE_DEGRADATIONS: [PageDegradation; 11] = [
    PageDegradation {
        reason: DegradedReason::AmbiguousDoi,
        applies_to: |page| matches!(page.doi_warning, Some(DegradedReason::AmbiguousDoi)),
        markdown: "> Note: The page declares conflicting DOIs. Verify the citation.\n\n",
        fetch_note: "The page declares conflicting DOIs. Verify the citation.",
    },
    PageDegradation {
        reason: DegradedReason::PossibleAccessWall,
        applies_to: |page| page.access_wall == WallSignal::Possible,
        markdown: "> Note: This page may contain an access challenge. Check the extracted text.\n\n",
        fetch_note: "This page may contain an access challenge. Check the extracted text.",
    },
    PageDegradation {
        reason: DegradedReason::DoiMismatch,
        applies_to: |page| matches!(page.doi_warning, Some(DegradedReason::DoiMismatch)),
        markdown: "> Note: The page declares a different DOI from the requested work. Verify the citation.\n\n",
        fetch_note: "The page declares a different DOI from the requested work. Verify the citation",
    },
    PageDegradation {
        reason: DegradedReason::EmptyMain,
        applies_to: |page| {
            page.extraction == Extraction::EmptyMain
                && !blank(page.external_body())
                && page.access_wall != WallSignal::Blocked
        },
        markdown: "> Note: The main content area has no readable text. The remaining text may be site navigation or a footer.\n\n",
        fetch_note: "The main content area has no readable text. The remaining text may be site navigation or a footer.",
    },
    PageDegradation {
        reason: DegradedReason::EmptyContent,
        applies_to: |page| {
            page.redirect_notice.is_none() && !page.text_in_images && blank(page.external_body())
        },
        markdown: "> Note: No body text was extracted.\n\n",
        fetch_note: "No body text was extracted",
    },
    PageDegradation {
        reason: DegradedReason::RedirectNotice,
        applies_to: |page| page.redirect_notice.is_some(),
        markdown: "> Note: The page contains only a redirect notice.\n\n",
        fetch_note: "The page contains only a redirect notice",
    },
    PageDegradation {
        reason: DegradedReason::DecodeUncertain,
        applies_to: |page| page.decode_uncertain,
        markdown: "> Note: Character encoding could not be determined; the body is a best-effort decode and may be garbled.\n\n",
        fetch_note: "Character encoding could not be determined; the body is a best-effort decode and may be garbled. Do not trust it as a faithful primary source.",
    },
    PageDegradation {
        reason: DegradedReason::AccessWall,
        applies_to: |page| page.access_wall == WallSignal::Blocked,
        markdown: "> Note: This page looks like a login, access-denied, bot-check or not-found page, not the requested content.\n\n",
        fetch_note: "This page looks like a login, access-denied, bot-check or not-found page, not the requested content. Do not trust it as the requested source.",
    },
    PageDegradation {
        reason: DegradedReason::TextInImages,
        applies_to: |page| page.text_in_images,
        markdown: "> Note: The extracted body is short and the page contains images; the content may be inside the images. Save an image with scout fetch <image URL> --output <path> to read it.\n\n",
        fetch_note: "The extracted body is short and the page contains images; the content may be inside the images. Save an image with scout fetch <image URL> --output <path> to read it.",
    },
    PageDegradation {
        reason: DegradedReason::PdfRangeIncomplete,
        applies_to: |page| page.incomplete_range,
        markdown: "> Note: The PDF ended before the requested last page. Only available pages are included.\n\n",
        fetch_note: "The PDF ended before the requested last page. Only available pages are included.",
    },
    PageDegradation {
        reason: DegradedReason::PdfTextGarbled,
        applies_to: |page| page.pdf_garbled,
        markdown: "> Note: The text extracted from this PDF looks garbled. Do not trust it as a faithful primary source.\n\n",
        fetch_note: "The text extracted from this PDF looks garbled. Do not trust it as a faithful primary source.",
    },
];

#[derive(Debug)]
enum Refresh {
    Notice,
    Immediate(String),
}

fn refresh_target(document: &Document, url: &str) -> Option<Refresh> {
    let metas = document.select("meta[http-equiv][content]");
    let mut refreshes = metas.nodes().iter().filter(|meta| {
        meta.attr("http-equiv")
            .is_some_and(|value| value.eq_ignore_ascii_case("refresh"))
    });
    let first = refreshes.next()?;
    let content = first.attr("content")?;
    let (delay, target) = content.split_once(';')?;
    let (key, value) = target.split_once('=')?;
    let value = value.trim();
    if !key.trim().eq_ignore_ascii_case("url") || value.is_empty() {
        return None;
    }
    if delay.trim() != "0" || refreshes.next().is_some() {
        return Some(Refresh::Notice);
    }
    let target = match value.chars().next()? {
        quote @ ('\'' | '"') => value[1..].strip_suffix(quote).unwrap_or_default(),
        _ => value,
    };
    Some(match refresh_url(document, url, target) {
        Some(next) => Refresh::Immediate(next.into()),
        None => Refresh::Notice,
    })
}

fn refresh_url(document: &Document, url: &str, target: &str) -> Option<url::Url> {
    if target.trim().is_empty() {
        return None;
    }
    let mut current = url::Url::parse(url).ok()?;
    current.set_fragment(None);
    let base = document.select("head base[href]").attr("href");
    let mut next = match base {
        Some(href) => current.join(&href).ok()?.join(target).ok()?,
        None => current.join(target).ok()?,
    };
    next.set_fragment(None);
    (next != current
        && next.origin() == current.origin()
        && next.username().is_empty()
        && next.password().is_none())
    .then_some(next)
}

fn blank(text: &str) -> bool {
    text.chars().all(|c| {
        c.is_whitespace() || matches!(c, '\u{200b}'..='\u{200d}' | '\u{2060}' | '\u{feff}')
    })
}

fn prepare_mathml(document: &Document) {
    const STRUCTURED: &[&str] = &[
        "msup",
        "msub",
        "msubsup",
        "mover",
        "munder",
        "munderover",
        "mfrac",
        "msqrt",
        "mroot",
    ];
    for semantics in document.select("semantics").nodes() {
        if !semantics
            .qual_name_ref()
            .is_some_and(|name| name.ns == html5ever::ns!(mathml))
        {
            continue;
        }
        let children = semantics.element_children();
        let alternative =
            |node: &NodeRef<'_>| node.has_name("annotation") || node.has_name("annotation-xml");
        if !children
            .iter()
            .any(|node| !alternative(node) && !blank(&html::raw_text(*node)))
        {
            continue;
        }
        let tex = children
            .iter()
            .filter(|node| {
                node.has_name("annotation")
                    && node
                        .attr("encoding")
                        .is_some_and(|value| value.eq_ignore_ascii_case("application/x-tex"))
            })
            .map(|node| html::raw_text(*node))
            .find(|text| !blank(text));
        for node in children.into_iter().filter(alternative) {
            node.remove_from_parent();
        }
        if let Some(tex) = tex
            && semantics.descendants_it().any(|node| {
                node.qual_name_ref()
                    .is_some_and(|name| STRUCTURED.contains(&name.local.as_ref()))
            })
        {
            semantics.rename("code");
            semantics.set_text(tex);
        }
    }
}

pub(super) fn empty_main(document: &Document) -> bool {
    let areas = document.select("main, [role='main' i]");
    !areas.is_empty()
        && areas
            .nodes()
            .iter()
            .all(|area| !html::any_raw_text(*area, &mut |text| !blank(text)))
        && areas
            .select("picture, canvas, svg, object, iframe")
            .is_empty()
        && !areas
            .select("img")
            .nodes()
            .iter()
            .copied()
            .any(content_image)
}

pub(super) fn to_fetch_result(
    article: &ExtractedArticle,
    endpoint: Option<&str>,
    url: String,
    decode_uncertain: bool,
    html_source: bool,
) -> FetchResult {
    let document = article.document();
    let title = article.title.as_deref();
    let mut fields = String::new();

    for (key, value) in [
        ("title", title),
        ("author", article.byline.as_deref()),
        ("date", article.published_time.as_deref()),
    ] {
        if let Some(value) = value {
            write_yaml_str(&mut fields, key, value);
        }
    }
    if let Some(endpoint) = endpoint {
        fields.push_str("agent:\n");
        write_yaml_str_whole(&mut fields, "  endpoint", endpoint);
        write_yaml_str_whole(&mut fields, "  method", "GET");
    }

    let content = article.content();
    let body = html::markdown(content);
    let redirect_notice = if html_source && blank(&body) {
        refresh_target(document, &url)
    } else {
        None
    };
    let page = FetchResult::new(url, article.extraction, &fields, &body, decode_uncertain);

    let (access_wall, text_in_images) = if html_source {
        html_signals(page.markdown(), title, content)
    } else {
        (WallSignal::None, false)
    };
    FetchResult {
        access_wall,
        redirect_notice,
        text_in_images,
        ..page
    }
}

pub(crate) fn plain_text_result(text: &str, url: String, decode_uncertain: bool) -> FetchResult {
    FetchResult::new(url, Extraction::PlainText, "", text, decode_uncertain)
}

pub(super) fn pdf_text_result(
    mut text: String,
    url: String,
    pages: Option<PdfPages>,
    mut evidence: Option<evidence::Evidence>,
) -> FetchResult {
    let mut incomplete_range = false;
    if let Some(pages) = pages {
        incomplete_range = text
            .split_terminator('\u{c}')
            .nth(pages.last - pages.first)
            .is_none();
        if let Some(e) = &mut evidence {
            e.first_page = pages.first;
        } else {
            text.retain(|ch| ch != '\u{c}');
        }
    }
    FetchResult {
        incomplete_range,
        pdf_garbled: garble::looks_garbled(&text),
        ..FetchResult::new(url, Extraction::PdfText, "", &text, false)
    }
    .attach(evidence, None)
}

#[cfg(test)]
mod fetch_result_tests;
#[cfg(test)]
mod link_tests;
#[cfg(test)]
mod pre_tests;
#[cfg(test)]
mod suppression_tests;
#[cfg(test)]
mod table_tests;
#[cfg(test)]
mod test_helpers;
#[cfg(test)]
mod whitespace_tests;
