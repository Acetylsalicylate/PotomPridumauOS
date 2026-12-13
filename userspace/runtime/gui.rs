//! Single-threaded C bindings for the compositor and the native GUI toolkit.
#![no_std]
use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicU32, Ordering};
use potom_gui_toolkit::{
    Canvas, Rect,
    widgets::{Label, ProgressBar, Widget},
};
#[allow(dead_code)]
#[path = "../src/abi.rs"]
mod abi;
#[allow(dead_code)]
#[path = "../src/gui_abi.rs"]
mod gui;
#[allow(dead_code)]
#[path = "../src/process_abi.rs"]
mod process;
use abi::{syscall, syscall4};

struct Heap;
unsafe extern "C" {
    fn malloc(n: usize) -> *mut u8;
    fn free(p: *mut u8);
}
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > 16 {
            return core::ptr::null_mut();
        }
        unsafe { malloc(layout.size()) }
    }
    unsafe fn dealloc(&self, p: *mut u8, _: Layout) {
        unsafe { free(p) }
    }
}
#[global_allocator]
static ALLOC: Heap = Heap;
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    abi::exit(134)
}

#[repr(C)]
pub struct Buffer {
    pixels: *mut u32,
    width: u16,
    height: u16,
}
impl Buffer {
    fn canvas(&mut self) -> Canvas<'_> {
        Canvas {
            area: Rect::new(0, 0, self.width, self.height),
            pixels: unsafe {
                core::slice::from_raw_parts_mut(
                    self.pixels,
                    self.width as usize * self.height as usize,
                )
            },
        }
    }
}
#[unsafe(no_mangle)]
extern "C" fn gui_fill(buf: &mut Buffer, x: u16, y: u16, w: u16, h: u16, color: u32) {
    buf.canvas().fill(Rect::new(x, y, w, h), color)
}
#[unsafe(no_mangle)]
extern "C" fn gui_text(buf: &mut Buffer, x: u16, y: u16, ptr: *const u8, len: usize, color: u32) {
    if len == 0 {
        return;
    }
    let text =
        core::str::from_utf8(unsafe { core::slice::from_raw_parts(ptr, len) }).unwrap_or("?");
    Label {
        bounds: Rect::new(x, y, buf.width, buf.height),
        text,
        color,
        scale: 1,
    }
    .paint(&mut buf.canvas());
}
#[unsafe(no_mangle)]
extern "C" fn gui_progress(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    value: u16,
    color: u32,
) {
    ProgressBar {
        bounds: Rect::new(x, y, w, h),
        value,
        maximum: 100,
        accent: color,
    }
    .paint(&mut buf.canvas())
}
#[unsafe(no_mangle)]
extern "C" fn gui_send(p: u64, n: u64) -> i64 {
    syscall4(process::IPC_SEND, syscall(process::GETPPID, 0, 0), p, n, 0) as i64
}
#[unsafe(no_mangle)]
extern "C" fn gui_receive(out: &mut [u8; 8]) -> i64 {
    let mut bytes = [0; process::MAX_MESSAGE_BYTES];
    let mut sender = 0u32;
    let n = syscall4(
        process::IPC_RECEIVE,
        bytes.as_mut_ptr() as u64,
        bytes.len() as u64,
        &raw mut sender as u64,
        0,
    ) as i64;
    if n <= 0 {
        return n;
    }
    if sender as u64 != syscall(process::GETPPID, 0, 0) || n > 8 {
        return 0;
    }
    out.copy_from_slice(&bytes[..8]);
    n
}
#[unsafe(no_mangle)]
extern "C" fn gui_present(buf: &mut Buffer) -> i64 {
    let pixels = buf.canvas().pixels;
    let address = syscall(gui::SHARED_CREATE, ((pixels.len() + 1) * 4) as u64, 0);
    if address as i64 <= 0 {
        return address as i64;
    }
    let shared =
        unsafe { core::slice::from_raw_parts(address as *const AtomicU32, pixels.len() + 1) };
    shared[0].fetch_add(1, Ordering::SeqCst);
    for (out, pixel) in shared[1..].iter().zip(pixels) {
        out.store(*pixel, Ordering::Relaxed);
    }
    shared[0].fetch_add(1, Ordering::Release);
    gui_send([1u8].as_ptr() as u64, 1)
}
#[unsafe(no_mangle)]
extern "C" fn potom_snapshot(p: u64, len: u64) -> i64 {
    syscall(process::SNAPSHOT, p, len) as i64
}
#[unsafe(no_mangle)]
extern "C" fn potom_pci(p: u64, len: u64) -> i64 {
    syscall(process::PCI_LIST, p, len) as i64
}
#[unsafe(no_mangle)]
extern "C" fn potom_pid() -> u32 {
    syscall(process::GETPID, 0, 0) as u32
}
#[unsafe(no_mangle)]
extern "C" fn potom_spawn(path: u64, len: u64, args: u64, n: u64) -> i64 {
    syscall4(process::SPAWN, path, len, args, n) as i64
}
#[unsafe(no_mangle)]
extern "C" fn potom_reap(pid: u64) -> i64 {
    syscall(process::WAIT, pid, 0) as i64
}
#[unsafe(no_mangle)]
extern "C" fn potom_terminate(pid: u64) -> i64 {
    syscall(process::TERMINATE, pid, 0) as i64
}
