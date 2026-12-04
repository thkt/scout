use super::*;

fn check_mentions(cache: &[(&str, &str)], input: &str, ids: &[&str], output: &str) {
    let names = cache
        .iter()
        .map(|&(id, name)| (id.to_owned(), name.to_owned()))
        .collect();
    assert_eq!(mention_ids(input).collect::<Vec<_>>(), ids, "{input:?}");
    assert_eq!(
        substitute_mentions(input.into(), &names),
        output,
        "{input:?}, {cache:?}"
    );
}

#[test]
fn mention_ids_and_substitutions_preserve_order_and_surrounding_text() {
    check_mentions(
        &[("U001", "A"), ("U002", "B"), ("U003", "C")],
        "<@U001><@U002><@U003>",
        &["U001", "U002", "U003"],
        "@A@B@C",
    );
    check_mentions(
        &[("U001", "A")],
        "<@U001> then <@U002",
        &["U001"],
        "@A then <@U002",
    );
    let unicode = [("UCJK", "cjk"), ("UEMJ", "emoji")];
    check_mentions(
        &unicode,
        "こんにちは<@UCJK>end",
        &["UCJK"],
        "こんにちは@cjkend",
    );
    check_mentions(&unicode, "😀<@UEMJ>😀", &["UEMJ"], "😀@emoji😀");
    check_mentions(
        &[("U456", "Alice")],
        "<@U123 bad> and <@U456>",
        &["U456"],
        "<@U123 bad> and @Alice",
    );
    for text in [
        "hi <@U123 hello> there",
        "hi <@> there",
        "hi <@U123<@U456> there",
    ] {
        check_mentions(&[], text, &[], text);
    }
    check_mentions(&[], "<@U1 hi> <@> <@REAL>", &["REAL"], "<@U1 hi> <@> @REAL");
}

#[test]
fn mention_renders_the_cached_name_then_the_embedded_label_then_the_id() {
    let alice = [("U100", "Alice")];
    check_mentions(
        &alice,
        "hello <@U100> world",
        &["U100"],
        "hello @Alice world",
    );
    check_mentions(&alice, "no mentions here", &[], "no mentions here");
    check_mentions(&[], "hello <@UXXX> world", &["UXXX"], "hello @UXXX world");
    check_mentions(&[], "> <@U|a|b> <@open", &["U"], "> @a|b <@open");
    check_mentions(&[], "<@bad<@U> <@V>", &["V"], "<@bad<@U> @V");

    for cached in [None, Some(""), Some("Alice"), Some("U123")] {
        let entry = cached.map(|name| ("U123", name));
        for (suffix, fallback) in [
            ("", "U123"),
            ("|", "U123"),
            ("|alice", "alice"),
            ("|alice_handle", "alice_handle"),
        ] {
            let display = match cached {
                Some(name) if !name.is_empty() => name,
                _ => fallback,
            };
            for prefix in ["cc ", "x "] {
                let text = format!("{prefix}<@U123{suffix}>");
                check_mentions(
                    entry.as_slice(),
                    &text,
                    &["U123"],
                    &format!("{prefix}@{display}"),
                );
            }
        }
    }
}

#[test]
fn whitespace_in_mention_id_is_preserved_and_not_looked_up() {
    let whitespace = [
        '\t', '\n', '\u{000b}', '\u{000c}', '\r', ' ', '\u{0085}', '\u{00a0}', '\u{1680}',
        '\u{2000}', '\u{2001}', '\u{2002}', '\u{2003}', '\u{2004}', '\u{2005}', '\u{2006}',
        '\u{2007}', '\u{2008}', '\u{2009}', '\u{200a}', '\u{2028}', '\u{2029}', '\u{202f}',
        '\u{205f}', '\u{3000}',
    ];
    for space in whitespace {
        for suffix in ["", "|label"] {
            let malformed = format!("<@U{space}123{suffix}>");
            let text = format!("{malformed} <@U100>");
            check_mentions(
                &[("U100", "Alice")],
                &text,
                &["U100"],
                &format!("{malformed} @Alice"),
            );
        }
    }
}

#[test]
fn text_without_mention_openers_keeps_its_allocation() {
    let text = "雪 > < > & @user ".repeat(512);
    let ptr = text.as_ptr();
    let resolved = substitute_mentions(text, &HashMap::new());
    assert_eq!(resolved.as_ptr(), ptr);
    assert_eq!(resolved, "雪 > < > & @user ".repeat(512));
}
