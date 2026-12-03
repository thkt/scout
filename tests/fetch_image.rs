mod common;

use std::fs;
use std::iter::once;
use std::path::Path;
use std::process::Output;
use std::sync::atomic::Ordering;

const URL: &str = "http://scout-audit.example/picture";

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\xff\xfe\x80 pixels";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\xff\xfe\x80";
const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\xff\xfe\x00";
const WEBP: &[u8] = b"RIFF\x1a\x00\x00\x00WEBPVP8 \xff\xfe\x80\x00";

#[test]
fn declared_and_untyped_images_are_saved_verbatim_with_canonical_metadata() {
    for (declared, mime, body) in [
        ("image/png", "image/png", PNG),
        ("IMAGE/JPEG", "image/jpeg", JPEG),
        ("image/gif; q=1", "image/gif", GIF),
        (" image/webp ", "image/webp", WEBP),
    ] {
        let declared = content_type_header(declared);
        for headers in once(declared.as_str()).chain(UNTYPED_HEADERS) {
            let dir = tempfile::tempdir().expect("temp dir");
            assert_saved(
                URL,
                &dir.path().join("saved.bin"),
                headers.as_bytes(),
                mime,
                body,
            );
        }
    }
}

#[test]
fn image_response_json_data_has_path_url_content_type_and_bytes() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("saved.png");
    let Some(output) = fetch_with_headers(
        URL,
        b"Content-Type: image/png\r\n",
        PNG,
        &["--output", path_str(&path), "--json"],
    ) else {
        return;
    };

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let envelope: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("JSON envelope");
    assert_eq!(
        envelope["data"],
        serde_json::json!({
            "path": path_str(&path),
            "url": URL,
            "content_type": "image/png",
            "bytes": PNG.len(),
        })
    );
    assert_eq!(fs::read(&path).expect("saved file"), PNG);
}

#[test]
fn image_response_without_output_is_rejected_with_an_output_hint() {
    for (declared, body, hint) in [
        ("image/png", PNG, "--output"),
        ("image/jpg", JPEG, "pass --output"),
    ] {
        let Some(output) =
            fetch_with_headers(URL, content_type_header(declared).as_bytes(), body, &[])
        else {
            return;
        };
        assert_eq!(output.status.code(), Some(65), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(hint), "{stderr}");
    }
}

#[test]
fn image_body_not_matching_its_content_type_is_rejected_without_a_file() {
    for (content_type, body) in [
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
        assert_rejected(
            content_type_header(content_type).as_bytes(),
            body,
            "saved.bin",
            &[],
            &[],
        );
    }
}

#[test]
fn existing_output_file_is_refused_before_any_request() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("saved.png");
    fs::write(&path, b"earlier content").expect("seed file");
    let output = fetch_without_network(&["--output", path_str(&path)]);

    assert_eq!(output.status.code(), Some(74), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(fs::read(&path).expect("seed file"), b"earlier content");
}

#[test]
fn output_path_in_a_missing_directory_is_refused_before_any_request() {
    let dir = tempfile::tempdir().expect("temp dir");
    let parent = dir.path().join("absent");
    let path = parent.join("saved.png");
    let output = fetch_without_network(&["--output", path_str(&path)]);

    assert_eq!(output.status.code(), Some(74), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(!parent.exists(), "parent directory must not be created");
}

#[test]
fn non_image_response_with_output_is_rejected_without_a_file() {
    for (content_type, fetchable_as_text) in [
        ("text/html", true),
        ("text/plain", true),
        ("application/xml", true),
        ("image/svg+xml", false),
        ("image/bmp", false),
        ("application/json", false),
    ] {
        assert_rejected(
            content_type_header(content_type).as_bytes(),
            b"<svg><p>body text</p></svg>",
            "saved.bin",
            &[],
            &[("remove --output", fetchable_as_text)],
        );
    }
}

#[test]
fn js_conflict_depends_on_media_type_before_reading_the_remaining_image_body() {
    let js = &["--js"];
    for body in [PNG, b"not png data".as_slice()] {
        assert_rejected(
            b"Content-Type: image/png\r\n",
            body,
            "saved.png",
            js,
            &[("remove --js", true)],
        );
    }
    assert_rejected(
        b"Content-Type: text/html\r\n",
        b"<p>page</p>",
        "saved.png",
        js,
        &[("remove --output", true), ("remove --js", false)],
    );

    let mut oversized = PNG.to_vec();
    oversized.resize(10_000_001, 0);
    for headers in [UNTYPED_HEADERS[0], UNTYPED_HEADERS[1]] {
        for body in [PNG, oversized.as_slice()] {
            assert_rejected(
                headers.as_bytes(),
                body,
                "saved.png",
                js,
                &[("remove --js", true)],
            );
        }
        assert_rejected(
            headers.as_bytes(),
            b"<p>page</p>",
            "saved.png",
            js,
            &[("remove --js", false), ("content type", true)],
        );
    }
}

#[test]
fn long_url_and_path_are_reported_whole() {
    let dir = tempfile::tempdir().expect("temp dir");
    let parent = dir.path().join("d".repeat(200)).join("e".repeat(200));
    fs::create_dir_all(&parent).expect("nested directories");
    let path = parent.join(format!("{}.png", "f".repeat(100)));
    assert!(
        path_str(&path).len() > 450,
        "fixture path must exceed the 450-byte frontmatter field budget"
    );
    let url = format!("{URL}?signature={}", "s".repeat(500));
    assert_saved(
        &url,
        &path,
        b"Content-Type: image/png\r\n",
        "image/png",
        PNG,
    );
}

#[cfg(unix)]
#[test]
fn output_path_with_control_characters_is_escaped_in_frontmatter() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("page\u{c}\u{85}.png");
    let Some(output) = fetch_with_headers(
        URL,
        b"Content-Type: image/png\r\n",
        PNG,
        &["--output", path_str(&path)],
    ) else {
        return;
    };
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(fs::read(path).unwrap(), PNG);
    let markdown = String::from_utf8(output.stdout).unwrap();
    let escaped_path = dir.path().join(r"page\x0C\x85.png");
    assert_eq!(
        markdown.lines().nth(1).unwrap(),
        format!("path: \"{}\"", path_str(&escaped_path))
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

const UNTYPED_HEADERS: [&str; 5] = [
    "",
    "Content-Type: application/octet-stream\r\n",
    "Content-Type: Application/Octet-Stream; charset=binary\r\n",
    "Content-Type: \r\n",
    "Content-Type: ; charset=binary\r\n",
];

#[test]
fn short_untyped_and_jpg_alias_responses_are_saved_as_jpeg() {
    for (headers, body) in [
        (b"".as_slice(), b"\xff\xd8\xff".as_slice()),
        (b"Content-Type: image/jpg\r\n", JPEG),
    ] {
        let dir = tempfile::tempdir().expect("temp dir");
        assert_saved(
            URL,
            &dir.path().join("saved.jpg"),
            headers,
            "image/jpeg",
            body,
        );
    }
}

#[test]
fn untyped_non_image_body_is_rejected_without_a_file() {
    for (headers, fetchable_as_text) in [(UNTYPED_HEADERS[0], true), (UNTYPED_HEADERS[1], false)] {
        for body in [
            b"<html><body>not a picture</body></html>".as_slice(),
            b"\x89PNG",
            b"",
        ] {
            assert_rejected(
                headers.as_bytes(),
                body,
                "saved.bin",
                &[],
                &[("remove --output", fetchable_as_text)],
            );
        }
    }
}

#[test]
fn non_ascii_content_type_is_rejected_even_when_the_body_is_a_png() {
    assert_rejected(
        b"Content-Type: image/png\xe9\r\n",
        PNG,
        "saved.png",
        &[],
        &[
            ("content type is not valid ASCII", true),
            ("missing", false),
            ("remove --output", true),
        ],
    );
}

#[test]
fn literal_diagnostic_labels_in_headers_are_unsupported_media_types() {
    for label in ["missing", "not valid ASCII"] {
        let header = format!("Content-Type: {label}\r\n");
        assert_rejected(
            header.as_bytes(),
            PNG,
            "saved.png",
            &[],
            &[
                ("remove --output", false),
                ("scout fetches text, XML", true),
            ],
        );
    }
}

#[track_caller]
fn assert_saved(url: &str, path: &Path, headers: &[u8], mime: &str, body: &[u8]) {
    let path = path_str(path);
    let Some(output) = fetch_with_headers(url, headers, body, &["--output", path]) else {
        return;
    };
    assert_eq!(output.status.code(), Some(0), "{headers:?}: {output:?}");
    assert_eq!(fs::read(path).expect("saved file"), body, "{headers:?}");
    assert_eq!(
        String::from_utf8(output.stdout).expect("UTF-8 output"),
        format!(
            "---\npath: \"{path}\"\nurl: \"{url}\"\ncontent_type: \"{mime}\"\nbytes: {}\n---\n",
            body.len()
        ),
        "{headers:?}"
    );
}

#[track_caller]
fn assert_rejected(
    headers: &[u8],
    body: &[u8],
    filename: &str,
    flags: &[&str],
    hints: &[(&str, bool)],
) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join(filename);
    let mut args = flags.to_vec();
    args.extend(["--output", path_str(&path)]);
    let Some(output) = fetch_with_headers(URL, headers, body, &args) else {
        return;
    };
    assert_eq!(output.status.code(), Some(65), "{headers:?}: {output:?}");
    assert!(output.stdout.is_empty(), "{headers:?}: {output:?}");
    assert!(!path.exists(), "{headers:?}: file must not be created");
    let stderr = String::from_utf8_lossy(&output.stderr);
    for &(hint, present) in hints {
        assert_eq!(
            stderr.contains(hint),
            present,
            "{headers:?}, {hint:?}: {stderr}"
        );
    }
}

fn content_type_header(value: &str) -> String {
    format!("Content-Type: {value}\r\n")
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("UTF-8 temp path")
}

fn fetch_without_network(args: &[&str]) -> Output {
    common::scout_with_clean_env()
        .args(["fetch", URL])
        .args(args)
        .output()
        .expect("scout should launch")
}

fn fetch_with_headers(url: &str, headers: &[u8], body: &[u8], args: &[&str]) -> Option<Output> {
    let mut response = b"HTTP/1.1 200 OK\r\n".to_vec();
    response.extend_from_slice(headers);
    response.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    response.extend_from_slice(body);
    let (proxy, connections, handle) = common::spawn_mock_proxy_raw_response(&response)?;
    let output = common::scout_with_clean_env()
        .env("HTTP_PROXY", &proxy)
        .args(["fetch", url])
        .args(args)
        .output()
        .expect("scout should launch");
    assert_eq!(connections.load(Ordering::SeqCst), 1, "{output:?}");
    handle.join().expect("proxy should finish");
    Some(output)
}
