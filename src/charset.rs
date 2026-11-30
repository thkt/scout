//! Reliability-gated charset detection shared by fetch and GitHub.

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::Encoding;

pub(crate) enum Detection {
    Decoded(&'static Encoding, String),
    Untrusted(&'static Encoding),
    Invalid,
}

pub(crate) fn detect(bytes: &[u8]) -> Detection {
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Allow);
    detector.feed(bytes, true);
    let encoding = detector.guess(None, Utf8Detection::Allow);
    if !is_reliable_detection(encoding) {
        return Detection::Untrusted(encoding);
    }
    let (text, _, had_errors) = encoding.decode(bytes);
    if had_errors {
        Detection::Invalid
    } else {
        Detection::Decoded(encoding, text.into_owned())
    }
}

/// Returns true for encodings that chardetng can reliably detect.
///
/// Multi-byte encodings have strict byte-pattern constraints, so a successful decode
/// is meaningful evidence. Single-byte encodings (windows-1252, windows-1251, iso-8859-*,
/// etc.) accept nearly every byte, making `had_errors == false` an unreliable signal.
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
    use super::is_reliable_detection;
    use encoding_rs::{
        BIG5, EUC_JP, EUC_KR, GB18030, GBK, ISO_2022_JP, ISO_8859_2, KOI8_U, MACINTOSH, SHIFT_JIS,
        UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1251, WINDOWS_1252,
    };

    /// [T-CS001][T-CS002][T-CS003] Only the eight trusted guesses pass the reliability gate.
    #[test]
    fn reliability_gate() {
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
