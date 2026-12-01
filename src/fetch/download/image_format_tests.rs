use super::*;

#[test]
fn svg_is_not_a_saved_image_format_because_it_is_markup_not_raster() {
    for mime in ["image/svg+xml", "IMAGE/SVG+XML"] {
        assert_eq!(ImageFormat::from_mime(mime), None, "{mime}");
    }
}

#[test]
fn complete_signatures_identify_the_format() {
    let bodies: [(&[u8], ImageFormat); 5] = [
        (b"\x89PNG\r\n\x1a\n", ImageFormat::Png),
        (b"\xff\xd8\xff", ImageFormat::Jpeg),
        (b"GIF87a", ImageFormat::Gif),
        (b"GIF89a", ImageFormat::Gif),
        (b"RIFF\x00\x00\x00\x00WEBP", ImageFormat::Webp),
    ];
    for (body, expected) in bodies {
        assert_eq!(ImageFormat::from_signature(body), Some(expected));
        for end in 0..body.len() {
            assert_eq!(ImageFormat::from_signature(&body[..end]), None);
        }
    }
}
