use crate::io::{inb, outb};

const INDEX: u16 = 0x70;
const DATA: u16 = 0x71;
const STATUS_A: u8 = 0x0A;
const STATUS_B: u8 = 0x0B;
const STATUS_D: u8 = 0x0D;
const UPDATE_IN_PROGRESS: u8 = 0x80;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Snapshot {
    second: u8,
    minute: u8,
    hour: u8,
    day: u8,
    month: u8,
    year: u8,
    mode: u8,
}

// Keep CMOS register selection and the corresponding read together.
fn register(index: u8) -> u8 {
    static LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    let _guard = crate::smp::lock(&LOCK);
    unsafe {
        outb(INDEX, index);
        inb(DATA)
    }
}

fn snapshot() -> Option<Snapshot> {
    if register(STATUS_A) & UPDATE_IN_PROGRESS != 0 || register(STATUS_D) & 0x80 == 0 {
        return None;
    }
    let reading = Snapshot {
        second: register(0),
        minute: register(2),
        hour: register(4),
        day: register(7),
        month: register(8),
        year: register(9),
        mode: register(STATUS_B),
    };
    (register(STATUS_A) & UPDATE_IN_PROGRESS == 0).then_some(reading)
}

pub(crate) fn unix_seconds() -> Option<u64> {
    date_time().map(DateTime::unix_seconds)
}

pub(crate) struct DateTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

pub(crate) fn date_time() -> Option<DateTime> {
    let mut previous = None;
    for _ in 0..4096 {
        let current = snapshot();
        if current.is_some() && current == previous {
            return current?.date_time();
        }
        previous = current;
    }
    None
}

impl Snapshot {
    fn date_time(self) -> Option<DateTime> {
        let binary = self.mode & 4 != 0;
        let convert = |value: u8| {
            if binary {
                Some(u64::from(value))
            } else {
                let (high, low) = (value >> 4, value & 15);
                (high <= 9 && low <= 9).then(|| u64::from(high * 10 + low))
            }
        };
        let second = convert(self.second)?;
        let minute = convert(self.minute)?;
        let mut hour = convert(self.hour & 0x7f)?;
        let day = convert(self.day)?;
        let month = convert(self.month)?;
        let year = convert(self.year)?;
        if self.mode & 2 == 0 {
            if !(1..=12).contains(&hour) {
                return None;
            }
            hour = hour % 12 + if self.hour & 0x80 != 0 { 12 } else { 0 };
        } else if self.hour & 0x80 != 0 {
            return None;
        }
        if second >= 60 || minute >= 60 || hour >= 24 || year >= 100 || !(1..=12).contains(&month) {
            return None;
        }
        let year = 2000 + year;
        if !(1..=month_lengths(year)[month as usize - 1]).contains(&day) {
            return None;
        }
        Some(DateTime {
            year: year as u16,
            month: month as u16,
            day: day as u16,
            hour: hour as u16,
            minute: minute as u16,
            second: second as u16,
        })
    }
}

impl DateTime {
    fn unix_seconds(self) -> u64 {
        let year = u64::from(self.year);
        let years: u64 = (1970..year).map(|year| 365 + u64::from(leap(year))).sum();
        let months = month_lengths(year);
        let days =
            years + months[..usize::from(self.month) - 1].iter().sum::<u64>() + u64::from(self.day)
                - 1;
        days * 86_400
            + u64::from(self.hour) * 3600
            + u64::from(self.minute) * 60
            + u64::from(self.second)
    }
}

fn month_lengths(year: u64) -> [u64; 12] {
    [
        31,
        28 + u64::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ]
}

fn leap(year: u64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}
