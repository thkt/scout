use dom_query::NodeRef;
use std::collections::HashSet;

pub(super) struct SidebarIndex<'a> {
    title: NodeRef<'a>,
    list: NodeRef<'a>,
}

fn list_wrapper<'a>(list: NodeRef<'a>) -> Option<NodeRef<'a>> {
    let wrapper = list.parent()?;
    (wrapper.has_name("div")
        && list.next_element_sibling().is_none()
        && !wrapper
            .children_it(false)
            .any(|child| child.is_nonempty_text()))
    .then_some(wrapper)
}

pub(super) fn sidebar_index(list: NodeRef<'_>) -> Option<SidebarIndex<'_>> {
    let title = list
        .prev_element_sibling()
        .or_else(|| list_wrapper(list)?.prev_element_sibling())?;
    if !(title.has_name("div") || title.has_name("span")) || title.first_element_child().is_some() {
        return None;
    }
    let text = title.text();
    let text = text.trim();
    ((text == "目次" || text.eq_ignore_ascii_case("Table of contents"))
        && list.ancestors_it(None).any(|node| node.has_name("aside")))
    .then_some(SidebarIndex { title, list })
}

type Heading = (String, String);

fn heading(node: NodeRef<'_>) -> Option<Heading> {
    let name = node.qual_name_ref()?;
    if !matches!(name.local.as_ref(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
        return None;
    }
    let id = node.attr("id")?;
    (!id.is_empty()).then(|| (id.to_string(), node.text().trim().to_owned()))
}

fn plain_fragment_link(node: NodeRef<'_>) -> Option<Heading> {
    if node.has_attr("title") || node.first_element_child().is_some() {
        return None;
    }
    let href = node.attr("href")?;
    let id = href.strip_prefix('#')?;
    let text = node.text();
    let label = text.trim();
    (!label.is_empty()).then(|| (id.to_owned(), label.to_owned()))
}

fn repeats_headings(list: NodeRef<'_>, headings: &HashSet<Heading>) -> bool {
    let mut links = 0;
    for node in list.descendants_it() {
        match node
            .qual_name_ref()
            .as_deref()
            .map(|name| name.local.as_ref())
        {
            Some("ol" | "ul" | "li") => {}
            Some("a") if plain_fragment_link(node).is_some_and(|link| headings.contains(&link)) => {
                links += 1
            }
            None if !node.is_nonempty_text() || node.parent().is_some_and(|p| p.has_name("a")) => {}
            _ => return false,
        }
    }
    links >= 2
}

pub(super) fn remove_repeated_indexes(area: NodeRef<'_>, indexes: Vec<SidebarIndex<'_>>) {
    if indexes.is_empty() {
        return;
    }
    let headings = area.descendants_it().filter_map(heading).collect();
    for index in indexes {
        if repeats_headings(index.list, &headings) {
            index.title.remove_from_parent();
            index.list.remove_from_parent();
        }
    }
}
