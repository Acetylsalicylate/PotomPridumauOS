#![no_std]

use core::arch::asm;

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

pub fn exit(status: i32) -> ! {
    syscall(1, u64::from(status as u32), 0);
    unsafe { asm!("ud2", options(noreturn)) }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    exit(101)
}
