mod common;

use common::fetch_response;
use serde_json::json;
use std::fs;
use std::io::ErrorKind;
use std::iter::once;
use std::path::Path;

const URL: &str = "http://scout-audit.example/picture";

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\xff\xfe\x80 pixels";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\xff\xfe\x80";
const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\xff\xfe\x00";
const WEBP: &[u8] = b"RIFF\x1a\x00\x00\x00WEBPVP8 \xff\xfe\x80\x00";

#[test]
fn declared_and_untyped_images_are_saved_verbatim_in_both_formats() {
    for (declared, mime, body) in [
        ("image/png", "image/png", PNG),
        ("IMAGE/JPEG", "image/jpeg", JPEG),
        ("image/gif; q=1", "image/gif", GIF),
        (" image/webp ", "image/webp", WEBP),
    ] {
        for header in once(Some(declared.as_bytes())).chain(UNTYPED_HEADERS) {
            assert_saved(URL, Path::new("saved.bin"), header, mime, body);
        }
    }
    assert_saved(
        URL,
        Path::new("saved.png"),
        Some(b"image/png"),
        "image/png",
        PNG,
    );
    for (header, body) in [
        (None, b"\xff\xd8\xff".as_slice()),
        (Some(b"image/jpg".as_slice()), JPEG),
    ] {
        assert_saved(URL, Path::new("saved.jpg"), header, "image/jpeg", body);
    }
}

#[test]
fn output_path_validation_precedes_the_request_and_preserves_the_filesystem() {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("saved.png");
    let missing = dir.path().join("absent");
    fs::write(&existing, b"earlier content").unwrap();
    let proxy = common::loopback::bind_loopback("invalid image output");
    let address = proxy.as_ref().map(|listener| {
        listener.set_nonblocking(true).unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    });
    for path in [&existing, &missing.join("saved.png")] {
        for json_mode in [false, true] {
            let mut cmd = common::scout_with_clean_env();
            if let Some(addr) = &address {
                cmd.env("HTTP_PROXY", addr);
            }
            cmd.env("SCOUT_FETCH_TIMEOUT_SECS", "1")
                .args(["fetch", URL, "--output"])
                .arg(path);
            if json_mode {
                cmd.arg("--json");
            }
            let output = cmd.output().unwrap();
            if json_mode {
                let error = common::assert_cli_failure(&output, 74, "IO_ERROR", "image preflight");
                assert!(
                    error["error"]["message"]
                        .as_str()
                        .unwrap()
                        .contains(path.to_str().unwrap())
                );
            } else {
                assert_eq!(output.status.code(), Some(74), "{output:?}");
                assert!(output.stdout.is_empty());
            }
            if let Some(listener) = &proxy {
                assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
            }
            assert_eq!(fs::read(&existing).unwrap(), b"earlier content");
            assert!(!missing.exists());
        }
    }
}

#[test]
fn saved_metadata_keeps_the_whole_path_and_url_and_escapes_yaml_controls() {
    let path = Path::new(&"d".repeat(200))
        .join("e".repeat(200))
        .join(format!("{}.png", "f".repeat(100)));
    assert!(path.to_str().unwrap().len() > 450);
    let url = format!("{URL}?signature={}", "s".repeat(500));
    assert_saved(&url, &path, Some(b"image/png"), "image/png", PNG);
    #[cfg(unix)]
    assert_saved(
        URL,
        Path::new("page\u{c}\u{85}.png"),
        Some(b"image/png"),
        "image/png",
        PNG,
    );
}

#[cfg(unix)]
#[test]
fn non_utf8_output_path_is_a_usage_error() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let output = common::scout_with_clean_env()
        .args(["fetch", URL, "--output"])
        .arg(OsString::from_vec(b"saved-\xff.png".to_vec()))
        .output()
        .expect("scout should launch");

    assert_eq!(output.status.code(), Some(64), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
}

const UNTYPED_HEADERS: [Option<&[u8]>; 5] = [
    None,
    Some(b"application/octet-stream"),
    Some(b"Application/Octet-Stream; charset=binary"),
    Some(b""),
    Some(b"; charset=binary"),
];

#[track_caller]
fn assert_saved(url: &str, filename: &Path, header: Option<&[u8]>, mime: &str, body: &[u8]) {
    for json_mode in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(filename);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let path = path.to_str().unwrap();
        let mut flags = vec!["--output", path];
        if json_mode {
            flags.push("--json");
        }
        let Some(output) = fetch_response(url, header, body, &flags) else {
            return;
        };
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(fs::read(path).unwrap(), body);
        let bytes = body.len();
        let expected = if json_mode {
            let data = json!({"path":path, "url":url, "content_type":mime, "bytes":bytes});
            format!("{{\"data\":{data},\"degraded\":false,\"notes\":[]}}\n")
        } else {
            let path = path
                .replace('\\', r"\\")
                .replace('\u{c}', r"\x0C")
                .replace('\u{85}', r"\x85");
            format!(
                "---\npath: \"{path}\"\nurl: \"{url}\"\ncontent_type: \"{mime}\"\nbytes: {bytes}\n---\n"
            )
        };
        assert_eq!(output.stdout, expected.as_bytes(), "{header:?}");
    }
}

const SAVE_BIN: &[&str] = &["--output", "saved.bin"];
const SAVE_PNG: &[&str] = &["--output", "saved.png"];
const SAVE_JS: &[&str] = &["--js", "--output", "saved.png"];
const TEXT_HINT: &str = "remove --output to fetch this URL as text";
const MEDIA_HINT: &str = "scout fetches text, XML, PDF, and PNG, JPEG, GIF or WebP images only";
const JS_ERROR: (&str, &str) = (
    "--js does not apply to an image",
    "remove --js; an image is saved as the server sent it",
);

fn not_image(mime: &str) -> String {
    format!("--output saves PNG, JPEG, GIF, or WebP only; response content type is {mime}")
}

#[test]
fn declared_image_requires_output_and_a_matching_signature() {
    for (mime, body) in [("image/png", PNG), ("image/jpg", JPEG)] {
        let message = format!("unsupported content type: {mime} (expected text, HTML or PDF)");
        reject(
            Some(mime.as_bytes()),
            body,
            &[],
            (
                &message,
                "pass --output <path> (without --js) to save this image",
            ),
        );
    }
    for (mime, body) in [
        (
            "image/png",
            b"<html><body>not a picture</body></html>".as_slice(),
        ),
        ("image/png", JPEG),
        ("image/jpeg", PNG),
        ("image/gif", b"GIF90a"),
        ("image/webp", b"RIFF\x1a\x00\x00\x00WAVEfmt "),
        ("image/png", b"\x89PNG"),
    ] {
        let message = format!("response body is not {mime} data");
        reject(
            Some(mime.as_bytes()),
            body,
            SAVE_BIN,
            (
                &message,
                "the server sent content that does not match its Content-Type",
            ),
        );
    }
}

#[test]
fn text_alternative_depends_on_the_media_type_and_preserves_the_diagnostic_label() {
    for (mime, hint) in [
        ("text/html", TEXT_HINT),
        ("text/plain", TEXT_HINT),
        ("application/xml", TEXT_HINT),
        ("image/svg+xml", MEDIA_HINT),
        ("image/bmp", MEDIA_HINT),
        ("application/json", MEDIA_HINT),
    ] {
        reject(
            Some(mime.as_bytes()),
            b"<svg><p>body text</p></svg>",
            SAVE_BIN,
            (&not_image(mime), hint),
        );
    }
    for (header, label, hint) in [
        (
            Some(b"image/png\xe9".as_slice()),
            "not valid ASCII",
            TEXT_HINT,
        ),
        (Some(b"missing"), "missing", MEDIA_HINT),
        (Some(b"not valid ASCII"), "not valid ASCII", MEDIA_HINT),
    ] {
        reject(header, PNG, SAVE_PNG, (&not_image(label), hint));
    }
}

#[test]
fn untyped_responses_are_sniffed_before_checking_the_js_conflict_or_reading_the_remainder() {
    for body in [PNG, b"not png data".as_slice()] {
        reject(Some(b"image/png"), body, SAVE_JS, JS_ERROR);
    }
    reject(
        Some(b"text/html"),
        b"<p>page</p>",
        SAVE_JS,
        (&not_image("text/html"), TEXT_HINT),
    );
    let mut oversized = PNG.to_vec();
    oversized.resize(10_000_001, 0);
    for (header, label, hint) in [
        (UNTYPED_HEADERS[0], "missing", TEXT_HINT),
        (UNTYPED_HEADERS[1], "application/octet-stream", MEDIA_HINT),
    ] {
        for body in [PNG, oversized.as_slice()] {
            reject(header, body, SAVE_JS, JS_ERROR);
        }
        let error = not_image(label);
        reject(header, b"<p>page</p>", SAVE_JS, (&error, hint));
        for body in [
            b"<html><body>not a picture</body></html>".as_slice(),
            b"\x89PNG",
            b"",
        ] {
            reject(header, body, SAVE_BIN, (&error, hint));
        }
    }
}

#[track_caller]
fn reject(header: Option<&[u8]>, body: &[u8], flags: &[&str], (message, hint): (&str, &str)) {
    let dir = tempfile::tempdir().unwrap();
    for json_mode in [false, true] {
        let mut cmd = common::scout_with_clean_env();
        cmd.current_dir(dir.path()).args(["fetch", URL]).args(flags);
        if json_mode {
            cmd.arg("--json");
        }
        let Some(output) = common::with_http_response(&mut cmd, header, body) else {
            return;
        };
        assert_eq!(output.status.code(), Some(65), "{output:?}");
        assert!(output.stdout.is_empty());
        if json_mode {
            let envelope = common::parse_envelope(&output, "image rejection");
            assert_eq!(
                envelope,
                json!({"error":{"code":"DATA_ERROR","message":message,"next_step":hint,"retryable":false}})
            );
        } else {
            let stderr = String::from_utf8(output.stderr).unwrap();
            let diagnostic = format!("error: {message} — {hint}\n");
            assert!(stderr.ends_with(&diagnostic), "{stderr}");
            for needle in ["remove --js", "remove --output", "missing"] {
                assert_eq!(
                    stderr.contains(needle),
                    diagnostic.contains(needle),
                    "{stderr}"
                );
            }
        }
        assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
    }
}
