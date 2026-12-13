use dom_query::Document;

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
