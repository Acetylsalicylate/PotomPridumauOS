use core::arch::asm;

pub(crate) fn syscall(number: u64, argument: u64, length: u64) -> u64 {
    syscall4(number, argument, length, 0, 0)
}

pub(crate) fn syscall4(number: u64, a: u64, b: u64, c: u64, d: u64) -> u64 {
    let result: u64;
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") number => result,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            in("rcx") d,
        );
    }
    result
}

/// Write up to 4096 bytes to the system console over serial.
pub fn write(bytes: &[u8]) -> Result<usize, i64> {
    let result = syscall(0, bytes.as_ptr().addr() as u64, bytes.len() as u64) as i64;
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
