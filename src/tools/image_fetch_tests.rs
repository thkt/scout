use crate::test_support::{body_ok, expect_get, mock_server_or_skip};

use super::test_helpers::scout_reaching;

#[tokio::test]
async fn interrupted_image_fetch_writes_no_file() {
    let server = mock_server_or_skip!("tools::image_fetch");
    expect_get(
        &server,
        "/picture.png",
        1,
        body_ok(b"\x89PNG\r\n\x1a\n pixels".as_slice(), "image/png"),
    )
    .await;
    let (scout, url) = scout_reaching(&server, "/picture.png");
    let dir = tempfile::tempdir().unwrap();
    let saved = dir.path().join("saved.png");
    let fetch = scout.run_cli(["fetch", &url, "--output", saved.to_str().unwrap()]);

    let (result, ()) = tokio::join!(fetch, async {
        scout.cancel_handle().send_replace(true);
    });

    assert!(
        result.is_err(),
        "an interrupted fetch must not report success"
    );
    assert!(
        !saved.exists(),
        "an interrupted fetch must not save the image"
    );
}
