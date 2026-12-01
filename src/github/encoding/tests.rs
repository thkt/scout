use std::assert_matches;

use super::*;

#[test]
fn identical_bytes_can_represent_two_distinct_original_texts() {
    for (encoding, original) in [("utf-8", "¢"), ("shift_jis", "ﾂ｢")] {
        let bytes = [0xc2, 0xa2];
        assert_eq!(decode_bytes(&bytes, Some(encoding)).unwrap().text, original);
        let (encoded, _, errors) = Encoding::for_label(encoding.as_bytes())
            .unwrap()
            .encode(original);
        assert!(!errors);
        assert_eq!(encoded.as_ref(), bytes);
    }
}

#[test]
fn decoding_priority_and_metadata() {
    let sjis: &[u8] = b"\x83\x65\x83\x58\x83\x67";
    let source = "// Copyright 2026 Example Corp.\n// Licensed under MIT\nfn main() {\n    let msg = \"テスト\";\n}\n";
    let (mixed, _, _) = encoding_rs::SHIFT_JIS.encode(source);
    for (bytes, hint, text, encoding_label) in [
        (sjis, Some("shift_jis"), "テスト", Some("shift_jis")),
        (
            b"\xc6\xfc\xcb\xdc\xb8\xec",
            Some("euc-jp"),
            "日本語",
            Some("euc-jp"),
        ),
        (b"\xef\xbb\xbfA", Some("UTF-8"), "\u{feff}A", Some("utf-8")),
        (b"\xef\xbb\xbfA", None, "A", Some("utf-8")),
        (b"A\0", Some("UTF-16LE"), "A", Some("utf-16le")),
        (b"\xfe\xff\0A\0B", None, "AB", Some("utf-16be")),
        (b"\xfe\xff\0H\0i", None, "Hi", Some("utf-16be")),
        (sjis, None, "テスト", Some("shift_jis")),
        (&mixed, None, source, Some("shift_jis")),
        (b"\x1b$B%F%9%H\x1b(B", None, "テスト", Some("iso-2022-jp")),
        (b"", None, "", None),
        (b"plain ascii\n", None, "plain ascii\n", None),
        (
            "日本語と emoji 🎉 と café".as_bytes(),
            None,
            "日本語と emoji 🎉 と café",
            None,
        ),
    ] {
        let result = decode_bytes(bytes, hint).unwrap();
        assert_eq!(
            (result.text.as_str(), result.encoding_label.as_deref()),
            (text, encoding_label),
            "{bytes:?} {hint:?}"
        );
    }
}

#[test]
fn rejection_and_retry_guidance() {
    let single_byte = b"caf\xe9 cr\xe8me br\xfbl\xe9e \xe0 la fran\xe7aise, d\xe9j\xe0 vu";
    let cases: &[(&[u8], Option<&str>, &[&str])] = &[
        (
            b"any",
            Some("zzz-invalid-encoding"),
            &["zzz-invalid-encoding", "shift_jis"],
        ),
        (
            &[0x83, 0x3f].repeat(8),
            Some("shift_jis"),
            &["shift_jis", "--encoding"],
        ),
        (b"\xef\xbb\xbfA", Some("bad-hint"), &["bad-hint"]),
        (b"\x7fELF\x02\x01\x01\0\0\0", None, &["binary"]),
        (&[0xfd, 0xff].repeat(12), None, &[]),
        (b"\xfe\xff\xd8\0", None, &["UTF-16BE", "--encoding"]),
        (single_byte, None, &["Retry with --encoding windows-1252"]),
    ];
    for &(bytes, hint, required) in cases {
        let Err(GitHubError::NonUtf8(message)) = decode_bytes(bytes, hint) else {
            panic!("expected NonUtf8 for {bytes:?}, {hint:?}");
        };
        for part in required {
            assert!(message.contains(part), "{message}");
        }
    }
}

#[test]
fn failed_trusted_guess_is_not_a_retry_candidate() {
    use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};

    let text = "これは日本語のテキストです。".repeat(8);
    let mut damaged = encoding_rs::SHIFT_JIS.encode(&text).0.into_owned();
    damaged.push(0xff);
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Allow);
    detector.feed(&damaged, true);
    assert_eq!(
        detector.guess(None, Utf8Detection::Allow),
        encoding_rs::SHIFT_JIS
    );

    let Err(GitHubError::NonUtf8(message)) = decode_bytes(&damaged, None) else {
        panic!("expected corrupt Shift_JIS to fail");
    };
    assert!(!message.contains("Retry with"), "{message}");
    assert!(message.contains("--encoding shift_jis"), "{message}");
}

#[test]
fn content_decodes_from_plain_and_line_wrapped_base64() {
    for encoded in ["aGVsbG8gd29ybGQ=", "aGVs\nbG8g\nd29y\nbGQ=\n"] {
        assert_eq!(decode_content(encoded, None).unwrap().text, "hello world");
    }
}

#[test]
fn invalid_base64_returns_decode_error() {
    assert_matches!(
        decode_content("!!!not-base64!!!", None),
        Err(GitHubError::Decode(_))
    );
}
