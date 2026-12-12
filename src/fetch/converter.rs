use std::borrow::Cow;

pub(crate) mod evidence;
mod garble;
mod html;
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
    redirect_notice: bool,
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
    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    pub(crate) fn markdown(&self) -> &str {
        &self.markdown
    }

    pub(crate) fn needs_open_access_copy(&self) -> bool {
        self.access_wall || self.redirect_notice
    }

    pub(crate) fn pdf(&self) -> bool {
        self.pdf
    }

    pub(crate) fn with_heading_offset(&self, offset: usize) -> Cow<'_, str> {
        let levels = self.html_extraction.map_or(0, |_| offset);
        shift_headings(self.markdown(), levels)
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
            evidence: None,
            url: url.into(),
            markdown: markdown.into(),
            html_extraction: Some(if used_raw_fallback {
                Extraction::RawFallback
            } else {
                Extraction::Readability
            }),
            decode_uncertain,
            access_wall: false,
            redirect_notice: false,
            text_in_images: false,
            pdf: false,
            pdf_garbled: false,
            incomplete_range: false,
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
    "enable javascript",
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
    "enable javascript and cookies to continue",
    "attention required! | cloudflare",
    "しばらくお待ちください",
    "making sure you're not a bot",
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
    if title.is_some_and(|t| {
        matches!(
            t.trim(),
            "Preparing to download ..." | "Preparing to download…"
        )
    }) && matches!(raw.trim(), "" | "HHS Vulnerability Disclosure")
    {
        return true;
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
        ACCESS_WALL_PHRASES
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

pub(crate) const PAGE_DEGRADATIONS: [PageDegradation; 6] = [
    PageDegradation {
        reason: DegradedReason::ReadabilityFallback,
        applies_to: |page| page.html_extraction == Some(Extraction::RawFallback),
        markdown: "> Note: Readability extraction failed. Showing raw page conversion.\n\n",
        fetch_note: "Readability extraction failed; raw page conversion was used instead.",
        research_url_prefix: "Readability extraction failed for: ",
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

fn has_refresh_target(document: &Document) -> bool {
    document
        .select("meta[http-equiv][content]")
        .nodes()
        .iter()
        .any(|meta| {
            meta.attr("http-equiv")
                .is_some_and(|value| value.eq_ignore_ascii_case("refresh"))
                && meta.attr("content").is_some_and(|content| {
                    content
                        .split_once(';')
                        .and_then(|(_, target)| target.split_once('='))
                        .is_some_and(|(key, url)| {
                            key.trim().eq_ignore_ascii_case("url") && !url.trim().is_empty()
                        })
                })
        })
}

pub(super) fn to_fetch_result(
    article: &ExtractedArticle,
    endpoint: Option<&str>,
    url: String,
    decode_uncertain: bool,
    html_source: bool,
) -> FetchResult {
    let document = html::parse(&article.content_html);
    let raw_title = match article.extraction {
        Extraction::RawRequested | Extraction::RawFallback => html::document_title(&document),
        Extraction::Readability | Extraction::JsonLd | Extraction::GithubBlob => None,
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

    let body = html::markdown(&document);
    let redirect_notice = html_source && body.trim().is_empty() && has_refresh_target(&document);
    let markdown = format_body(&fields, &body);

    let raw = if html_source {
        html::raw_text(document.root())
    } else {
        String::new()
    };
    let access_wall = html_source && looks_like_access_wall(&markdown, &raw, title);
    FetchResult {
        evidence: None,
        url,
        access_wall,
        redirect_notice,
        text_in_images: html_source && !access_wall && looks_like_text_in_images(&document, &raw),
        markdown,
        html_extraction: Some(article.extraction),
        decode_uncertain,
        pdf: false,
        pdf_garbled: false,
        incomplete_range: false,
    }
}

pub(crate) fn plain_text_result(text: &str, url: String, decode_uncertain: bool) -> FetchResult {
    FetchResult {
        evidence: None,
        url,
        markdown: format_body("", text),
        html_extraction: None,
        decode_uncertain,
        access_wall: false,
        redirect_notice: false,
        text_in_images: false,
        pdf: false,
        pdf_garbled: false,
        incomplete_range: false,
    }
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
