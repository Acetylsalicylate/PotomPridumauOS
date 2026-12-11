//! Pixel output and foreground PS/2 input.
#![unstable(feature = "potompridumau_gui", issue = "none")]

use crate::io;
use crate::mem::MaybeUninit;
use crate::sys::{abi::syscall4, gui_abi as abi};

/// A framebuffer transfer can contain up to this many pixels.
pub const MAX_BLIT_PIXELS: usize = abi::MAX_BLIT_PIXELS;

/// A set-1 scan code with an E0 prefix has this bit set.
pub const KEY_EXTENDED: u16 = abi::KEY_EXTENDED as u16;

/// Dimensions of the active framebuffer in pixels.
#[derive(Debug, Clone, Copy)]
pub struct Display {
    pub width: u32,
    pub height: u32,
}

/// A translated keyboard scan code or a relative PS/2 mouse event.
#[derive(Debug, Clone, Copy)]
pub enum Event {
    Key {
        scan_code: u16,
        pressed: bool,
        text: Option<char>,
    },
    /// Coordinates are relative to the previous mouse packet, with positive Y down.
    /// Button bits 0, 1 and 2 represent left, right and middle. Positive wheel
    /// steps scroll up.
    Pointer {
        dx: i32,
        dy: i32,
        buttons: u8,
        wheel: i32,
    },
}

fn call(number: u64, a: u64, b: u64, c: u64, d: u64) -> io::Result<u64> {
    let result = syscall4(number, a, b, c, d) as i64;
    if result < 0 {
        Err(io::Error::from_raw_os_error(-result as i32))
    } else {
        Ok(result as u64)
    }
}

/// Get the framebuffer provided by the bootloader.
pub fn display() -> io::Result<Display> {
    let (width, height) = abi::unpair(call(abi::DISPLAY_INFO, 0, 0, 0, 0)?);
    Ok(Display { width, height })
}

/// Copy a rectangle of tightly packed `0x00RRGGBB` pixels onto the display.
pub fn blit(x: u32, y: u32, width: u32, height: u32, pixels: &[u32]) -> io::Result<()> {
    call(
        abi::DISPLAY_BLIT,
        abi::pair(x, y),
        abi::pair(width, height),
        pixels.as_ptr().addr() as u64,
        pixels.len() as u64,
    )?;
    Ok(())
}

/// Read the next event if one is ready.
pub fn poll_event() -> io::Result<Option<Event>> {
    let mut raw = MaybeUninit::<abi::Event>::uninit();
    if call(
        abi::INPUT_POLL,
        raw.as_mut_ptr().addr() as u64,
        size_of::<abi::Event>() as u64,
        0,
        0,
    )? == 0
    {
        return Ok(None);
    }
    let raw = unsafe { raw.assume_init() };
    let event = match raw.kind {
        abi::KEY => Event::Key {
            scan_code: raw.code as u16,
            pressed: raw.value != 0,
            text: (raw.x != 0).then(|| char::from_u32(raw.x as u32)).flatten(),
        },
        abi::POINTER => Event::Pointer {
            dx: raw.x,
            dy: raw.y,
            buttons: raw.code as u8,
            wheel: raw.value,
        },
        _ => return Err(io::Error::from_raw_os_error(5)),
    };
    Ok(Some(event))
}

/// Allocate the client's shared surface, writable only by this process.
pub fn shared_create(bytes: usize) -> io::Result<usize> {
    call(abi::SHARED_CREATE, bytes as u64, 0, 0, 0).map(|address| address as usize)
}

/// Look up the read-only surface of a child managed by the compositor.
pub fn shared_lookup(pid: u32, bytes: usize) -> io::Result<usize> {
    call(abi::SHARED_LOOKUP, u64::from(pid), bytes as u64, 0, 0).map(|address| address as usize)
}
