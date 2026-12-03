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
    [
        encoding_rs::UTF_8,
        encoding_rs::SHIFT_JIS,
        encoding_rs::EUC_JP,
        encoding_rs::ISO_2022_JP,
        encoding_rs::BIG5,
        encoding_rs::GBK,
        encoding_rs::GB18030,
        encoding_rs::EUC_KR,
    ]
    .contains(&encoding)
}

#[cfg(test)]
mod tests {
    use super::{decode_clean, is_reliable_detection};
    use encoding_rs::{
        BIG5, EUC_JP, EUC_KR, GB18030, GBK, ISO_2022_JP, ISO_8859_2, KOI8_U, MACINTOSH, SHIFT_JIS,
        UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1251, WINDOWS_1252,
    };

    #[test]
    fn clean_decoding_distinguishes_literal_replacement_from_malformed_input() {
        assert_eq!(decode_clean(UTF_8, "�".as_bytes()).as_deref(), Some("�"));
        assert_eq!(decode_clean(UTF_8, b"\xef\xbf"), None);
        assert_eq!(decode_clean(UTF_8, b"\xfe\xff\0A").as_deref(), Some("A"));
    }

    #[test]
    fn only_multi_byte_encodings_pass_the_reliability_gate() {
        for encoding in [
            UTF_8,
            SHIFT_JIS,
            EUC_JP,
            ISO_2022_JP,
            BIG5,
            GBK,
            GB18030,
            EUC_KR,
        ] {
            assert!(is_reliable_detection(encoding), "{}", encoding.name());
        }
        for encoding in [
            WINDOWS_1252,
            WINDOWS_1251,
            ISO_8859_2,
            KOI8_U,
            MACINTOSH,
            UTF_16LE,
            UTF_16BE,
        ] {
            assert!(!is_reliable_detection(encoding), "{}", encoding.name());
        }
    }
}
