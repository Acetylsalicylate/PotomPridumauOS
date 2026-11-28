#![allow(suspicious_runtime_symbol_definitions)]

use core::ffi::{c_int, c_void};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memcpy(dest: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    let d = dest as *mut u8;
    let s = src as *const u8;
    for i in 0..n {
        unsafe { d.add(i).write_volatile(s.add(i).read_volatile()) };
    }
    dest
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memmove(dest: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    let d = dest as *mut u8;
    let s = src as *const u8;
    if (d as usize) <= (s as usize) {
        for i in 0..n {
            unsafe { d.add(i).write_volatile(s.add(i).read_volatile()) };
        }
    } else {
        for i in (0..n).rev() {
            unsafe { d.add(i).write_volatile(s.add(i).read_volatile()) };
        }
    }
    dest
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memset(s: *mut c_void, c: c_int, n: usize) -> *mut c_void {
    let dst = s as *mut u8;
    let byte = c as u8;
    for i in 0..n {
        unsafe { dst.add(i).write_volatile(byte) };
    }
    s
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memcmp(s1: *const c_void, s2: *const c_void, n: usize) -> c_int {
    let p1 = s1 as *const u8;
    let p2 = s2 as *const u8;
    for i in 0..n {
        let (a, b) = unsafe { (p1.add(i).read_volatile(), p2.add(i).read_volatile()) };
        if a != b {
            return (a as c_int) - (b as c_int);
        }
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn bcmp(s1: *const c_void, s2: *const c_void, n: usize) -> c_int {
    unsafe { memcmp(s1, s2, n) }
}
