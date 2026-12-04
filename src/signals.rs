use crate::envelope::ErrorCode;

#[derive(Debug, Clone, Copy)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub(crate) enum InterruptSignal {
    Sigint,
    #[cfg(unix)]
    Sigterm,
}

impl InterruptSignal {
    pub(crate) fn diagnostic(self) -> (&'static str, ErrorCode) {
        match self {
            Self::Sigint => ("SIGINT", ErrorCode::InterruptedSigint),
            #[cfg(unix)]
            Self::Sigterm => ("SIGTERM", ErrorCode::InterruptedSigterm),
        }
    }
}

pub(crate) async fn wait_for_signal() -> InterruptSignal {
    use tokio::signal::ctrl_c;

    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                return tokio::select! {
                    _ = ctrl_c() => InterruptSignal::Sigint,
                    _ = term.recv() => InterruptSignal::Sigterm,
                };
            }
            Err(e) => {
                tracing::warn!(error = %e, "failed to install SIGTERM handler; listening for SIGINT only")
            }
        }
    }
    let _ = ctrl_c().await;
    InterruptSignal::Sigint
}
