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
        let Some(tag) = RAW_TEXT_TAGS
            .into_iter()
            .find(|tag| tag_at(&bytes[cursor..], tag))
        else {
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
                .find(|&start| tag_at(&bytes[start..], tag))
                .unwrap_or(bytes.len());
        }
    }

    if copied_to == 0 {
        return Cow::Borrowed(html);
    }
    out.push_str(&html[copied_to..]);
    Cow::Owned(out)
}

fn tag_at(bytes: &[u8], tag: &str) -> bool {
    let Some((name, rest)) = bytes.split_at_checked(tag.len()) else {
        return false;
    };
    name.eq_ignore_ascii_case(tag.as_bytes())
        && matches!(
            rest.first(),
            Some(b' ' | b'\t' | b'\n' | b'\r' | 0x0c | b'/' | b'>')
        )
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
    use super::{RAW_TEXT_TAGS, start_tag_end, tag_at};
    use crate::test_support::words_over;

    #[test]
    fn delimited_tag_names_identify_exactly_one_raw_text_element() {
        for tag in RAW_TEXT_TAGS {
            let mut input = tag.to_ascii_uppercase().into_bytes();
            assert!(!tag_at(&input, tag));
            input.push(0);
            for boundary in 0..=u8::MAX {
                input[tag.len()] = boundary;
                let delimited = b" \t\n\r\x0c/>".contains(&boundary);
                for candidate in RAW_TEXT_TAGS {
                    assert_eq!(tag_at(&input, candidate), candidate == tag && delimited);
                }
            }
        }
    }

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

        for suffix in words_over(['\'', '"', '>', '猫', '/'], 5) {
            let input = format!("ab{suffix}");
            assert_eq!(start_tag_end(&input, 2), expected(&input), "{input}");
        }
    }
}
