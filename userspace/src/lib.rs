#![no_std]

use core::alloc::{GlobalAlloc, Layout};

mod abi;
mod heap;

pub use abi::{exit, write};

struct UserAllocator;

unsafe impl GlobalAlloc for UserAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { heap::alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { heap::dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: UserAllocator = UserAllocator;
use core::fmt::{self, Write};

const MAX_WRITE: usize = 4096;

unsafe extern "Rust" {
    fn user_main() -> i32;
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    exit(unsafe { user_main() })
}

struct Console;

impl Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let mut remaining = text.as_bytes();
        while !remaining.is_empty() {
            let chunk = &remaining[..remaining.len().min(MAX_WRITE)];
            let written = write(chunk).map_err(|_| fmt::Error)?;
            if written == 0 || written > chunk.len() {
                return Err(fmt::Error);
            }
            remaining = &remaining[written..];
        }
        Ok(())
    }
}

/// Write formatted arguments to the system console without allocating.
pub fn write_fmt(arguments: fmt::Arguments<'_>) -> fmt::Result {
    Console.write_fmt(arguments)
}

/// Write to the system console, returning a formatting result.
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {
        $crate::write_fmt(::core::format_args!($($arg)*))
    };
}

/// Write to the system console followed by a newline.
#[macro_export]
macro_rules! println {
    () => {
        $crate::print!("\n")
    };
    ($($arg:tt)*) => {
        $crate::print!("{}\n", ::core::format_args!($($arg)*))
    };
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    exit(101)
}
