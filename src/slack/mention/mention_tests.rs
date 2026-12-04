use super::*;

#[test]
fn adjacent_mentions_are_each_replaced() {
    let cache: HashMap<String, String> = [
        ("U001".into(), "A".into()),
        ("U002".into(), "B".into()),
        ("U003".into(), "C".into()),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        substitute_mentions("<@U001><@U002><@U003>".into(), &cache),
        "@A@B@C"
    );
}

#[test]
fn unclosed_mention_is_left_as_written() {
    let cache: HashMap<String, String> = [("U001".into(), "A".into())].into_iter().collect();
    assert_eq!(
        substitute_mentions("<@U001> then <@U002".into(), &cache),
        "@A then <@U002"
    );
}

#[test]
fn mentions_next_to_multibyte_text_are_replaced() {
    let cache: HashMap<String, String> = [
        ("UCJK".into(), "cjk".into()),
        ("UEMJ".into(), "emoji".into()),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        substitute_mentions(
            "\u{3053}\u{3093}\u{306B}\u{3061}\u{306F}<@UCJK>end".into(),
            &cache
        ),
        "\u{3053}\u{3093}\u{306B}\u{3061}\u{306F}@cjkend"
    );
    assert_eq!(
        substitute_mentions("\u{1F600}<@UEMJ>\u{1F600}".into(), &cache),
        "\u{1F600}@emoji\u{1F600}"
    );
}

#[test]
fn mention_renders_the_cached_name_then_the_embedded_label_then_the_id() {
    for (cached, text, expected) in [
        (
            Some(("U100", "Alice")),
            "hello <@U100> world",
            "hello @Alice world",
        ),
        (None, "hello <@UXXX> world", "hello @UXXX world"),
        (
            Some(("U100", "Alice")),
            "no mentions here",
            "no mentions here",
        ),
        (
            Some(("U123", "Alice")),
            "cc <@U123|alice_handle>",
            "cc @Alice",
        ),
        (None, "cc <@U123|alice>", "cc @alice"),
        (Some(("U123", "U123")), "cc <@U123|alice>", "cc @U123"),
        (None, "> <@U|a|b> <@open", "> @a|b <@open"),
        (None, "<@bad<@U> <@V>", "<@bad<@U> @V"),
        (None, "x <@U123|>", "x @U123"),
        (Some(("U123", "")), "cc <@U123|alice>", "cc @alice"),
    ] {
        let cache = cached
            .into_iter()
            .map(|(id, name)| (id.to_owned(), name.to_owned()))
            .collect();
        assert_eq!(
            substitute_mentions(text.into(), &cache),
            expected,
            "{text} with {cached:?}"
        );
    }
}

#[test]
fn malformed_mention_tokens_are_left_verbatim() {
    let cache = HashMap::new();
    for text in [
        "hi <@U123 hello> there",
        "hi <@> there",
        "hi <@U123<@U456> there",
    ] {
        assert_eq!(
            substitute_mentions(text.into(), &cache),
            text,
            "must pass through untouched: {text}"
        );
    }
}

#[test]
fn malformed_mention_tokens_are_not_collected() {
    let ids = mention_ids("<@U1 hi> <@> <@REAL>").collect::<Vec<_>>();
    assert_eq!(ids, ["REAL"], "only the real id is queued");
}

#[test]
fn mention_after_a_malformed_token_is_still_replaced() {
    let mut cache = HashMap::new();
    cache.insert("U456".to_owned(), "Alice".to_owned());

    assert_eq!(
        substitute_mentions("<@U123 bad> and <@U456>".into(), &cache),
        "<@U123 bad> and @Alice"
    );
}

#[test]
fn whitespace_in_mention_id_is_preserved_and_not_looked_up() {
    let whitespace = [
        '\t', '\n', '\u{000b}', '\u{000c}', '\r', ' ', '\u{0085}', '\u{00a0}', '\u{1680}',
        '\u{2000}', '\u{2001}', '\u{2002}', '\u{2003}', '\u{2004}', '\u{2005}', '\u{2006}',
        '\u{2007}', '\u{2008}', '\u{2009}', '\u{200a}', '\u{2028}', '\u{2029}', '\u{202f}',
        '\u{205f}', '\u{3000}',
    ];
    let cache = [("U100".to_owned(), "Alice".to_owned())]
        .into_iter()
        .collect();
    for space in whitespace {
        for suffix in ["", "|label"] {
            let malformed = format!("<@U{space}123{suffix}>");
            let text = format!("{malformed} <@U100>");
            assert_eq!(
                substitute_mentions(text.clone(), &cache),
                format!("{malformed} @Alice"),
                "whitespace {space:?} must not become an ID"
            );
            let ids = mention_ids(&text).collect::<Vec<_>>();
            assert_eq!(ids, ["U100"], "invalid ID must not consume a lookup");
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
