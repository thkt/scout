use std::mem;

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::Encoding;

pub(crate) enum DetectionError {
    Untrusted(&'static Encoding),
    Invalid,
}

pub(crate) fn detect(bytes: &mut Vec<u8>) -> Result<(&'static Encoding, String), DetectionError> {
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

pub(crate) fn decode_clean(encoding: &'static Encoding, bytes: &mut Vec<u8>) -> Option<String> {
    let selected = Encoding::for_bom(bytes).unwrap_or((encoding, 0));
    decode_selected(bytes, selected)
}

pub(crate) fn decode_selected(
    bytes: &mut Vec<u8>,
    (encoding, skip): (&'static Encoding, usize),
) -> Option<String> {
    if encoding == encoding_rs::UTF_8 && skip == 0 && bytes.capacity() == bytes.len() {
        return match String::from_utf8(mem::take(bytes)) {
            Ok(text) => Some(text),
            Err(error) => {
                *bytes = error.into_bytes();
                None
            }
        };
    }
    encoding
        .decode_without_bom_handling_and_without_replacement(&bytes[skip..])
        .map(std::borrow::Cow::into_owned)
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
    fn clean_decoding_matches_encoding_rs_and_preserves_failed_inputs() {
        let pairs = (0..=255).flat_map(|a| [0, 27, 65, 127, 128, 190, 255].map(|b| vec![a, b]));
        for input in pairs.chain([
            b"\x1b$B%F%9%H\x1b(B".to_vec(),
            b"\xef\xbb\xbfA".to_vec(),
            b"\xfe\xff\0A".to_vec(),
            b"\xff\xfe\0".to_vec(),
            "雪�".as_bytes().to_vec(),
        ]) {
            for encoding in [
                UTF_8,
                encoding_rs::ISO_2022_JP,
                encoding_rs::SHIFT_JIS,
                encoding_rs::UTF_16BE,
                encoding_rs::REPLACEMENT,
                encoding_rs::WINDOWS_1252,
            ] {
                let (reference, _, malformed) = encoding.decode(&input);
                for extra in [0, 8192] {
                    let mut bytes = Vec::with_capacity(input.len() + extra);
                    bytes.extend_from_slice(&input);
                    let decoded = decode_clean(encoding, &mut bytes);
                    assert_eq!(
                        decoded.as_deref(),
                        (!malformed).then_some(reference.as_ref())
                    );
                    if let Some(text) = decoded {
                        if extra > 0 {
                            assert!(text.capacity() < extra);
                        }
                    } else {
                        assert_eq!(bytes, input);
                    }
                }
            }
        }
    }

    #[test]
    fn clean_decoding_distinguishes_literal_replacement_from_malformed_input() {
        assert_eq!(
            decode_clean(UTF_8, &mut "�".as_bytes().to_vec()).as_deref(),
            Some("�")
        );
        assert_eq!(decode_clean(UTF_8, &mut b"\xef\xbf".to_vec()), None);
        assert_eq!(
            decode_clean(UTF_8, &mut b"\xfe\xff\0A".to_vec()).as_deref(),
            Some("A")
        );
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
