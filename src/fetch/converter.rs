use std::borrow::Cow;

pub(crate) mod evidence;
mod garble;
pub(super) mod html;
pub(super) mod structured;
use dom_query::{Document, NodeRef};
use serde_json::{Map, Value};

use super::extractor::{ExtractedArticle, Extraction};
use crate::envelope::DegradedReason;
use crate::yaml::{neutralize_yaml_markers, write_yaml_str, write_yaml_str_whole};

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

const ACCESS_WALL_LABELS: &[&str] = &[
    "404 not found",
    "page not found",
    "access denied",
    "しばらくお待ちください",
    "访问被拒绝",
    "存取被拒絕",
    "접근이 거부되었습니다",
    "seite nicht gefunden",
    "zugriff verweigert",
    "page introuvable",
    "accès refusé",
    "página no encontrada",
    "acceso denegado",
    "página não encontrada",
    "acesso negado",
    "страница не найдена",
    "доступ запрещён",
    "доступ запрещен",
    "الصفحة غير موجودة",
    "تم رفض الوصول",
];

const ACCESS_WALL_PHRASES: &[&str] = &[
    "click the button below to continue shopping",
    "this page couldn’t be found",
    "this page couldn't be found",
    "您访问的页面找不到了",
    "you do not currently have access",
    "sign in to continue",
    "log in to continue",
    "are you a robot",
    "you're not a bot",
    "您访问的页面不存在",
    "您訪問的頁面不存在",
    "请登录后查看",
    "請登入後查看",
    "请先登录",
    "請先登入",
    "페이지를 찾을 수 없습니다",
    "로그인이 필요합니다",
    "bitte melden sie sich an, um fortzufahren",
    "veuillez vous connecter pour continuer",
    "inicia sesión para continuar",
    "войдите, чтобы продолжить",
    "just a moment...",
    "checking your browser",
    "verify you are human",
    "cf-chl",
    "attention required! | cloudflare",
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum WallSignal {
    None,
    Possible,
    Blocked,
}

fn block_notice(block: &str) -> WallSignal {
    let normalized = block
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let punctuation = ['.', '!', '。', '！'];
    let notice = normalized.trim_end_matches(punctuation).trim_end();
    if ACCESS_WALL_LABELS.contains(&notice) {
        return WallSignal::Blocked;
    }
    let first = notice.split(punctuation).next().unwrap_or_default().trim();
    let request = first.strip_prefix("please ").unwrap_or(first);
    let action = request
        .split_once(" to ")
        .map_or(request, |(action, _)| action);
    if matches!(action, "solve the captcha" | "complete the captcha") {
        return WallSignal::Blocked;
    }
    if ACCESS_WALL_LABELS.contains(&first)
        || first
            .split_once([':', '：'])
            .is_some_and(|(label, _)| ACCESS_WALL_LABELS.contains(&label.trim()))
        || first == "captcha"
        || (first.contains("captcha") && first.ends_with("to continue"))
    {
        return WallSignal::Possible;
    }
    WallSignal::None
}

fn wall_notice(text: &str, title: Option<&str>, content: NodeRef<'_>) -> WallSignal {
    let title = title.unwrap_or_default().trim();
    let heading = title
        .split('|')
        .map(block_notice)
        .fold(WallSignal::None, Ord::max);
    if heading == WallSignal::Blocked || text.trim().eq_ignore_ascii_case("captcha") {
        return WallSignal::Blocked;
    }
    let lower = text.to_lowercase();
    if !lower.contains("captcha") && !ACCESS_WALL_LABELS.iter().any(|label| lower.contains(label)) {
        return heading;
    }
    let is_block =
        |node: NodeRef<'_>| matches!(node.node_name().as_deref(), Some("h1" | "p" | "div"));
    let body = content
        .descendants_it()
        .filter(|&node| is_block(node) && !node.children_it(false).any(is_block))
        .map(html::raw_text)
        .filter(|block| !block.trim().is_empty())
        .map(|block| block_notice(&block))
        .max();
    if body == Some(WallSignal::Possible) && title.eq_ignore_ascii_case("403 Forbidden") {
        return WallSignal::Blocked;
    }
    heading.max(body.unwrap_or_else(|| block_notice(text)))
}

fn long_page(markdown: &str) -> bool {
    markdown.chars().nth(ACCESS_WALL_MAX_CHARS - 1).is_some()
}

fn html_signals(markdown: &str, title: Option<&str>, content: NodeRef<'_>) -> (WallSignal, bool) {
    let mut remaining = TEXT_IN_IMAGES_MAX_CHARS;
    let mut enough_text = |text: &str| {
        remaining -= text
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .take(remaining)
            .count();
        remaining == 0
    };
    // why-not: a long Markdown link can have a short label, so the image check still needs visible text.
    let (wall, enough) = if long_page(markdown) {
        (
            WallSignal::None,
            html::any_raw_text(content, &mut enough_text),
        )
    } else {
        let raw = html::raw_text(content);
        let wall = access_wall_signal(markdown, &raw, title, content);
        (wall, enough_text(&raw))
    };
    (
        wall,
        wall != WallSignal::Blocked && !enough && has_content_image(content),
    )
}

fn access_wall_signal(
    markdown: &str,
    raw: &str,
    title: Option<&str>,
    content: NodeRef<'_>,
) -> WallSignal {
    match (title.map(str::trim), raw.trim()) {
        (
            Some("Preparing to download ..." | "Preparing to download…"),
            "" | "HHS Vulnerability Disclosure",
        )
        | (Some("pubmed.ncbi.nlm.nih.gov"), "HHS Vulnerability Disclosure") => {
            return WallSignal::Blocked;
        }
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
        return WallSignal::Blocked;
    }
    let challenge = [markdown, text.trim_end()].into_iter().any(|body| {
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
    });
    if challenge {
        WallSignal::Blocked
    } else {
        wall_notice(&text, title, content)
    }
}

const TEXT_IN_IMAGES_MAX_CHARS: usize = 1_000;
const TRACKING_PIXEL_MAX: u32 = 2;
const ICON_MAX: u32 = 40;
const DECORATIVE_IMAGE_WORDS: [&str; 7] = [
    "logo", "favicon", "avatar", "emoji", "sprite", "icon", "badge",
];

fn has_content_image(content: NodeRef<'_>) -> bool {
    content.descendants_it().any(|node| {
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

pub(crate) fn pdf_text_result(text: &str, url: String) -> FetchResult {
    FetchResult {
        pdf_garbled: garble::looks_garbled(text),
        ..FetchResult::new(url, Extraction::PdfText, "", text, false)
    }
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
