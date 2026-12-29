use super::html;
use dom_query::NodeRef;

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
pub(super) enum WallSignal {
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

pub(super) fn long_page(markdown: &str) -> bool {
    markdown.chars().nth(ACCESS_WALL_MAX_CHARS - 1).is_some()
}

pub(super) fn html_signals(
    markdown: &str,
    title: Option<&str>,
    content: NodeRef<'_>,
) -> (WallSignal, bool) {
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

pub(super) fn access_wall_signal(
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

pub(super) fn content_image(img: NodeRef<'_>) -> bool {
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
