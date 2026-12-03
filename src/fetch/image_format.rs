use std::ops::Range;

const RIFF_FORM_TYPE: Range<usize> = 8..12;
pub(super) const LONGEST_SIGNATURE_BYTES: usize = RIFF_FORM_TYPE.end;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    Webp,
}

impl ImageFormat {
    pub(super) fn from_mime(mime: &str) -> Option<Self> {
        match mime.to_ascii_lowercase().as_str() {
            "image/png" => Some(Self::Png),
            "image/jpeg" | "image/jpg" => Some(Self::Jpeg),
            "image/gif" => Some(Self::Gif),
            "image/webp" => Some(Self::Webp),
            _ => None,
        }
    }

    pub(crate) fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
        }
    }

    pub(super) fn from_signature(head: &[u8]) -> Option<Self> {
        match head.first()? {
            0x89 if head.starts_with(b"\x89PNG\r\n\x1a\n") => Some(Self::Png),
            0xff if head.starts_with(b"\xff\xd8\xff") => Some(Self::Jpeg),
            b'G' if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") => Some(Self::Gif),
            b'R' if head.starts_with(b"RIFF") && head.get(RIFF_FORM_TYPE) == Some(b"WEBP") => {
                Some(Self::Webp)
            }
            _ => None,
        }
    }
}
