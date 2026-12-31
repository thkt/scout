use std::borrow::Cow;
use std::error::Error;
use std::fmt::Display;
use std::io;
use std::iter::successors;

use crate::envelope::ErrorCode;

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

impl ErrorCode {
    pub(crate) fn with_hint(self, hint: impl Into<Cow<'static, str>>) -> Classification {
        Classification {
            next_step: Some(hint.into()),
            ..self.into()
        }
    }
}

impl Classification {
    pub(crate) fn rate_limited(retry_after: Option<u64>) -> Self {
        Self {
            retry_after,
            ..Self::transient_retry()
        }
    }

    pub(crate) fn transient_retry() -> Self {
        ErrorCode::TempFailure.with_hint("Retry after a short delay")
    }

    pub(crate) fn timeout_retry() -> Self {
        ErrorCode::Timeout.with_hint("Retry after a longer delay")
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
        if e.proxy_url().is_some() {
            return ErrorCode::TempFailure.with_hint("Check your proxy settings and connectivity");
        }
        if e.is_connect()
            || (e.is_decode()
                && successors(e.source(), |&cause| cause.source())
                    .any(<dyn Error>::is::<io::Error>))
        {
            return ErrorCode::TempFailure.with_hint(HINT_CHECK_NETWORK);
        }
        Self::from(ErrorCode::Unknown)
    }
}
