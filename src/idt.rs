use core::arch::asm;
use core::fmt::Write;

use crate::vga::{Color, ColorCode, VgaWriter, VGA_BUFFER, VGA_WIDTH};

#[repr(C)]
#[derive(Clone, Copy)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_high: u32,
    reserved: u32,
}

impl IdtEntry {
    const fn empty() -> Self {
        Self {
            offset_low: 0,
            selector: 0,
            ist: 0,
            type_attr: 0,
            offset_mid: 0,
            offset_high: 0,
            reserved: 0,
        }
    }

    fn set_handler(&mut self, handler: usize) {
        self.offset_low = handler as u16;
        self.offset_mid = (handler >> 16) as u16;
        self.offset_high = (handler >> 32) as u32;
        self.selector = 0x08;
        self.ist = 0;
        self.type_attr = 0x8E;
        self.reserved = 0;
    }
}

#[repr(C, packed)]
struct IdtPointer {
    limit: u16,
    base: u64,
}

const IDT_SIZE: usize = 256;

#[repr(C, align(16))]
struct IdtTable([IdtEntry; IDT_SIZE]);

static mut IDT: IdtTable = IdtTable([IdtEntry::empty(); IDT_SIZE]);

unsafe fn idt_load() {
    let ptr = IdtPointer {
        limit: (core::mem::size_of::<IdtTable>() - 1) as u16,
        base: &raw const IDT as u64,
    };
    unsafe {
        asm!("lidt [{}]", in(reg) &ptr, options(readonly, nostack, preserves_flags));
    }
}

unsafe extern "C" {
    fn isr_stub_0();
    fn isr_stub_1();
    fn isr_stub_2();
    fn isr_stub_3();
    fn isr_stub_4();
    fn isr_stub_5();
    fn isr_stub_6();
    fn isr_stub_7();
    fn isr_stub_8();
    fn isr_stub_10();
    fn isr_stub_11();
    fn isr_stub_12();
    fn isr_stub_13();
    fn isr_stub_14();
    fn keyboard_isr_stub();
    fn timer_isr_stub();
    fn default_irq_stub();
    fn default_isr_stub();
}

pub unsafe fn init() {
    unsafe {
        for i in 0..IDT_SIZE {
            IDT.0[i].set_handler(default_isr_stub as *const () as usize);
       }
        for i in 32..48 {
            IDT.0[i].set_handler(default_irq_stub as *const () as usize);
        }

        IDT.0[0].set_handler(isr_stub_0 as *const () as usize);
        IDT.0[1].set_handler(isr_stub_1 as *const () as usize);
        IDT.0[2].set_handler(isr_stub_2 as *const () as usize);
        IDT.0[3].set_handler(isr_stub_3 as *const () as usize);
        IDT.0[4].set_handler(isr_stub_4 as *const () as usize);
        IDT.0[5].set_handler(isr_stub_5 as *const () as usize);
        IDT.0[6].set_handler(isr_stub_6 as *const () as usize);
        IDT.0[7].set_handler(isr_stub_7 as *const () as usize);
        IDT.0[8].set_handler(isr_stub_8 as *const () as usize);
        IDT.0[10].set_handler(isr_stub_10 as *const () as usize);
        IDT.0[11].set_handler(isr_stub_11 as *const () as usize);
        IDT.0[12].set_handler(isr_stub_12 as *const () as usize);
        IDT.0[13].set_handler(isr_stub_13 as *const () as usize);
        IDT.0[14].set_handler(isr_stub_14 as *const () as usize);
        IDT.0[33].set_handler(keyboard_isr_stub as *const () as usize);
        IDT.0[32].set_handler(timer_isr_stub as *const () as usize);

        idt_load();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn exception_handler_inner(vector: u64) {
    let mut vga = VgaWriter::at(
        0,
        0,
        ColorCode::new(Color::White, Color::Red),
    );
    for i in 0..VGA_WIDTH {
        unsafe {
            VGA_BUFFER
                .add(i)
                .write_volatile(((Color::Red as u16) << 12) | b' ' as u16);
        }
    }
    let _ = write!(vga, " EXCEPTION #{} - SYSTEM HALTED ", vector);
    loop {
        unsafe {
            asm!("cli; hlt", options(nomem, nostack));
        }
    }
}
