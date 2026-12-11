//! USB HID boot keyboards and relative boot mice.
use alloc::vec::Vec;
use core::arch::asm;

use super::xhci::{Endpoint, Error};
use crate::{input, keyboard};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Keyboard,
    Mouse,
}

pub(super) struct Layout {
    pub interface: u8,
    pub kind: Kind,
    pub endpoint: Endpoint,
    pub interval: u8,
}

pub(super) fn interfaces(
    config: &[u8],
    frame_interval: bool,
    superspeed: bool,
) -> Result<Vec<Layout>, Error> {
    let mut layouts = Vec::<Layout>::new();
    let mut interface = None;
    let mut descriptors = config;
    while let Some(&length) = descriptors.first() {
        let length = usize::from(length);
        if length < 2 || length > descriptors.len() {
            return Err(Error::Descriptor);
        }
        let (descriptor, rest) = descriptors.split_at(length);
        descriptors = rest;
        match descriptor[1] {
            4 if length >= 9 => {
                interface = match &descriptor[3..8] {
                    [0, _, 3, 1, 1] => Some((descriptor[2], Kind::Keyboard)),
                    [0, _, 3, 1, 2] => Some((descriptor[2], Kind::Mouse)),
                    _ => None,
                };
            }
            4 => return Err(Error::Descriptor),
            5 if interface.is_some() && length < 7 => return Err(Error::Descriptor),
            5 if interface.is_some() && descriptor[2] & 0x80 != 0 && descriptor[3] & 3 == 3 => {
                let (number, kind) = interface.take().unwrap();
                let address = descriptor[2];
                let packet = u16::from_le_bytes([descriptor[4], descriptor[5]]);
                let interval = descriptor[6];
                let minimum = match kind {
                    Kind::Keyboard => 8,
                    Kind::Mouse => 3,
                };
                if address & 0x70 != 0
                    || address & 0xf == 0
                    || !(minimum..=if frame_interval { 64 } else { 1024 }).contains(&packet)
                    || interval == 0
                    || !frame_interval && interval > 16
                {
                    return Err(Error::Descriptor);
                }
                if superspeed
                    && (descriptors.len() < 6
                        || descriptors[..4] != [6, 0x30, 0, 0]
                        || u16::from_le_bytes([descriptors[4], descriptors[5]]) != packet)
                {
                    return Err(Error::Descriptor);
                }
                let interval = if frame_interval {
                    interval.ilog2() as u8 + 3
                } else {
                    interval - 1
                };
                layouts.try_reserve(1).map_err(|_| Error::Allocation)?;
                layouts.push(Layout {
                    interface: number,
                    kind,
                    endpoint: Endpoint {
                        address,
                        packet,
                        burst: 0,
                    },
                    interval,
                });
            }
            _ => {}
        }
    }
    Ok(layouts)
}

pub(super) enum Report {
    Keyboard([u8; 8]),
    Mouse(u8),
}

impl Report {
    pub fn new(kind: Kind) -> Self {
        match kind {
            Kind::Keyboard => Self::Keyboard([0; 8]),
            Kind::Mouse => Self::Mouse(0),
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        // HID and the legacy PIC share keyboard state and the GUI event queue.
        let flags: u64;
        unsafe { asm!("pushfq; pop {}; cli", out(reg) flags) };
        match self {
            Self::Keyboard(previous) => {
                if let Some(report) = bytes.first_chunk::<8>() {
                    update_keyboard(previous, report);
                }
            }
            Self::Mouse(previous) => {
                if let Some(&[buttons, x, y]) = bytes.first_chunk::<3>() {
                    let buttons = buttons & 7;
                    if buttons != *previous || x != 0 || y != 0 {
                        input::usb_pointer(buttons, i32::from(x as i8), i32::from(y as i8));
                    }
                    *previous = buttons;
                }
            }
        }
        if flags & (1 << 9) != 0 {
            unsafe { asm!("sti", options(nostack)) };
        }
    }

    pub fn release(&mut self) {
        self.update(&[0; 8]);
    }
}

fn update_keyboard(previous: &mut [u8; 8], report: &[u8; 8]) {
    let rollover = report[2..].iter().any(|key| matches!(key, 1..=3));
    if !rollover {
        for (index, &key) in previous[2..].iter().enumerate() {
            if !previous[2..2 + index].contains(&key) && !report[2..].contains(&key) {
                key_event(key, false);
            }
        }
    }
    for bit in 0..8 {
        if (report[0] ^ previous[0]) & (1 << bit) != 0 {
            key_event(0xe0 + bit, report[0] & (1 << bit) != 0);
        }
    }
    previous[0] = report[0];
    if !rollover {
        for (index, &key) in report[2..].iter().enumerate() {
            if !report[2..2 + index].contains(&key) && !previous[2..].contains(&key) {
                key_event(key, true);
            }
        }
        previous[2..].copy_from_slice(&report[2..]);
    }
}

fn key_event(usage: u8, pressed: bool) {
    // HID keyboard usages mapped to the Set 1 codes used by the input ABI.
    const KEYS: [u8; 100] = [
        0, 0, 0, 0, 0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32,
        0x31, 0x18, 0x19, 0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c, 0x02, 0x03,
        0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x1c, 0x01, 0x0e, 0x0f, 0x39, 0x0c, 0x0d,
        0x1a, 0x1b, 0x2b, 0x2b, 0x27, 0x28, 0x29, 0x33, 0x34, 0x35, 0x3a, 0x3b, 0x3c, 0x3d, 0x3e,
        0x3f, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58, 0xb7, 0x46, 0, 0xd2, 0xc7, 0xc9, 0xd3,
        0xcf, 0xd1, 0xcd, 0xcb, 0xd0, 0xc8, 0x45, 0xb5, 0x37, 0x4a, 0x4e, 0x9c, 0x4f, 0x50, 0x51,
        0x4b, 0x4c, 0x4d, 0x47, 0x48, 0x49, 0x52, 0x53,
    ];
    let code = match usage {
        0x64 => 0x56,
        0x65 => 0xdd,
        0xe0..=0xe7 => [0x1d, 0x2a, 0x38, 0xdb, 0x9d, 0x36, 0xb8, 0xdc][(usage - 0xe0) as usize],
        _ => KEYS.get(usize::from(usage)).copied().unwrap_or(0),
    };
    if code != 0 {
        keyboard::key(
            (code & 0x7f) | if pressed { 0 } else { 0x80 },
            code & 0x80 != 0,
        );
    }
}
