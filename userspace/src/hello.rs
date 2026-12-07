#![no_std]
#![no_main]

use potom_runtime::write;

#[unsafe(no_mangle)]
pub extern "Rust" fn user_main() -> i32 {
    // An address immediately past the private user window must be rejected.
    let invalid_write: i64;
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") 0u64 => invalid_write,
            in("rdi") 0x8000200000u64,
            in("rsi") 1u64,
        );
    }
    if invalid_write != -14 {
        return 1;
    }

    let message = b"Hello from userspace (ELF)\n";
    i32::from(write(message) != Ok(message.len()))
}
