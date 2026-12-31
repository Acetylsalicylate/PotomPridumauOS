#![no_std]
#![allow(non_snake_case)]

extern crate alloc;

mod ac97;
mod acpi;
mod audio;
mod ata;
#[path = "../userspace/src/audio_abi.rs"]
mod audio_abi;
mod block;
mod debug;
mod diskfs;
mod errno;
mod framebuffer;
mod fs;
mod fpu;
#[path = "../userspace/src/fs_abi.rs"]
mod fs_abi;
#[path = "../userspace/src/gui_abi.rs"]
mod gui_abi;
pub mod heap;
mod idt;
mod init;
mod input;
mod io;
mod is_ok;
mod kernel;
mod keyboard;
pub mod mem;
mod multiboot2;
pub mod pci;
mod pic;
#[path = "../userspace/src/process_abi.rs"]
mod process_abi;
mod rtc;
pub mod scheduler;
mod serial;
mod smp;
mod timer;
mod tty;
mod usb;
mod user_tasks;
mod userspace;
mod vga;
pub mod vm;
mod nvidia;