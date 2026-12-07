#![no_std]
#![no_main]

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

    let image = "ELF";
    if println!("Hello from userspace ({image})").is_err() {
        return 1;
    }
    let errno = -invalid_write;
    i32::from(println!("Invalid buffer errno: {errno} ({errno:#x})").is_err())
}
