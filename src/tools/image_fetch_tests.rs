use crate::test_support::{expect_get, mock_server_or_skip};
use wiremock::ResponseTemplate;

use super::params::FetchParams;
use super::test_helpers::scout_reaching;

#[tokio::test]
async fn interrupted_image_fetch_writes_no_file() {
    let server = mock_server_or_skip!("tools::image_fetch");
    expect_get(
        &server,
        "/picture.png",
        1,
        ResponseTemplate::new(200)
            .insert_header("content-type", "image/png")
            .set_body_bytes(b"\x89PNG\r\n\x1a\n pixels".to_vec()),
    )
    .await;
    let addr = *server.address();
    let scout = scout_reaching(addr);
    let dir = tempfile::tempdir().unwrap();
    let saved = dir.path().join("saved.png");
    let mut params = FetchParams::for_test(&format!(
        "http://scout-test.example:{}/picture.png",
        addr.port()
    ));
    params.output = Some(saved.to_str().unwrap().to_owned());

    let (result, ()) = tokio::join!(scout.fetch(params), async {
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
