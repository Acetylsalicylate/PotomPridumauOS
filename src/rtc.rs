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

// RTC is accessed only by the BSP's wall-clock syscall, with interrupts disabled.
fn register(index: u8) -> u8 {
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
    let mut previous = None;
    for _ in 0..4096 {
        let current = snapshot();
        if current.is_some() && current == previous {
            return current?.unix_seconds();
        }
        previous = current;
    }
    None
}

impl Snapshot {
    fn unix_seconds(self) -> Option<u64> {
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
        let months = [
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
        ];
        let month = month as usize - 1;
        if !(1..=months[month]).contains(&day) {
            return None;
        }
        let years: u64 = (1970..year).map(|year| 365 + u64::from(leap(year))).sum();
        let days = years + months[..month].iter().sum::<u64>() + day - 1;
        Some(days * 86_400 + hour * 3600 + minute * 60 + second)
    }
}

fn leap(year: u64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}
