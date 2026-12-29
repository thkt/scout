use super::FetchError;
use crate::classify::Classify;
use crate::envelope::ErrorCode;

#[test]
fn dns_resolution_is_temp_failure_with_dns_hint() {
    let c = FetchError::DnsResolution("dns failed".into()).classify();
    assert_eq!(c.kind, ErrorCode::TempFailure);
    assert!(
        c.next_step.as_deref().is_some_and(|h| h.contains("DNS")),
        "expected DNS hint, got: {:?}",
        c.next_step
    );
}
