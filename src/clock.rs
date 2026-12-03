use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy)]
pub(crate) enum Clock {
    System,
    #[cfg(test)]
    Fixed(u64),
}

pub(crate) fn epoch_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or_default(|d| d.as_secs())
}

impl Clock {
    pub(crate) fn seconds_until(self, timestamp: u64) -> u64 {
        let now = match self {
            Self::System => epoch_seconds(SystemTime::now()),
            #[cfg(test)]
            Self::Fixed(secs) => secs,
        };
        timestamp.saturating_sub(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JAN_1_2020_UNIX_SECS: u64 = 1_577_836_800;

    #[test]
    fn system_clock_returns_post_2020_epoch_seconds() {
        assert_eq!(Clock::System.seconds_until(JAN_1_2020_UNIX_SECS + 1), 0);
    }
}
