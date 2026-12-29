#[derive(Debug, Clone)]
pub(crate) struct PageIdentity {
    pub(crate) final_url: url::Url,
    pub(crate) canonical: Option<url::Url>,
}

pub(super) fn document_base(doc: &dom_query::Document, final_url: &url::Url) -> Option<url::Url> {
    doc.head()?
        .descendants_it()
        .filter(|node| node.has_name("base"))
        .find_map(|node| node.attr("href"))
        .and_then(|href| final_url.join(&href).ok())
}

impl PageIdentity {
    pub(super) fn new(final_url: &url::Url, html: Option<&str>) -> Self {
        let canonical = html.and_then(|html| {
            let doc = dom_query::Document::from(html);
            let base = document_base(&doc, final_url);
            let base = base.as_ref().unwrap_or(final_url);
            let unanimous = |nodes: dom_query::Selection, attr: &str| {
                let mut targets = nodes.nodes().iter().map(|node| {
                    let value = node.attr(attr)?;
                    let value = value.trim();
                    if value.is_empty() {
                        None
                    } else {
                        base.join(value).ok()
                    }
                });
                let first = targets.next()??;
                (matches!(first.scheme(), "http" | "https")
                    && targets.all(|url| url.as_ref() == Some(&first)))
                .then_some(first)
            };
            let links = doc.select("head link[rel~=canonical i][href]");
            if links.exists() {
                return unanimous(links, "href");
            }
            unanimous(
                doc.select("head meta[property='og:url' i][content]"),
                "content",
            )
            .filter(|og_url| {
                og_url.origin() == final_url.origin() && og_url.path() == final_url.path()
            })
        });
        Self {
            final_url: final_url.clone(),
            canonical,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PageIdentity;
    use url::Url;

    #[test]
    fn canonical_rel_matches_whole_ascii_whitespace_delimited_tokens() {
        let base = Url::parse("https://pages.example/start").unwrap();
        for sep in [' ', '\t', '\n', '\r', '\x0c', '\x0b', '\u{a0}', '-'] {
            for rel in [
                format!("alternate{sep}CANONICAL"),
                format!("canonical{sep}next"),
            ] {
                let head = format!("<link rel='{rel}' href='/article'>");
                let expected = sep
                    .is_ascii_whitespace()
                    .then(|| base.join("/article").unwrap());
                let canonical = |html: &str| PageIdentity::new(&base, Some(html)).canonical;
                assert_eq!(canonical(&head), expected, "{rel:?}");
                let repeated = format!("{head}<link rel='{rel}' href=' ./article '>");
                assert_eq!(canonical(&repeated), expected, "{rel:?}");
            }
        }
    }

    #[test]
    fn ambiguous_or_unusable_canonical_links_supply_no_identity_beyond_the_final_url() {
        let final_url = Url::parse("https://pages.example/article").unwrap();
        for head in [
            "<link rel='canonical' href='/one'><link rel='canonical' href='/two'>",
            "<link rel='canonical' href=' '>",
            "<link rel='canonical' href='mailto:editor@example.com'>",
            "<link rel='alternate' href='/one'>",
        ] {
            let identity = PageIdentity::new(&final_url, Some(head));
            assert_eq!(identity.final_url, final_url);
            assert_eq!(identity.canonical, None);
        }
    }

    #[test]
    fn og_url_identifies_a_page_without_canonical_when_only_the_query_differs() {
        let final_url = Url::parse("https://pages.example/repo?from=x").unwrap();
        let og = |content: &str| format!("<meta property='og:url' content='{content}'>");
        let bare = Url::parse("https://pages.example/repo").unwrap();
        let tagged = Url::parse("https://pages.example/repo?tab=readme").unwrap();
        for (head, expected) in [
            (og("https://pages.example/repo"), Some(&bare)),
            (og(" https://pages.example/repo?tab=readme "), Some(&tagged)),
            (og("https://pages.example/repo?from=x"), Some(&final_url)),
            (
                format!("<base href='/repo/'>{}", og("../repo")),
                Some(&bare),
            ),
            (
                format!("{0}{0}", og("https://pages.example/repo")),
                Some(&bare),
            ),
            (og("https://pages.example/"), None),
            (og("https://pages.example/repo/"), None),
            (og("http://pages.example/repo"), None),
            (og("https://www.pages.example/repo"), None),
            (og(" "), None),
            (og("ftp://pages.example/repo"), None),
            (
                format!(
                    "{}{}",
                    og("https://pages.example/repo"),
                    og("/repo?tab=readme")
                ),
                None,
            ),
            (
                "<meta name='og:url' content='https://pages.example/repo'>".into(),
                None,
            ),
            (String::new(), None),
        ] {
            let identity = PageIdentity::new(&final_url, Some(&format!("<head>{head}</head>")));
            assert_eq!(identity.canonical.as_ref(), expected, "{head}");
        }
    }

    #[test]
    fn a_canonical_link_decides_identity_without_consulting_og_url() {
        let final_url = Url::parse("https://pages.example/repo?from=x").unwrap();
        let og = "<meta property='og:url' content='https://pages.example/repo'>";
        for (canonical, expected) in [
            (
                "<link rel='canonical' href='/repo?from=x'>",
                Some(&final_url),
            ),
            (
                "<link rel='canonical' href='/one'><link rel='canonical' href='/two'>",
                None,
            ),
            ("<link rel='canonical' href=' '>", None),
        ] {
            for head in [format!("{canonical}{og}"), format!("{og}{canonical}")] {
                let identity = PageIdentity::new(&final_url, Some(&head));
                assert_eq!(identity.canonical.as_ref(), expected, "{head}");
            }
        }
    }
}
