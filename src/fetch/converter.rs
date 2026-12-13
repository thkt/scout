use std::borrow::Cow;

pub(crate) mod evidence;
mod garble;
pub(super) mod html;
pub(super) mod structured;
use dom_query::{Document, NodeRef};
use serde::Serialize;

use super::extractor::{ExtractedArticle, Extraction};
use crate::envelope::DegradedReason;
use crate::markdown::shift_headings;
use crate::yaml::{neutralize_yaml_markers, write_yaml_str, write_yaml_str_whole};

#[derive(Debug, Serialize)]
pub(crate) struct FetchResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) evidence: Option<Box<evidence::Evidence>>,
    url: String,
    markdown: String,
    #[serde(skip_serializing)]
    html_extraction: Option<Extraction>,
    #[serde(skip_serializing)]
    decode_uncertain: bool,
    #[serde(skip_serializing)]
    access_wall: bool,
    #[serde(skip_serializing)]
    redirect_notice: Option<Refresh>,
    #[serde(skip_serializing)]
    text_in_images: bool,
    #[serde(skip_serializing)]
    pdf: bool,
    #[serde(skip_serializing)]
    pdf_garbled: bool,
    #[serde(skip_serializing)]
    pub(super) incomplete_range: bool,
}

impl FetchResult {
    fn new(url: String, markdown: String, decode_uncertain: bool) -> Self {
        Self {
            evidence: None,
            url,
            markdown,
            html_extraction: None,
            decode_uncertain,
            access_wall: false,
            redirect_notice: None,
            text_in_images: false,
            pdf: false,
            pdf_garbled: false,
            incomplete_range: false,
        }
    }

    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    pub(crate) fn markdown(&self) -> &str {
        &self.markdown
    }

    pub(crate) fn has_no_body(&self) -> bool {
        self.html_extraction == Some(Extraction::EmptyMain) || blank(self.external_body())
    }

    pub(crate) fn needs_open_access_copy(&self) -> bool {
        self.access_wall || self.redirect_notice.is_some()
    }

    pub(super) fn immediate_refresh(&self) -> Option<&str> {
        match &self.redirect_notice {
            Some(Refresh::Immediate(target)) => Some(target),
            _ => None,
        }
    }

    pub(crate) fn pdf(&self) -> bool {
        self.pdf
    }

    pub(crate) fn with_heading_offset(&self, offset: usize) -> Cow<'_, str> {
        let levels = self.html_extraction.map_or(0, |_| offset);
        shift_headings(self.markdown(), levels)
    }

    pub(crate) fn record_display_limit(&mut self, levels: usize, prefix: usize, limit: usize) {
        if let Some(evidence) = &mut self.evidence {
            let offset = self.html_extraction.map_or(0, |_| levels);
            evidence.quality.markdown_truncated =
                prefix + shift_headings(&self.markdown, offset).len() > limit;
        }
    }

    #[cfg(test)]
    pub(crate) fn used_raw_fallback(&self) -> bool {
        self.degradations()
            .any(|record| record.reason == DegradedReason::ReadabilityFallback)
    }

    pub(crate) fn degradations(&self) -> impl Iterator<Item = &'static PageDegradation> {
        PAGE_DEGRADATIONS.iter().filter(|d| (d.applies_to)(self))
    }

    #[cfg(test)]
    pub(crate) fn for_test(
        url: &str,
        markdown: impl Into<String>,
        used_raw_fallback: bool,
        decode_uncertain: bool,
    ) -> Self {
        Self {
            html_extraction: Some(if used_raw_fallback {
                Extraction::RawFallback
            } else {
                Extraction::Readability
            }),
            ..Self::new(url.into(), markdown.into(), decode_uncertain)
        }
    }
}

pub(crate) struct PageDegradation {
    pub(crate) reason: DegradedReason,
    pub(crate) applies_to: fn(&FetchResult) -> bool,
    pub(crate) markdown: &'static str,
    pub(crate) fetch_note: &'static str,
    pub(crate) research_url_prefix: &'static str,
    pub(crate) research_url_suffix: &'static str,
}

const ACCESS_WALL_PHRASES: &[&str] = &[
    "click the button below to continue shopping",
    "this page couldn’t be found",
    "this page couldn't be found",
    "您访问的页面找不到了",
    "404 not found",
    "page not found",
    "access denied",
    "you do not currently have access",
    "sign in to continue",
    "log in to continue",
    "are you a robot",
    "captcha",
    "you're not a bot",
    "您访问的页面不存在",
    "您訪問的頁面不存在",
    "请登录后查看",
    "請登入後查看",
    "请先登录",
    "請先登入",
    "访问被拒绝",
    "存取被拒絕",
    "페이지를 찾을 수 없습니다",
    "로그인이 필요합니다",
    "접근이 거부되었습니다",
    "seite nicht gefunden",
    "zugriff verweigert",
    "bitte melden sie sich an, um fortzufahren",
    "page introuvable",
    "accès refusé",
    "veuillez vous connecter pour continuer",
    "página no encontrada",
    "acceso denegado",
    "inicia sesión para continuar",
    "página não encontrada",
    "acesso negado",
    "страница не найдена",
    "доступ запрещён",
    "доступ запрещен",
    "войдите, чтобы продолжить",
    "الصفحة غير موجودة",
    "تم رفض الوصول",
    "just a moment...",
    "checking your browser",
    "verify you are human",
    "cf-chl",
    "attention required! | cloudflare",
    "しばらくお待ちください",
    "making sure you’re not a bot",
    "protected by anubis",
    "has set up anubis to protect",
    "确认您是真人",
    "確認您是真人",
    "请完成安全验证",
    "請完成安全驗證",
    "bestätigen sie, dass sie ein mensch sind",
    "vérifiez que vous êtes humain",
    "vérification de sécurité en cours",
    "verifica que eres humano",
    "verificando que eres humano",
    "подтвердите, что вы человек",
    "подтвердите, что вы не робот",
];
const MISSING_PAGE: &str = "We are sorry, the page you requested cannot be found.";
const ACCESS_WALL_SCAN_CHARS: usize = 4_000;
const ACCESS_WALL_MAX_CHARS: usize = 12_000;

fn looks_like_access_wall(markdown: &str, raw: &str, title: Option<&str>) -> bool {
    if markdown.chars().nth(ACCESS_WALL_MAX_CHARS - 1).is_some() {
        return false;
    }
    match (title.map(str::trim), raw.trim()) {
        (
            Some("Preparing to download ..." | "Preparing to download…"),
            "" | "HHS Vulnerability Disclosure",
        )
        | (Some("pubmed.ncbi.nlm.nih.gov"), "HHS Vulnerability Disclosure") => return true,
        _ => {}
    }
    // why-not: counting indentation shifts a linked phrase past the 4,000-character boundary; trim both ends and count internal Unicode whitespace runs as one space
    let text: String = raw
        .split_whitespace()
        .flat_map(|word| word.chars().chain([' ']))
        .take(ACCESS_WALL_SCAN_CHARS)
        .collect();
    // why-not: matching the body alone would flag troubleshooting articles quoting the error.
    let known_error = match title.map(str::trim) {
        // why-not: requiring the repeated heading would miss pages where Readability removed it.
        Some(MISSING_PAGE) => text.starts_with(MISSING_PAGE)
            || text.starts_with(
                "The URL may be misspelled or the page you're looking for is no longer available.",
            ),
        Some("Client Challenge") => {
            text.starts_with("A required part of this site couldn’t load.")
                || text.starts_with("A required part of this site couldn't load.")
        }
        _ => false,
    };
    if known_error {
        return true;
    }
    [markdown, text.trim_end()].into_iter().any(|body| {
        let head = body
            .chars()
            .take(ACCESS_WALL_SCAN_CHARS)
            .collect::<String>()
            .to_lowercase();
        head.split(['.', '!', '?', '\n']).any(|sentence| {
            let request = sentence.trim();
            let request = request
                .strip_prefix("please ")
                .or_else(|| request.strip_prefix("you need to "))
                .unwrap_or(request);
            request == "enable javascript"
                || request.starts_with("enable javascript to ")
                || request.starts_with("enable javascript in your browser")
                || request.starts_with("enable javascript and cookies")
        }) || ACCESS_WALL_PHRASES
            .iter()
            .any(|phrase| head.contains(phrase))
    })
}

const TEXT_IN_IMAGES_MAX_CHARS: usize = 1_000;
const TRACKING_PIXEL_MAX: u32 = 2;
const ICON_MAX: u32 = 40;
const DECORATIVE_IMAGE_WORDS: [&str; 7] = [
    "logo", "favicon", "avatar", "emoji", "sprite", "icon", "badge",
];

fn looks_like_text_in_images(document: &Document, raw: &str) -> bool {
    raw.chars()
        .filter(|ch| !ch.is_whitespace())
        .nth(TEXT_IN_IMAGES_MAX_CHARS - 1)
        .is_none()
        && document.root().descendants_it().any(|node| {
            node.has_name("picture")
                || node.has_name("canvas")
                || (node.has_name("img") && content_image(node))
                || (node.has_name("object")
                    && node.attr("type").is_some_and(|kind| {
                        kind.get(..6)
                            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("image/"))
                    }))
        })
}

fn content_image(img: NodeRef<'_>) -> bool {
    let size = |name| img.attr(name).and_then(|value| pixel_size(&value));
    let (width, height) = (size("width"), size("height"));
    if [width, height]
        .into_iter()
        .flatten()
        .any(|side| side <= TRACKING_PIXEL_MAX)
        || width
            .zip(height)
            .is_some_and(|(width, height)| width < ICON_MAX && height < ICON_MAX)
    {
        return false;
    }
    let source = img.attr("src").or_else(|| img.attr("data-src"));
    let file_name = source.as_deref().map(|source| {
        let path = source.split('?').next().unwrap_or_default();
        path.rsplit('/').next().unwrap_or_default().to_owned()
    });
    !["class", "id", "alt"]
        .into_iter()
        .filter_map(|name| img.attr(name).map(|value| value.to_string()))
        .chain(file_name)
        .any(|value| names_decoration(&value))
}

fn pixel_size(value: &str) -> Option<u32> {
    let value = value.trim().to_ascii_lowercase();
    let digits = value.strip_suffix("px").unwrap_or(&value);
    ((1..=5).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| digits.parse().ok())
        .flatten()
}

fn names_decoration(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    let letter = |index: usize| {
        value
            .as_bytes()
            .get(index)
            .is_some_and(u8::is_ascii_alphabetic)
    };
    DECORATIVE_IMAGE_WORDS.iter().any(|word| {
        value.match_indices(word).any(|(start, _)| {
            let end = start + word.len();
            start.checked_sub(1).is_none_or(|before| !letter(before))
                && (!letter(end) || (value.as_bytes()[end] == b's' && !letter(end + 1)))
        })
    })
}

pub(crate) const PAGE_DEGRADATIONS: [PageDegradation; 9] = [
    PageDegradation {
        reason: DegradedReason::EmptyMain,
        applies_to: |page| {
            page.html_extraction == Some(Extraction::EmptyMain)
                && !blank(page.external_body())
                && !page.access_wall
        },
        markdown: "> Note: The main content area is empty. The remaining text may be site navigation or a footer.\n\n",
        fetch_note: "The main content area is empty. The remaining text may be site navigation or a footer.",
        research_url_prefix: "Empty main content area for: ",
        research_url_suffix: "",
    },
    PageDegradation {
        reason: DegradedReason::EmptyContent,
        applies_to: |page| {
            page.redirect_notice.is_none() && !page.text_in_images && blank(page.external_body())
        },
        markdown: "> Note: No body text was extracted.\n\n",
        fetch_note: "No body text was extracted",
        research_url_prefix: "No body text was extracted for: ",
        research_url_suffix: "",
    },
    PageDegradation {
        reason: DegradedReason::ReadabilityFallback,
        applies_to: |page| page.html_extraction == Some(Extraction::RawFallback),
        markdown: "> Note: Readability extraction failed. Showing raw page conversion.\n\n",
        fetch_note: "Readability extraction failed; raw page conversion was used instead.",
        research_url_prefix: "Readability extraction failed for: ",
        research_url_suffix: "",
    },
    PageDegradation {
        reason: DegradedReason::RedirectNotice,
        applies_to: |page| page.redirect_notice.is_some(),
        markdown: "> Note: The page contains only a redirect notice.\n\n",
        fetch_note: "The page contains only a redirect notice",
        research_url_prefix: "Only a redirect notice was found for: ",
        research_url_suffix: "",
    },
    PageDegradation {
        reason: DegradedReason::DecodeUncertain,
        applies_to: |page| page.decode_uncertain,
        markdown: "> Note: Character encoding could not be determined; the body is a best-effort decode and may be garbled.\n\n",
        fetch_note: "Character encoding could not be determined; the body is a best-effort decode and may be garbled. Do not trust it as a faithful primary source.",
        research_url_prefix: "Character encoding could not be determined for: ",
        research_url_suffix: ". The body is a best-effort decode and may be garbled.",
    },
    PageDegradation {
        reason: DegradedReason::AccessWall,
        applies_to: |page| page.access_wall,
        markdown: "> Note: This page looks like a login, access-denied, bot-check or not-found page, not the requested content.\n\n",
        fetch_note: "This page looks like a login, access-denied, bot-check or not-found page, not the requested content. Do not trust it as the requested source.",
        research_url_prefix: "Looks like a login, access-denied, bot-check or not-found page, not the requested content: ",
        research_url_suffix: "",
    },
    PageDegradation {
        reason: DegradedReason::TextInImages,
        applies_to: |page| page.text_in_images,
        markdown: "> Note: The extracted body is short and the page contains images; the content may be inside the images. Save an image with scout fetch <image URL> --output <path> to read it.\n\n",
        fetch_note: "The extracted body is short and the page contains images; the content may be inside the images. Save an image with scout fetch <image URL> --output <path> to read it.",
        research_url_prefix: "The extracted body is short and the page contains images; the content may be inside the images: ",
        research_url_suffix: ". Save an image with scout fetch <image URL> --output <path> to read it.",
    },
    PageDegradation {
        reason: DegradedReason::PdfRangeIncomplete,
        applies_to: |page| page.incomplete_range,
        markdown: "> Note: The PDF ended before the requested last page. Only available pages are included.\n\n",
        fetch_note: "The PDF ended before the requested last page. Only available pages are included.",
        research_url_prefix: "Incomplete PDF page range for: ",
        research_url_suffix: "",
    },
    PageDegradation {
        reason: DegradedReason::PdfTextGarbled,
        applies_to: |page| page.pdf_garbled,
        markdown: "> Note: The text extracted from this PDF looks garbled. Do not trust it as a faithful primary source.\n\n",
        fetch_note: "The text extracted from this PDF looks garbled. Do not trust it as a faithful primary source.",
        research_url_prefix: "The text extracted from this PDF looks garbled for: ",
        research_url_suffix: ". Do not trust it as a faithful primary source.",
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

pub(super) fn prepare_document(document: &Document) {
    super::visibility::prune(document);
    prepare_mathml(document);
    'blocks: for pre in document.select("pre > div").parent().nodes() {
        let mut text = String::new();
        for child in pre.children_it(false) {
            if child.has_name("div") {
                let line = html::raw_text(child);
                text.push_str(line.trim_suffix('\n'));
                text.push('\n');
            } else if child.is_element() || (child.is_text() && !child.text().trim().is_empty()) {
                continue 'blocks;
            }
        }
        if !text.is_empty() {
            let code = document.tree.new_element("code");
            code.set_text(text);
            pre.remove_children();
            pre.append_child(&code.id);
        }
    }
}

pub(super) fn empty_main(document: &Document) -> bool {
    let areas = document.select("main, [role='main' i]");
    !areas.is_empty()
        && areas
            .nodes()
            .iter()
            .all(|area| blank(&html::raw_text(*area)))
        && areas
            .select("picture, canvas, svg, video, audio, object, iframe")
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
    let document = &article.document;
    let raw_title = match article.extraction {
        Extraction::RawRequested | Extraction::RawFallback | Extraction::EmptyMain => {
            html::document_title(document)
        }
        Extraction::Readability
        | Extraction::JsonLd
        | Extraction::GithubBlob
        | Extraction::GithubIssue => None,
    };
    let title = article.title.as_deref().or(raw_title.as_deref());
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

    let body = html::markdown(document);
    let redirect_notice = if html_source && blank(&body) {
        refresh_target(document, &url)
    } else {
        None
    };
    let markdown = format_body(&fields, &body);

    let raw = if html_source {
        html::raw_text(document.root())
    } else {
        String::new()
    };
    let access_wall = html_source && looks_like_access_wall(&markdown, &raw, title);
    FetchResult {
        access_wall,
        redirect_notice,
        text_in_images: html_source && !access_wall && looks_like_text_in_images(document, &raw),
        html_extraction: Some(
            if html_source && article.extraction == Extraction::RawRequested && empty_main(document)
            {
                Extraction::EmptyMain
            } else {
                article.extraction
            },
        ),
        ..FetchResult::new(url, markdown, decode_uncertain)
    }
}

pub(crate) fn plain_text_result(text: &str, url: String, decode_uncertain: bool) -> FetchResult {
    FetchResult::new(url, format_body("", text), decode_uncertain)
}

pub(crate) fn pdf_text_result(text: &str, url: String) -> FetchResult {
    FetchResult {
        pdf: true,
        pdf_garbled: garble::looks_garbled(text),
        ..plain_text_result(text, url, false)
    }
}

fn format_body(fields: &str, markdown: &str) -> String {
    let markdown = if markdown.contains('\r') {
        Cow::Owned(markdown.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(markdown)
    };
    let body = neutralize_yaml_markers(&markdown);

    format!("---\n{fields}---\n\n{body}")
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
