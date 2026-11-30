use std::assert_matches;

use super::*;
use DetectionSource::{Bom, Detected, Explicit};

/// [T-GE001][T-GE002][T-GE004][T-GE005][T-GE006][T-GE016][T-GE019]
#[test]
fn decoding_priority_and_metadata() {
    let sjis: &[u8] = b"\x83\x65\x83\x58\x83\x67"; // テスト
    let source = "// Copyright 2026 Example Corp.\n// Licensed under MIT\nfn main() {\n    let msg = \"テスト\";\n}\n";
    let (mixed, _, _) = encoding_rs::SHIFT_JIS.encode(source);
    for (bytes, hint, text, encoding, via) in [
        (sjis, Some("shift_jis"), "テスト", "shift_jis", Explicit),
        (
            b"\xc6\xfc\xcb\xdc\xb8\xec",
            Some("euc-jp"),
            "日本語",
            "euc-jp",
            Explicit,
        ),
        (
            b"\xef\xbb\xbfA",
            Some("UTF-8"),
            "\u{feff}A",
            "utf-8",
            Explicit,
        ),
        (b"A\0", Some("UTF-16LE"), "A", "utf-16le", Explicit),
        (b"\xfe\xff\0A\0B", None, "AB", "utf-16be", Bom),
        (b"\xfe\xff\0H\0i", None, "Hi", "utf-16be", Bom),
        (sjis, None, "テスト", "shift_jis", Detected),
        (&mixed, None, source, "shift_jis", Detected),
        (
            b"\x1b$B%F%9%H\x1b(B",
            None,
            "テスト",
            "iso-2022-jp",
            Detected,
        ),
        (b"", None, "", "utf-8", Detected),
        (b"plain ascii\n", None, "plain ascii\n", "utf-8", Detected),
        (
            "日本語と emoji 🎉 と café".as_bytes(),
            None,
            "日本語と emoji 🎉 と café",
            "utf-8",
            Detected,
        ),
    ] {
        let result = decode_bytes(bytes, hint).unwrap();
        assert_eq!(
            (
                result.text.as_str(),
                result.encoding.as_str(),
                result.source
            ),
            (text, encoding, via),
            "{bytes:?} {hint:?}"
        );
    }
}

/// [T-GE003][T-GE007][T-GE008][T-GE009][T-GE015][T-GE018]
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

/// [T-GE017] A trusted Shift_JIS guess that fails decoding must not be suggested again.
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

/// [T-GE014]
#[test]
fn invalid_base64_returns_decode_error() {
    assert_matches!(
        decode_base64("!!!not-base64!!!"),
        Err(GitHubError::Decode(_))
    );
}
