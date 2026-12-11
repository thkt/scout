use std::borrow::Cow;

mod garble;
mod html;
use serde::Serialize;

use super::extractor::{ExtractedArticle, Extraction};
use crate::envelope::DegradedReason;
use crate::markdown::shift_headings;
use crate::yaml::{neutralize_yaml_markers, write_yaml_str, write_yaml_str_whole};

#[derive(Debug, Serialize)]
pub(crate) struct FetchResult {
    url: String,
    markdown: String,
    #[serde(skip_serializing)]
    html_extraction: Option<Extraction>,
    #[serde(skip_serializing)]
    decode_uncertain: bool,
    #[serde(skip_serializing)]
    access_wall: bool,
    #[serde(skip_serializing)]
    pdf_garbled: bool,
}

impl FetchResult {
    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    pub(crate) fn markdown(&self) -> &str {
        &self.markdown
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
            url: url.into(),
            markdown: markdown.into(),
            html_extraction: Some(if used_raw_fallback {
                Extraction::RawFallback
            } else {
                Extraction::Readability
            }),
            decode_uncertain,
            access_wall: false,
            pdf_garbled: false,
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

const ACCESS_WALL_PHRASES: [&str; 60] = [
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
const ACCESS_WALL_SCAN_CHARS: usize = 4_000;
const ACCESS_WALL_MAX_CHARS: usize = 12_000;

fn looks_like_access_wall(markdown: &str) -> bool {
    if markdown.chars().nth(ACCESS_WALL_MAX_CHARS - 1).is_some() {
        return false;
    }
    let head = markdown
        .chars()
        .take(ACCESS_WALL_SCAN_CHARS)
        .collect::<String>()
        .to_lowercase();
    ACCESS_WALL_PHRASES
        .iter()
        .any(|phrase| head.contains(phrase))
}

pub(crate) const PAGE_DEGRADATIONS: [PageDegradation; 4] = [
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
        reason: DegradedReason::PdfTextGarbled,
        applies_to: |page| page.pdf_garbled,
        markdown: "> Note: The text extracted from this PDF looks garbled. Do not trust it as a faithful primary source.\n\n",
        fetch_note: "The text extracted from this PDF looks garbled. Do not trust it as a faithful primary source.",
        research_url_prefix: "The text extracted from this PDF looks garbled for: ",
        research_url_suffix: ". Do not trust it as a faithful primary source.",
    },
];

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
        Extraction::Readability => None,
    };
    let mut fields = String::new();

    for (key, value) in [
        ("title", article.title.as_ref().or(raw_title.as_ref())),
        ("author", article.byline.as_ref()),
        ("date", article.published_time.as_ref()),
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

    let markdown = format_body(&fields, &html::markdown(&document));
    FetchResult {
        url,
        access_wall: html_source && looks_like_access_wall(&markdown),
        markdown,
        html_extraction: Some(article.extraction),
        decode_uncertain,
        pdf_garbled: false,
    }
}

pub(crate) fn plain_text_result(text: &str, url: String, decode_uncertain: bool) -> FetchResult {
    FetchResult {
        url,
        markdown: format_body("", text),
        html_extraction: None,
        decode_uncertain,
        access_wall: false,
        pdf_garbled: false,
    }
}

pub(crate) fn pdf_text_result(text: &str, url: String) -> FetchResult {
    FetchResult {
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
