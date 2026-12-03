use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy)]
pub(crate) enum Clock {
    System,
    #[cfg(test)]
    Fixed(u64),
}

impl Clock {
    pub(crate) fn now_secs(self) -> u64 {
        match self {
            Self::System => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or_default(|d| d.as_secs()),
            #[cfg(test)]
            Self::Fixed(secs) => secs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JAN_1_2020_UNIX_SECS: u64 = 1_577_836_800;

    #[test]
    fn system_clock_returns_post_2020_epoch_seconds() {
        let now = Clock::System.now_secs();
        assert!(
            now > JAN_1_2020_UNIX_SECS,
            "system clock should be after 2020-01-01, got {now}"
        );
    }
}
