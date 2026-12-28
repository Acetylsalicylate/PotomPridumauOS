use core::fmt::{self, Write};
use core::hint::spin_loop;

use crate::io::{inb, outb};

const COM1: u16 = 0x3F8;
const LINE_STATUS: u16 = COM1 + 5;
const RECEIVE_READY: u8 = 1;
const TRANSMIT_EMPTY: u8 = 1 << 5;
const POLL_LIMIT: usize = 100_000;

pub fn initialize() {
    unsafe {
        outb(COM1 + 1, 0x00);
        outb(COM1 + 3, 0x80);
        outb(COM1, 0x03);
        outb(COM1 + 1, 0x00);
        outb(COM1 + 3, 0x03);
        outb(COM1 + 2, 0xC7);
        outb(COM1 + 4, 0x0B);
    }
}

pub(crate) fn try_read_byte() -> Option<u8> {
    static RX: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    let _guard = crate::smp::lock(&RX);
    unsafe {
        if inb(LINE_STATUS) & RECEIVE_READY == 0 {
            return None;
        }
        Some(inb(COM1))
    }
}

pub struct SerialWriter;

impl SerialWriter {
    pub(crate) fn write_byte(&mut self, byte: u8) {
        static TX: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
        let _guard = crate::smp::lock(&TX);
        let mut ready = false;
        for _ in 0..POLL_LIMIT {
            if unsafe { inb(LINE_STATUS) } & TRANSMIT_EMPTY != 0 {
                ready = true;
                break;
            }
            spin_loop();
        }
        if ready {
            unsafe { outb(COM1, byte) };
        }
    }
}

impl Write for SerialWriter {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            if byte == b'\n' {
                self.write_byte(b'\r');
            }
            self.write_byte(byte);
        }
        Ok(())
    }
}
