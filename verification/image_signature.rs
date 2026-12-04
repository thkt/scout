// Run with: kani verification/image_signature.rs
#[path = "../src/fetch/image_format.rs"]
mod image_format;

use image_format::{ImageFormat, LONGEST_SIGNATURE_BYTES};

#[kani::proof]
#[kani::unwind(12)]
fn mime_lookup_agrees_with_the_case_folded_wire_names() {
    let bytes: [u8; 10] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len() && bytes.is_ascii());
    let mime = std::str::from_utf8(&bytes[..len]).unwrap();
    let lowercase = bytes.map(|byte| byte.to_ascii_lowercase());
    let expected = match &lowercase[..len] {
        b"image/png" => Some(ImageFormat::Png),
        b"image/jpeg" | b"image/jpg" => Some(ImageFormat::Jpeg),
        b"image/gif" => Some(ImageFormat::Gif),
        b"image/webp" => Some(ImageFormat::Webp),
        _ => None,
    };
    assert_eq!(ImageFormat::from_mime(mime), expected);
}

#[kani::proof]
#[kani::unwind(13)]
fn signature_matches_each_declared_format() {
    let bytes: [u8; 12] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    let head = &bytes[..len];
    let detected = ImageFormat::from_signature(head);

    assert_eq!(LONGEST_SIGNATURE_BYTES, bytes.len());
    assert_eq!(
        detected == Some(ImageFormat::Png),
        matches!(head, [0x89, b'P', b'N', b'G', 13, 10, 26, 10, ..])
    );
    assert_eq!(
        detected == Some(ImageFormat::Jpeg),
        matches!(head, [0xff, 0xd8, 0xff, ..])
    );
    assert_eq!(
        detected == Some(ImageFormat::Gif),
        matches!(head, [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..])
    );
    assert_eq!(
        detected == Some(ImageFormat::Webp),
        head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP")
    );
}
