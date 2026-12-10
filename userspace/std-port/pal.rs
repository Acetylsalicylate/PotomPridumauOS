#![deny(unsafe_op_in_unsafe_fn)]

pub(crate) mod abi;
pub(crate) mod fs_abi;
pub(crate) mod gui_abi;
pub(crate) mod heap;
pub(crate) mod process_abi;

pub use super::unsupported::{cleanup, unsupported, unsupported_err};

unsafe extern "C" {
    fn main(argc: isize, argv: *const *const u8) -> i32;
}

#[unsafe(no_mangle)]
extern "C" fn _start(argc: isize, argv: *const *const u8) -> ! {
    abi::exit(unsafe { main(argc, argv) })
}

pub unsafe fn init(argc: isize, argv: *const *const u8, _: u8) {
    unsafe { crate::sys::args::init(argc, argv) };
}

pub fn abort_internal() -> ! {
    abi::exit(134)
}
