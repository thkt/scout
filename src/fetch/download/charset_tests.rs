use super::*;

#[test]
fn first_nonempty_charset_parameter_is_lowercased() {
    for (header, expected) in [
        ("text/html; charset=utf-8", Some("utf-8")),
        ("text/html; charset=Shift_JIS", Some("shift_jis")),
        ("text/html; charset=\"EUC-KR\"", Some("euc-kr")),
        (
            r#"text/plain; note="a\";charset=bad"; charset=UTF-8"#,
            Some("utf-8"),
        ),
        (r#"text/plain; note="a\\"; charset=Big5"#, Some("big5")),
        (r#"text/plain; note=x\; charset=UTF-8"#, Some("utf-8")),
        (r#"text/plain; note="unterminated; charset=UTF-8"#, None),
        ("text/plain; charset='UTF-8'", Some("'utf-8'")),
        ("text/html", None),
        ("text/plain; boundary=something", None),
        (
            "text/html; CHARSET=\"\"; Charset=EUC-JP; charset=utf-8",
            Some("euc-jp"),
        ),
    ] {
        assert_eq!(extract_charset(header).as_deref(), expected, "{header}");
    }
}

#[tracing_test::traced_test]
#[test]
fn clean_labeled_or_recovered_body() {
    let mislabeled =
        "これはシフトジスでエンコードされた日本語の本文です。誤ったラベルでも復元されます。";
    let unknown = "この本文は未知のラベルが付いていますが、検知によって正しく復元されます。日本語の文章です。";
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode(mislabeled);
    let (euc, _, _) = encoding_rs::EUC_JP.encode(unknown);
    let escape_text = "\x1b$B%F%9%H\x1b(B";
    let cases: &[(&[u8], Option<&str>, &str)] = &[
        ("こんにちは".as_bytes(), Some("utf-8"), "こんにちは"),
        ("こんにちは".as_bytes(), None, "こんにちは"),
        (b"\x83\x65\x83\x58\x83\x67", Some("shift_jis"), "テスト"),
        (b"\xc6\xfc\xcb\xdc\xb8\xec", Some("euc-jp"), "日本語"),
        (b"caf\xe9 ou\xf9", Some("iso-8859-1"), "café ouù"),
        (b"hello", Some("unknown-encoding"), "hello"),
        (&sjis, Some("utf-8"), mislabeled),
        (&euc, Some("x-unknown-charset"), unknown),
        (b"\xfe\xff\0A", Some("utf-8"), "A"),
        (escape_text.as_bytes(), None, escape_text),
    ];
    for &(bytes, label, expected) in cases {
        let decoded = decode_body(bytes.to_vec(), label);
        assert_eq!(decoded.text, expected, "{label:?}");
        assert!(!decoded.uncertain, "{label:?}");
    }
    assert!(logs_contain(
        "labeled decode produced replacement characters"
    ));
    assert!(logs_contain("unknown charset label"));
}

#[tracing_test::traced_test]
#[test]
fn failed_detection_returns_lossy_utf8_and_marks_uncertainty() {
    let cases: &[&[u8]] = &[
        b"It\x92s a nice day, isn\x92t it? \x93quoted\x94 and an \x97 em dash, plus more text.",
        b"valid prefix text that is mostly fine \xff and a valid suffix",
    ];
    for bytes in cases {
        let decoded = decode_body(bytes.to_vec(), Some("utf-8"));
        assert!(decoded.uncertain);
        assert_eq!(decoded.text, String::from_utf8_lossy(bytes));
    }
    assert!(logs_contain("DECODE_UNCERTAIN"));
}

#[test]
fn tightly_sized_utf8_body_transfers_its_allocation() {
    let input = "雪�".repeat(175_000).into_bytes();
    assert_eq!(input.len(), input.capacity());
    let pointer = input.as_ptr();
    let body = decode_body(input, None);
    assert_eq!(body.text.as_ptr(), pointer);
    assert!(!body.uncertain);
}
