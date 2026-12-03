use std::borrow::Cow;

pub(super) const RAW_TEXT_TAGS: [&str; 7] = [
    "script", "style", "textarea", "iframe", "noscript", "title", "template",
];

pub(in crate::fetch::converter) fn close_self_closed_raw_text_tags(html: &str) -> Cow<'_, str> {
    let bytes = html.as_bytes();
    let mut out = String::new();
    let mut copied_to = 0;
    let mut cursor = 0;

    while let Some(next) = html[cursor..].find('<') {
        cursor += next + 1;
        let Some(tag) = raw_text_tag_at(bytes, cursor) else {
            continue;
        };
        let Some(tag_end) = start_tag_end(html, cursor + tag.len()) else {
            break;
        };
        cursor = tag_end + 1;
        if bytes[tag_end - 1] == b'/' {
            out.push_str(&html[copied_to..tag_end - 1]);
            out.push_str("></");
            out.push_str(tag);
            out.push('>');
            copied_to = cursor;
        } else {
            cursor = html[cursor..]
                .match_indices("</")
                .map(|(offset, _)| cursor + offset + 2)
                .find(|&start| raw_text_tag_at(bytes, start) == Some(tag))
                .unwrap_or(bytes.len());
        }
    }

    if copied_to == 0 {
        return Cow::Borrowed(html);
    }
    out.push_str(&html[copied_to..]);
    Cow::Owned(out)
}

fn raw_text_tag_at(bytes: &[u8], from: usize) -> Option<&'static str> {
    RAW_TEXT_TAGS.into_iter().find(|tag| {
        let end = from + tag.len();
        bytes.len() > end
            && bytes[from..end].eq_ignore_ascii_case(tag.as_bytes())
            && matches!(
                bytes[end],
                b' ' | b'\t' | b'\n' | b'\r' | 0x0c | b'/' | b'>'
            )
    })
}

fn start_tag_end(html: &str, from: usize) -> Option<usize> {
    let mut delimiters = html[from..].match_indices(['"', '\'', '>']);
    while let Some((offset, delimiter)) = delimiters.next() {
        if delimiter == ">" {
            return Some(from + offset);
        }
        delimiters.find(|(_, next)| *next == delimiter)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::start_tag_end;

    #[test]
    fn tag_end_matches_the_quote_state_scanner() {
        fn expected(source: &str) -> Option<usize> {
            let mut quote = None;
            for (offset, byte) in source.bytes().enumerate().skip(2) {
                match quote {
                    Some(open) if byte == open => quote = None,
                    None if matches!(byte, b'\'' | b'"') => quote = Some(byte),
                    None if byte == b'>' => return Some(offset),
                    _ => {}
                }
            }
            None
        }

        let mut inputs = vec![String::from("ab")];
        for _ in 0..5 {
            inputs = inputs
                .iter()
                .flat_map(|s| ["'", "\"", ">", "猫", "/"].map(|token| format!("{s}{token}")))
                .collect();
            for input in &inputs {
                assert_eq!(start_tag_end(input, 2), expected(input), "{input}");
            }
        }
    }
}
