use dom_query::{Document, NodeRef};
use std::iter::once;

fn hidden_style(style: &str) -> bool {
    style
        .split(';')
        .filter_map(|rule| rule.split_once(':'))
        .any(|(name, value)| {
            let value = value.split('!').next().unwrap_or_default().trim();
            let name = name.trim();
            (name.eq_ignore_ascii_case("display") && value.eq_ignore_ascii_case("none"))
                || ((name.eq_ignore_ascii_case("visibility")
                    || name.eq_ignore_ascii_case("content-visibility"))
                    && value.eq_ignore_ascii_case("hidden"))
                || (name.eq_ignore_ascii_case("opacity") && matches!(value, "0" | "0.0" | "0%"))
        })
}

fn aria_hidden(node: NodeRef<'_>) -> bool {
    node.attr("aria-hidden")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}

fn visually_hidden(node: NodeRef<'_>) -> bool {
    node.has_attr("hidden") || node.attr("style").is_some_and(|style| hidden_style(&style))
}

fn hidden(node: NodeRef<'_>) -> bool {
    node.is_element() && (aria_hidden(node) || visually_hidden(node))
}

fn consent_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "cookie preferences",
        "cookie settings",
        "cookie consent",
        "use cookies",
        "privacy settings",
        "クッキー",
        "プライバシー設定",
        "cookieの使用",
        "cookie 設定",
    ]
    .iter()
    .any(|term| lower.contains(term))
}

fn consent_dialog(dialog: &NodeRef<'_>) -> bool {
    if hidden(*dialog) || dialog.ancestors_it(None).any(hidden) {
        return false;
    }
    dialog
        .attr("aria-label")
        .is_some_and(|label| consent_text(&label))
        || dialog.descendants_it().any(|node| {
            node.is_text()
                && consent_text(&node.text())
                && !node.ancestors_it(None).any(|n| {
                    hidden(n)
                        || n.has_name("script")
                        || n.has_name("style")
                        || n.has_name("template")
                        || n.has_name("noscript")
                })
        })
}

// Consent modals can take the entire application out of the accessibility tree.
// Keep CSS/HTML hiding and all nested aria-hidden boundaries intact.
fn consent_background(document: &Document) -> Option<NodeRef<'_>> {
    if !document.body()?.children_it(false).any(aria_hidden) {
        return None;
    }
    let mains = document.select("main, [role=main i]");
    let [main] = mains.nodes() else { return None };
    let background = once(*main)
        .chain(main.ancestors_it(None))
        .find(|n| n.parent().is_some_and(|p| p.has_name("body")))?;
    if !aria_hidden(background) || visually_hidden(background) {
        return None;
    }
    document
        .select("[role=dialog i][aria-modal=true i], dialog[open]")
        .nodes()
        .iter()
        .any(consent_dialog)
        .then_some(background)
}

pub(super) fn hidden_nodes(document: &Document, rendered: bool) -> Vec<NodeRef<'_>> {
    let background = if rendered {
        consent_background(document).map(|node| node.id)
    } else {
        None
    };
    document
        .root()
        .descendants_it()
        .filter(|node| hidden(*node) && Some(node.id) != background)
        .collect()
}

pub(super) fn prune(document: &Document, rendered: bool) {
    for node in hidden_nodes(document, rendered) {
        node.remove_from_parent();
    }
}
