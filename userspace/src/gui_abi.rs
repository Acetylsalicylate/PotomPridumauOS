// DISPLAY_INFO returns width and height in the low and high 32 bits.
pub const DISPLAY_INFO: u64 = 31;
// DISPLAY_BLIT takes packed (x, y), packed (width, height), source, pixel count.
pub const DISPLAY_BLIT: u64 = 32;
// INPUT_POLL takes an Event pointer and size, returning 0 if the queue is empty.
pub const INPUT_POLL: u64 = 33;
// A client allocates shared pages; its compositor looks up the read-only alias.
pub const SHARED_CREATE: u64 = 45;
pub const SHARED_LOOKUP: u64 = 46;
pub const MAX_BLIT_PIXELS: usize = 32 * 1024;

pub const KEY: u32 = 1;
pub const POINTER: u32 = 2;
pub const KEY_EXTENDED: u32 = 1 << 8;

#[derive(Clone, Copy)]
#[repr(C)]
pub struct Event {
    pub kind: u32,
    // Scan code for KEY, button mask for POINTER.
    pub code: u32,
    // Pressed state for KEY, wheel steps for POINTER.
    pub value: i32,
    // Unicode scalar value or 0 for KEY, X delta for POINTER.
    pub x: i32,
    pub y: i32,
}

pub const fn pair(low: u32, high: u32) -> u64 {
    low as u64 | ((high as u64) << 32)
}

pub const fn unpair(value: u64) -> (u32, u32) {
    (value as u32, (value >> 32) as u32)
}
