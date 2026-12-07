#![no_std]
#![allow(non_snake_case)]

extern crate alloc;

mod debug;
pub mod heap;
mod idt;
mod init;
mod io;
mod is_ok;
mod kernel;
mod keyboard;
pub mod mem;
mod multiboot2;
mod pic;
mod rtc;
pub mod scheduler;
mod serial;
mod smp;
mod timer;
mod userspace;
mod vga;
pub mod vm;
