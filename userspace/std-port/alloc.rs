use crate::sys::pal::heap;
use core::alloc::Layout;

pub unsafe fn alloc(layout: Layout) -> *mut u8 {
    unsafe { heap::alloc(layout) }
}

pub unsafe fn dealloc(pointer: *mut u8, layout: Layout) {
    unsafe { heap::dealloc(pointer, layout) }
}

pub unsafe fn realloc(pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
    unsafe { super::realloc_fallback(pointer, layout, size) }
}

pub unsafe fn alloc_zeroed(layout: Layout) -> *mut u8 {
    let pointer = unsafe { alloc(layout) };
    if !pointer.is_null() {
        unsafe { pointer.write_bytes(0, layout.size()) };
    }
    pointer
}
