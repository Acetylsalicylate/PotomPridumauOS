use core::arch::asm;
use core::fmt::Write;
use core::panic::PanicInfo;

use crate::idt;
use crate::io::inb;
use crate::keyboard;
use crate::pic;
use crate::vga::{Color, ColorCode, VgaWriter};
use crate::{init, is_ok};

#[unsafe(no_mangle)]
pub extern "C" fn kernel_main(multiboot_info_addr: usize, multiboot_magic: u32) -> ! {
    if !is_ok::multiboot_magic(multiboot_magic) {
        let mut vga = VgaWriter::new();
        vga.set_color(Color::White, Color::Red);
        let _ = writeln!(
            vga,
            "ERROR: Invalid Multiboot2 magic number: 0x{:X}",
            multiboot_magic
        );
        halt();
    }

    if !is_ok::multiboot_info_addr(multiboot_info_addr) {
        let mut vga = VgaWriter::new();
        vga.set_color(Color::White, Color::Red);
        let _ = writeln!(
            vga,
            "ERROR: Invalid Multiboot2 info address: 0x{:X}",
            multiboot_info_addr
        );
        halt();
    }

    let mut vga = VgaWriter::new();
    if let Err(error) = init::multiboot2_info(multiboot_info_addr, &mut vga) {
        vga.set_color(Color::White, Color::Red);
        let _ = writeln!(vga, "ERROR: Kernel initialization failed: {:?}", error);
        halt();
    }

    vga.enable_cursor();
    vga.set_color(Color::LightGreen, Color::Black);
    let _ = writeln!(vga, "PotomPridumauOS v0.1");
    vga.set_color(Color::LightCyan, Color::Black);
    let _ = writeln!(vga, "Booted via GRUB2 Multiboot2 into 64-bit Long Mode.");
    vga.set_color(Color::Yellow, Color::Black);
    let _ = writeln!(vga, "Initializing IDT...");

    unsafe {
        pic::remap();
        idt::init();
    }

    vga.set_color(Color::LightGreen, Color::Black);
    let _ = writeln!(vga, "IDT loaded. PIC remapped. Keyboard enabled.");
    let _ = writeln!(vga, "Caps Lock and Shift modifiers are supported.");
    let _ = writeln!(vga);
    vga.set_color(Color::White, Color::Black);
    let _ = write!(vga, "> ");
    vga.update_cursor();

    unsafe { keyboard::set_vga(vga) };
    unsafe {
        while (inb(0x64) & 1) != 0 {
            let _ = inb(0x60);
        }
        asm!("sti", options(nomem, nostack));
    }

    loop {
        unsafe { asm!("hlt", options(nomem, nostack, preserves_flags)) }
    }
}

fn halt() -> ! {
    loop {
        unsafe { asm!("cli; hlt", options(nomem, nostack)) }
    }
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    let mut vga = VgaWriter::at(24, 0, ColorCode::new(Color::White, Color::Red));
    let _ = write!(vga, "KERNEL PANIC: {}", info);
    halt();
}
