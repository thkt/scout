use std::fmt;

/// Interrupt signal observed by `wait_for_signal`. Maps to a POSIX exit
/// convention so shell pipeline callers can distinguish user-initiated
/// interruption from internal errors.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub(crate) enum InterruptSignal {
    Sigint,
    #[cfg(unix)]
    Sigterm,
}

impl fmt::Display for InterruptSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Sigint => "SIGINT",
            #[cfg(unix)]
            Self::Sigterm => "SIGTERM",
        })
    }
}

/// Wait until a process-terminating signal arrives.
///
/// On Unix: races SIGINT and SIGTERM. The first to fire wins.
/// On non-Unix: only SIGINT (via `ctrl_c()`).
///
/// If installing the SIGTERM handler fails, falls back to SIGINT-only and warns.
/// That path provides no structured SIGTERM exit or Drop-based browser cleanup
/// guarantee.
pub(crate) async fn wait_for_signal() -> InterruptSignal {
    use tokio::signal::ctrl_c;

    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = match signal(SignalKind::terminate()) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "failed to install SIGTERM handler; listening for SIGINT only");
                let _ = ctrl_c().await;
                return InterruptSignal::Sigint;
            }
        };
        tokio::select! {
            _ = ctrl_c() => InterruptSignal::Sigint,
            _ = term.recv() => InterruptSignal::Sigterm,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = ctrl_c().await;
        InterruptSignal::Sigint
    }
}
