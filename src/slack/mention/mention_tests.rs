use super::*;

/// [T-SK018] Adjacent mentions are each replaced, with nothing lost between them.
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
        substitute_mentions("<@U001><@U002><@U003>", &cache),
        "@A@B@C"
    );
}

/// [T-SK019] An unclosed mention is left as written after the earlier mentions
/// are replaced.
#[test]
fn unclosed_mention_is_left_as_written() {
    let cache: HashMap<String, String> = [("U001".into(), "A".into())].into_iter().collect();
    assert_eq!(
        substitute_mentions("<@U001> then <@U002", &cache),
        "@A then <@U002"
    );
}

/// [T-SK020] Mentions after and between multibyte characters are replaced
/// without splitting those characters.
#[test]
fn mentions_next_to_multibyte_text_are_replaced() {
    let cache: HashMap<String, String> = [
        ("UCJK".into(), "cjk".into()),
        ("UEMJ".into(), "emoji".into()),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        substitute_mentions("\u{3053}\u{3093}\u{306B}\u{3061}\u{306F}<@UCJK>end", &cache),
        "\u{3053}\u{3093}\u{306B}\u{3061}\u{306F}@cjkend"
    );
    assert_eq!(
        substitute_mentions("\u{1F600}<@UEMJ>\u{1F600}", &cache),
        "\u{1F600}@emoji\u{1F600}"
    );
}

/// The rendered name is the first available of cache, embedded label, and ID.
#[test]
fn mention_display_name_precedence() {
    for (cached, text, expected) in [
        // [T-SK021] Resolved name with no embedded label.
        (
            Some(("U100", "Alice")),
            "hello <@U100> world",
            "hello @Alice world",
        ),
        // [T-SK022] Unknown ID with no label.
        (None, "hello <@UXXX> world", "hello @UXXX world"),
        // [T-SK023] A populated cache does not change ordinary text.
        (
            Some(("U100", "Alice")),
            "no mentions here",
            "no mentions here",
        ),
        // [T-SK024] Resolved name takes priority over the embedded label.
        (
            Some(("U123", "Alice")),
            "cc <@U123|alice_handle>",
            "cc @Alice",
        ),
        // [T-SK061] Absent cache entry. [T-SK062] Empty embedded label.
        (None, "cc <@U123|alice>", "cc @alice"),
        (None, "x <@U123|>", "x @U123"),
        // [T-SK063] An empty cached name falls back to the label.
        (Some(("U123", "")), "cc <@U123|alice>", "cc @alice"),
    ] {
        let cache = cached
            .into_iter()
            .map(|(id, name)| (id.to_owned(), name.to_owned()))
            .collect();
        assert_eq!(
            substitute_mentions(text, &cache),
            expected,
            "{text} with {cached:?}"
        );
    }
}

/// [T-SK084] `<@…>` holding something that cannot be a user id is left alone
///
/// Slack ids carry no whitespace and no `<`, so these are some other use of the
/// sequence. Substituting them rewrites text the author did not write as a
/// mention (`<@U1 hi>` becoming `@U1 hi`, losing the brackets) and puts the
/// non-id into the lookup queue, where it consumes one of the 50
/// `SLACK_MAX_USER_LOOKUPS` slots and can cap out the real mentions behind it.
#[test]
fn malformed_mention_tokens_are_left_verbatim() {
    let cache = HashMap::new();
    for text in [
        "hi <@U123 hello> there",
        "hi <@> there",
        "hi <@U123<@U456> there",
    ] {
        assert_eq!(
            substitute_mentions(text, &cache),
            text,
            "must pass through untouched: {text}"
        );
    }
}

/// [T-SK085] a malformed token contributes no id to the lookup queue
#[test]
fn malformed_mention_tokens_are_not_collected() {
    let ids = mention_ids("<@U1 hi> <@> <@REAL>").collect::<Vec<_>>();
    assert_eq!(ids, ["REAL"], "only the real id is queued");
}

/// [T-SK086] a well-formed mention after a malformed one still resolves
///
/// The scan resumes past the rejected token rather than abandoning the line.
#[test]
fn mention_after_malformed_token_still_substitutes() {
    let mut cache = HashMap::new();
    cache.insert("U456".to_owned(), "Alice".to_owned());

    assert_eq!(
        substitute_mentions("<@U123 bad> and <@U456>", &cache),
        "<@U123 bad> and @Alice"
    );
}

/// [T-SK089] Unicode whitespace (and ASCII vertical tab) cannot be part of an
/// ID. Preserve malformed text and keep it out of the user lookup queue.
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
                substitute_mentions(&text, &cache),
                format!("{malformed} @Alice"),
                "whitespace {space:?} must not become an ID"
            );
            let ids = mention_ids(&text).collect::<Vec<_>>();
            assert_eq!(ids, ["U100"], "invalid ID must not consume a lookup");
        }
    }
}
