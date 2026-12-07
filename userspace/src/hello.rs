#![no_std]
#![no_main]

extern crate alloc;

use alloc::{format, vec, vec::Vec};
use potom_runtime::println;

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

    // Reading COM1 must never write into an executable, read-only user page.
    let readonly_read: i64;
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") 3u64 => readonly_read,
            in("rdi") user_main as *const () as u64,
            in("rsi") 1u64,
        );
    }
    if readonly_read != -14 {
        return 1;
    }

    let mut numbers = vec![11, 12];
    numbers.extend(13..=14);
    let Some(errno) = numbers.pop() else { return 1 };
    let description = format!("Invalid buffer errno: {errno} ({errno:#x})");
    drop(numbers);

    let mut exhausted = Vec::<u8>::new();
    if exhausted.try_reserve_exact(1024 * 1024).is_ok() {
        return 1;
    }

    let image = "ELF";
    if println!("Hello from userspace ({image})").is_err() {
        return 1;
    }
    i32::from(println!("{description}").is_err())
}
