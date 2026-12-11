use super::{Closest, Snapshot};

const ORIGINAL: &str = "https://pages.example/gone?id=1";

fn closest(available: Option<bool>, status: Option<&str>, timestamp: Option<&str>) -> Closest {
    Closest {
        available,
        status: status.map(str::to_owned),
        timestamp: timestamp.map(str::to_owned),
    }
}

#[test]
fn an_available_capture_with_status_200_becomes_an_id_snapshot_of_the_original_url() {
    assert_eq!(
        Snapshot::of(
            ORIGINAL,
            closest(Some(true), Some("200"), Some("20261211030539"))
        ),
        Some(Snapshot {
            timestamp: "20261211030539".into(),
            url: "https://web.archive.org/web/20261211030539id_/https://pages.example/gone?id=1"
                .into(),
        })
    );
}

#[test]
fn a_capture_that_is_unavailable_not_200_or_without_a_14_digit_timestamp_is_not_used() {
    let stamp = Some("20261211030539");
    for unusable in [
        closest(Some(false), Some("200"), stamp),
        closest(None, Some("200"), stamp),
        closest(Some(true), Some("404"), stamp),
        closest(Some(true), Some("302"), stamp),
        closest(Some(true), None, stamp),
        closest(Some(true), Some("200"), None),
        closest(Some(true), Some("200"), Some("")),
        closest(Some(true), Some("200"), Some("2026121103053")),
        closest(Some(true), Some("200"), Some("202612110305390")),
        closest(Some(true), Some("200"), Some("2026121103053x")),
        closest(Some(true), Some("200"), Some("20261211/30539")),
    ] {
        let shown = format!(
            "{:?} {:?} {:?}",
            unusable.available, unusable.status, unusable.timestamp
        );
        assert_eq!(Snapshot::of(ORIGINAL, unusable), None, "{shown}");
    }
}
