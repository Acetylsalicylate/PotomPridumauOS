use crate::io::{inb, io_wait, outb};

const PIC1_CMD: u16 = 0x20;
const PIC1_DATA: u16 = 0x21;
const PIC2_CMD: u16 = 0xA0;
const PIC2_DATA: u16 = 0xA1;

pub unsafe fn remap() {
    unsafe {
        outb(PIC1_CMD, 0x11);
        io_wait();
        outb(PIC2_CMD, 0x11);
        io_wait();
        outb(PIC1_DATA, 0x20);
        io_wait();
        outb(PIC2_DATA, 0x28);
        io_wait();
        outb(PIC1_DATA, 0x04);
        io_wait();
        outb(PIC2_DATA, 0x02);
        io_wait();
        outb(PIC1_DATA, 0x01);
        io_wait();
        outb(PIC2_DATA, 0x01);
        io_wait();
        // Unmask IRQ0 (PIT timer) and IRQ1 (keyboard); mask other master IRQs.
        outb(PIC1_DATA, 0xFC);
        outb(PIC2_DATA, 0xFF);
    }
}

pub unsafe fn eoi(irq: u8) {
    unsafe {
        if irq >= 8 {
            outb(PIC2_CMD, 0x20);
        }
        outb(PIC1_CMD, 0x20);
    }
}

/// Enable IRQ12 on the slave PIC and the master's IRQ2 cascade.
pub unsafe fn unmask_mouse() {
    unsafe {
        outb(PIC2_DATA, inb(PIC2_DATA) & !(1 << 4));
        outb(PIC1_DATA, inb(PIC1_DATA) & !(1 << 2));
    }
}

/// Stop IRQ0 once the LAPIC timer has delivered interrupts on every CPU.
/// Called on the BSP after the PS/2 masks have been configured.
pub(crate) fn mask_timer() {
    unsafe { outb(PIC1_DATA, inb(PIC1_DATA) | 1) };
}
