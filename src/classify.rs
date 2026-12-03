use std::borrow::Cow;
use std::error::Error;
use std::fmt::Display;
use std::io;
use std::iter::successors;

use crate::envelope::ErrorCode;

const HINT_RETRY_DELAY: &str = "Retry after a short delay";
const HINT_CHECK_NETWORK: &str = "Check your network connection";

pub(crate) trait Classify: Display {
    fn classify(&self) -> Classification;
}

pub(crate) struct Classification {
    pub(crate) kind: ErrorCode,
    pub(crate) next_step: Option<Cow<'static, str>>,
    pub(crate) retry_after: Option<u64>,
}

impl From<ErrorCode> for Classification {
    fn from(kind: ErrorCode) -> Self {
        Self {
            kind,
            next_step: None,
            retry_after: None,
        }
    }
}

impl Classification {
    pub(crate) fn with_hint(mut self, hint: impl Into<Cow<'static, str>>) -> Self {
        self.next_step = Some(hint.into());
        self
    }

    pub(crate) fn with_retry_after(mut self, seconds: Option<u64>) -> Self {
        self.retry_after = seconds;
        self
    }

    pub(crate) fn transient_retry() -> Self {
        Self::from(ErrorCode::TempFailure).with_hint(HINT_RETRY_DELAY)
    }

    fn transient_network() -> Self {
        Self::from(ErrorCode::TempFailure).with_hint(HINT_CHECK_NETWORK)
    }

    pub(crate) fn timeout_retry() -> Self {
        Self::from(ErrorCode::Timeout).with_hint(HINT_RETRY_DELAY)
    }

    pub(crate) fn from_http_status(status: u16) -> Self {
        match status {
            500..=599 | 408 | 429 => Self::transient_retry(),
            404 => Self::from(ErrorCode::NotFound),
            401 | 403 => Self::from(ErrorCode::UsageError),
            400..=499 => Self::from(ErrorCode::DataError),
            _ => Self::from(ErrorCode::Unknown),
        }
    }

    pub(crate) fn from_reqwest(e: &reqwest::Error) -> Self {
        if e.is_timeout() {
            return Self::timeout_retry();
        }
        if e.is_connect()
            || (e.is_decode()
                && successors(e.source(), |&cause| cause.source())
                    .any(<dyn Error>::is::<io::Error>))
        {
            return Self::transient_network();
        }
        Self::from(ErrorCode::Unknown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_status_maps_to_error_code_and_non_error_statuses_stay_unknown() {
        for (status, expected) in [
            (100, ErrorCode::Unknown),
            (200, ErrorCode::Unknown),
            (302, ErrorCode::Unknown),
            (400, ErrorCode::DataError),
            (401, ErrorCode::UsageError),
            (403, ErrorCode::UsageError),
            (404, ErrorCode::NotFound),
            (408, ErrorCode::TempFailure),
            (429, ErrorCode::TempFailure),
            (499, ErrorCode::DataError),
            (500, ErrorCode::TempFailure),
            (599, ErrorCode::TempFailure),
        ] {
            assert_eq!(
                Classification::from_http_status(status).kind,
                expected,
                "{status}"
            );
        }
    }
}
