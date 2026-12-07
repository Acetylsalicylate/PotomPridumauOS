#![no_std]

use core::arch::asm;
use core::fmt::{self, Write};

const MAX_WRITE: usize = 4096;

unsafe extern "Rust" {
    fn user_main() -> i32;
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    exit(unsafe { user_main() })
}

fn syscall(number: u64, argument: u64, length: u64) -> i64 {
    let result: i64;
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") number => result,
            in("rdi") argument,
            in("rsi") length,
        );
    }
    result
}

/// Write up to 4096 bytes to the system console over serial.
pub fn write(bytes: &[u8]) -> Result<usize, i64> {
    let result = syscall(0, bytes.as_ptr().addr() as u64, bytes.len() as u64);
    if result < 0 {
        Err(result)
    } else {
        Ok(result as usize)
    }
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

pub fn exit(status: i32) -> ! {
    syscall(1, u64::from(status as u32), 0);
    unsafe { asm!("ud2", options(noreturn)) }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    exit(101)
}
