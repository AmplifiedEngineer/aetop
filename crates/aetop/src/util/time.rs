// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The wall clock as plain numbers.

use std::time::{SystemTime, UNIX_EPOCH};

const SECS_PER_DAY: i64 = 86_400;

/// Whole seconds since the unix epoch. A clock set before 1970 reads as 0.
pub fn now_secs() -> i64 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    i64::try_from(secs).unwrap_or(i64::MAX)
}

/// Where the program reads the time, so a test can move it by hand.
pub trait Clock: Send + Sync {
    fn now_secs(&self) -> i64;
}

/// The clock the collector and its threads read the time through.
#[derive(Clone)]
pub enum SharedClock {
    Wall,
    /// Seconds since the instant given, which no clock change moves. It
    /// measures how long something has lasted, not what time it is.
    Monotonic(std::time::Instant),
    #[cfg(test)]
    Fixed(i64),
    #[cfg(test)]
    Fake(std::sync::Arc<FakeClock>),
}

impl SharedClock {
    pub fn monotonic() -> Self {
        Self::Monotonic(std::time::Instant::now())
    }
}

impl Clock for SharedClock {
    fn now_secs(&self) -> i64 {
        match self {
            Self::Wall => now_secs(),
            Self::Monotonic(since) => i64::try_from(since.elapsed().as_secs()).unwrap_or(i64::MAX),
            #[cfg(test)]
            Self::Fixed(secs) => *secs,
            #[cfg(test)]
            Self::Fake(clock) => clock.now_secs(),
        }
    }
}

#[cfg(test)]
impl From<std::sync::Arc<FakeClock>> for SharedClock {
    fn from(clock: std::sync::Arc<FakeClock>) -> Self {
        Self::Fake(clock)
    }
}

/// A clock a test sets and moves by hand.
#[cfg(test)]
pub struct FakeClock(std::sync::atomic::AtomicI64);

#[cfg(test)]
impl FakeClock {
    pub(crate) fn at(secs: i64) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self(std::sync::atomic::AtomicI64::new(secs)))
    }

    pub(crate) fn advance(&self, secs: i64) {
        self.0.fetch_add(secs, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(test)]
impl Clock for FakeClock {
    fn now_secs(&self) -> i64 {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// A clock that never moves, for a test that only needs some timestamp.
#[cfg(test)]
pub(crate) fn fixed(secs: i64) -> SharedClock {
    SharedClock::Fixed(secs)
}

/// `secs` since the unix epoch as `YYYY-MM-DDTHH:MM:SSZ` (UTC), for logs a
/// person reads. A negative value reads as the epoch.
pub fn iso_utc(secs: i64) -> String {
    let secs = secs.max(0);
    let (days, rem) = (secs / SECS_PER_DAY, secs % SECS_PER_DAY);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_is_after_2020() {
        assert!(now_secs() > 1_577_836_800);
    }

    #[test]
    fn iso_utc_formats_known_instants() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(-5), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(iso_utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso_utc(1_788_252_682), "2026-09-01T08:51:22Z");
        assert_eq!(iso_utc(1_791_676_800), "2026-10-11T00:00:00Z");
    }
}
