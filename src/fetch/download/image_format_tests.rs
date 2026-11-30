use super::*;

#[test]
fn svg_is_not_a_saved_image_format_because_it_is_markup_not_raster() {
    for mime in ["image/svg+xml", "IMAGE/SVG+XML"] {
        assert_eq!(ImageFormat::from_mime(mime), None, "{mime}");
    }
}

#[test]
fn each_signature_identifies_exactly_one_format() {
    let bodies: [(&[u8], ImageFormat); 4] = [
        (b"\x89PNG\r\n\x1a\n rest", ImageFormat::Png),
        (b"\xff\xd8\xff rest", ImageFormat::Jpeg),
        (b"GIF89a rest", ImageFormat::Gif),
        (b"RIFF\x00\x00\x00\x00WEBP rest", ImageFormat::Webp),
    ];
    for (body, expected) in bodies {
        let matching: Vec<_> = [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::Gif,
            ImageFormat::Webp,
        ]
        .into_iter()
        .filter(|format| format.matches_signature(body))
        .collect();
        assert_eq!(matching, [expected], "{body:?}");
    }
}
