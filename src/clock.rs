use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) trait Clock: Send + Sync {
    fn now_secs(&self) -> u64;
}

pub(crate) struct SystemClock;

impl Clock for SystemClock {
    fn now_secs(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or_default(|d| d.as_secs())
    }
}

#[cfg(test)]
pub(crate) struct FixedClock(pub u64);

#[cfg(test)]
impl Clock for FixedClock {
    fn now_secs(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JAN_1_2020_UNIX_SECS: u64 = 1_577_836_800;

    #[test]
    fn system_clock_returns_post_2020_epoch_seconds() {
        let c = SystemClock;
        let now = c.now_secs();
        assert!(
            now > JAN_1_2020_UNIX_SECS,
            "system clock should be after 2020-01-01, got {now}"
        );
    }
}
