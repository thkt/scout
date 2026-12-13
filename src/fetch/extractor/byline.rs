use dom_query::Document;

const SUPPRESSED_BYLINE: &str = "scout-suppressed-byline";

pub(super) fn suppress_guess(document: &Document) {
    for body in document
        .select("h1 + :is(p.author, p.byline) + div")
        .nodes()
    {
        if let Some(signature) = body.prev_element_sibling() {
            body.prepend_child(&signature);
        }
    }
    document
        .head()
        .expect("html5ever always creates a head element")
        .prepend_html(format!(
            r#"<meta name="author" content="{SUPPRESSED_BYLINE}">"#
        ));
}

pub(super) fn article_signature(document: &Document) -> Option<String> {
    if document.select("article").nodes().len() != 1 {
        return None;
    }
    let signatures = document.select(
        ":is(article, article > header) > :is(p, span, small, a, address):is(.author, .byline, [rel~=author], [itemprop~=author])",
    );
    let [signature] = signatures.nodes() else {
        return None;
    };
    if !signatures.select("br").is_empty() {
        return None;
    }
    let name = signature
        .text()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if name.is_empty() || name.len() > 512 {
        return None;
    }
    signature.remove_from_parent();
    Some(name)
}

#[cfg(test)]
mod tests;
