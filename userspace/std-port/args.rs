use core::ptr;
use core::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};

use crate::ffi::{CStr, OsString};
use crate::slice;

pub use super::common::Args;

static ARGC: AtomicUsize = AtomicUsize::new(0);
static ARGV: AtomicPtr<*const u8> = AtomicPtr::new(ptr::null_mut());

/// The kernel supplies a read-only argv valid for the life of the program.
pub(crate) unsafe fn init(argc: isize, argv: *const *const u8) {
    ARGV.store(argv.cast_mut(), Ordering::Relaxed);
    ARGC.store(argc.max(0) as usize, Ordering::Release);
}

pub fn args() -> Args {
    let argc = ARGC.load(Ordering::Acquire);
    if argc == 0 {
        return Args::new(Vec::new());
    }
    let pointers = unsafe { slice::from_raw_parts(ARGV.load(Ordering::Relaxed), argc) };
    let args = pointers
        .iter()
        .map(|&pointer| {
            let argument = unsafe { CStr::from_ptr(pointer.cast()) };
            // OsString uses arbitrary bytes on this target.
            unsafe { OsString::from_encoded_bytes_unchecked(argument.to_bytes().to_vec()) }
        })
        .collect();
    Args::new(args)
}
