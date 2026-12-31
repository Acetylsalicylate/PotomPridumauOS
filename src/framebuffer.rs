use crate::errno::Errno;
use core::slice;

use crate::gui_abi::{self as abi, MAX_BLIT_PIXELS};
use crate::multiboot2::TagHeader;
use crate::vm::{self, PAGE_SIZE, VirtualMemoryError};

const VIRTUAL_BASE: u64 = 0xffff_a200_0000_0000;
const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) struct Mode {
    pub physical: u64,
    pitch: u32,
    width: u32,
    height: u32,
    bytes_per_pixel: u8,
    shifts: [u8; 3],
}

impl Mode {
    pub fn from_tag(tag: &TagHeader) -> Option<Self> {
        if tag.typ != 8 || tag.size < 38 {
            return None;
        }
        // The Multiboot iterator has checked this tag's extent.
        let bytes = unsafe { slice::from_raw_parts(core::ptr::from_ref(tag).cast::<u8>(), 38) };
        let read_u32 = |offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
        let physical = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
        let pitch = read_u32(16);
        let width = read_u32(20);
        let height = read_u32(24);
        let bpp = bytes[28];
        let shifts = [bytes[32], bytes[34], bytes[36]];
        if bytes[29] != 1
            || !matches!(bpp, 24 | 32)
            || [bytes[33], bytes[35], bytes[37]] != [8; 3]
            || shifts
                .iter()
                .any(|&shift| shift % 8 != 0 || shift > bpp - 8)
            || shifts[0] == shifts[1]
            || shifts[0] == shifts[2]
            || shifts[1] == shifts[2]
            || !(1..=4096).contains(&width)
            || !(1..=4096).contains(&height)
            || pitch < width * u32::from(bpp / 8)
            || physical < 0x10_0000
        {
            return None;
        }
        let mode = Self {
            physical,
            pitch,
            width,
            height,
            bytes_per_pixel: bpp / 8,
            shifts,
        };
        if mode.byte_len() > MAX_BYTES {
            return None;
        }
        physical.checked_add(mode.byte_len())?;
        Some(mode)
    }

    pub fn byte_len(self) -> u64 {
        u64::from(self.pitch) * u64::from(self.height)
    }
}

#[derive(Clone, Copy)]
struct Framebuffer {
    mode: Mode,
    address: u64,
}

// Initialized once on the BSP before interrupts and userspace start.
static mut DISPLAY: Option<Framebuffer> = None;

pub(crate) fn initialize(mode: Mode) -> Result<(), VirtualMemoryError> {
    let page_mask = PAGE_SIZE as u64 - 1;
    let physical_page = mode.physical & !page_mask;
    let offset = mode.physical - physical_page;
    let bytes = offset + mode.byte_len();
    for index in 0..bytes.div_ceil(PAGE_SIZE as u64) {
        let step = index * PAGE_SIZE as u64;
        if let Err(error) = vm::map_mmio_page(VIRTUAL_BASE + step, physical_page + step) {
            for rollback in 0..index {
                vm::unmap_page(VIRTUAL_BASE + rollback * PAGE_SIZE as u64)
                    .expect("rollback of framebuffer mapping");
            }
            return Err(error);
        }
    }
    unsafe {
        DISPLAY = Some(Framebuffer {
            mode,
            address: VIRTUAL_BASE + offset,
        })
    };
    crate::debug::log(
        crate::debug::Level::Info,
        format_args!(
            "framebuffer: {}x{} RGB{}",
            mode.width,
            mode.height,
            mode.bytes_per_pixel * 8
        ),
    );
    Ok(())
}

pub(crate) fn available() -> bool {
    let display = unsafe { DISPLAY };
    display.is_some()
}

pub(crate) fn info() -> i64 {
    match unsafe { DISPLAY } {
        Some(display) => abi::pair(display.mode.width, display.mode.height) as i64,
        None => Errno::ENODEV.neg(),
    }
}

pub(crate) fn blit(origin: u64, size: u64, source: u64, pixels: u64) -> i64 {
    let Some(display) = (unsafe { DISPLAY }) else {
        return Errno::ENODEV.neg();
    };
    let (x, y) = abi::unpair(origin);
    let (width, height) = abi::unpair(size);
    let mode = display.mode;
    if width == 0
        || height == 0
        || x.checked_add(width).is_none_or(|end| end > mode.width)
        || y.checked_add(height).is_none_or(|end| end > mode.height)
        || u64::from(width) * u64::from(height) != pixels
        || pixels > MAX_BLIT_PIXELS as u64
    {
        return Errno::EINVAL.neg();
    }
    let bytes = pixels * 4;
    if !vm::user_buffer(source, bytes, false) {
        return Errno::EFAULT.neg();
    }

    let source = unsafe { slice::from_raw_parts(source as *const u8, bytes as usize) };
    let stride = u64::from(mode.bytes_per_pixel);
    let [red, green, blue] = mode.shifts.map(u32::from);
    for (row, source_row) in source.chunks_exact(width as usize * 4).enumerate() {
        let address = display.address
            + (u64::from(y) + row as u64) * u64::from(mode.pitch)
            + u64::from(x) * stride;
        for (column, pixel) in source_row.chunks_exact(4).enumerate() {
            let color = (u32::from(pixel[2]) << red)
                | (u32::from(pixel[1]) << green)
                | (u32::from(pixel[0]) << blue);
            let destination = address + column as u64 * stride;
            unsafe {
                if stride == 4 && destination.is_multiple_of(4) {
                    (destination as *mut u32).write_volatile(color);
                } else {
                    for (offset, byte) in color.to_le_bytes()[..stride as usize].iter().enumerate()
                    {
                        ((destination + offset as u64) as *mut u8).write_volatile(*byte);
                    }
                }
            }
        }
    }
    0
}
