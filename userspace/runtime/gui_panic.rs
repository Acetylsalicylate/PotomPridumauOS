#![no_std]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unsafe extern "C" {
        fn potom_exit(status: i32) -> !;
    }
    unsafe { potom_exit(134) }
}
