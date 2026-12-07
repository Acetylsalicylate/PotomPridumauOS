use crate::time::Duration;

#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct Instant(Duration);

impl Instant {
    pub fn now() -> Self {
        Self(Duration::from_nanos(crate::sys::pal::abi::syscall(2, 0, 0)))
    }

    pub fn checked_sub_instant(&self, other: &Self) -> Option<Duration> {
        self.0.checked_sub(other.0)
    }

    pub fn checked_add_duration(&self, other: &Duration) -> Option<Self> {
        self.0.checked_add(*other).map(Self)
    }

    pub fn checked_sub_duration(&self, other: &Duration) -> Option<Self> {
        self.0.checked_sub(*other).map(Self)
    }
}

const NANOS_PER_SECOND: i128 = 1_000_000_000;

#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct SystemTime(i128);

pub const UNIX_EPOCH: SystemTime = SystemTime(0);

impl SystemTime {
    pub const MIN: Self = Self(i64::MIN as i128 * NANOS_PER_SECOND);
    pub const MAX: Self = Self(i64::MAX as i128 * NANOS_PER_SECOND + NANOS_PER_SECOND - 1);

    pub fn now() -> Self {
        let seconds = crate::sys::pal::abi::syscall(4, 0, 0) as i64;
        assert!(seconds >= 0, "RTC clock unavailable");
        Self(seconds as i128 * NANOS_PER_SECOND)
    }

    pub fn sub_time(&self, other: &Self) -> Result<Duration, Duration> {
        let delta = self.0 - other.0;
        let absolute = delta.abs();
        let duration = Duration::new(
            (absolute / NANOS_PER_SECOND) as u64,
            (absolute % NANOS_PER_SECOND) as u32,
        );
        if delta >= 0 {
            Ok(duration)
        } else {
            Err(duration)
        }
    }

    pub fn checked_add_duration(&self, other: &Duration) -> Option<Self> {
        let total = self.0 + other.as_nanos() as i128;
        (total <= Self::MAX.0).then_some(Self(total))
    }

    pub fn checked_sub_duration(&self, other: &Duration) -> Option<Self> {
        let total = self.0 - other.as_nanos() as i128;
        (total >= Self::MIN.0).then_some(Self(total))
    }
}
