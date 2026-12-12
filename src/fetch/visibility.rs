use dom_query::{Document, NodeRef};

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

pub(super) fn hidden_nodes(document: &Document) -> Vec<NodeRef<'_>> {
    document
        .root()
        .descendants_it()
        .filter(|node| {
            node.is_element()
                && (node.has_attr("hidden")
                    || node
                        .attr("aria-hidden")
                        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
                    || node.attr("style").is_some_and(|style| hidden_style(&style)))
        })
        .collect()
}

pub(super) fn prune(document: &Document) {
    for node in hidden_nodes(document) {
        node.remove_from_parent();
    }
}
