use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::Encoding;

pub(crate) enum DetectionError {
    Untrusted(&'static Encoding),
    Invalid,
}

pub(crate) fn detect(bytes: &[u8]) -> Result<(&'static Encoding, String), DetectionError> {
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Allow);
    detector.feed(bytes, true);
    let encoding = detector.guess(None, Utf8Detection::Allow);
    if !is_reliable_detection(encoding) {
        return Err(DetectionError::Untrusted(encoding));
    }
    decode_clean(encoding, bytes)
        .map(|text| (encoding, text))
        .ok_or(DetectionError::Invalid)
}

pub(crate) fn decode_clean(encoding: &'static Encoding, bytes: &[u8]) -> Option<String> {
    let (text, _, had_errors) = encoding.decode(bytes);
    (!had_errors).then(|| text.into_owned())
}

fn is_reliable_detection(encoding: &'static Encoding) -> bool {
    !encoding.is_single_byte()
        && ![
            encoding_rs::UTF_16BE,
            encoding_rs::UTF_16LE,
            encoding_rs::REPLACEMENT,
        ]
        .contains(&encoding)
}

#[cfg(test)]
mod tests {
    use super::{decode_clean, is_reliable_detection};
    use encoding_rs::{Encoding, UTF_8};

    #[test]
    fn clean_decoding_distinguishes_literal_replacement_from_malformed_input() {
        assert_eq!(decode_clean(UTF_8, "�".as_bytes()).as_deref(), Some("�"));
        assert_eq!(decode_clean(UTF_8, b"\xef\xbf"), None);
        assert_eq!(decode_clean(UTF_8, b"\xfe\xff\0A").as_deref(), Some("A"));
    }

    #[test]
    fn only_multi_byte_encodings_pass_the_reliability_gate() {
        for (expected, labels) in [
            (
                true,
                "utf-8 shift_jis euc-jp iso-2022-jp big5 gbk gb18030 euc-kr",
            ),
            (
                false,
                "utf-16be utf-16le replacement ibm866 koi8-r koi8-u macintosh x-mac-cyrillic x-user-defined",
            ),
            (
                false,
                "iso-8859-2 iso-8859-3 iso-8859-4 iso-8859-5 iso-8859-6 iso-8859-7 iso-8859-8 iso-8859-8-i iso-8859-10 iso-8859-13 iso-8859-14 iso-8859-15 iso-8859-16",
            ),
            (
                false,
                "windows-874 windows-1250 windows-1251 windows-1252 windows-1253 windows-1254 windows-1255 windows-1256 windows-1257 windows-1258",
            ),
        ] {
            for label in labels.split_ascii_whitespace() {
                let encoding = Encoding::for_label(label.as_bytes()).unwrap();
                assert_eq!(is_reliable_detection(encoding), expected, "{label}");
            }
        }
    }
}
