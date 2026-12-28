use core::arch::asm;
use core::fmt::Write;

use crate::debug::{self, Level};
use crate::vga::{Color, ColorCode, EmergencyWriter};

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
    static exception_stub_table: [usize; 32];
    fn keyboard_isr_stub();
    fn mouse_isr_stub();
    fn timer_isr_stub();
    fn schedule_isr_stub();
    fn tlb_isr_stub();
    fn xhci_isr_stub();
    fn default_irq_stub();
    fn default_isr_stub();
    fn user_syscall_stub();
}

pub unsafe fn init() {
    unsafe {
        for i in 0..IDT_SIZE {
            IDT.0[i].set_handler(default_isr_stub as *const () as usize);
        }
        for i in 32..48 {
            IDT.0[i].set_handler(default_irq_stub as *const () as usize);
        }

        for vector in 0..32 {
            IDT.0[vector].set_handler(exception_stub_table[vector]);
        }
        IDT.0[33].set_handler(keyboard_isr_stub as *const () as usize);
        IDT.0[44].set_handler(mouse_isr_stub as *const () as usize);
        IDT.0[32].set_handler(timer_isr_stub as *const () as usize);
        // У сброса TLB свой вектор: обработчик должен подтвердить запрос
        // и вернуться в прерванный код без переключения задачи.
        IDT.0[65].set_handler(tlb_isr_stub as *const () as usize);
        IDT.0[64].set_handler(schedule_isr_stub as *const () as usize);
        IDT.0[usize::from(crate::usb::IRQ_VECTOR)].set_handler(xhci_isr_stub as *const () as usize);

        IDT.0[0x80].set_handler(user_syscall_stub as *const () as usize);
        IDT.0[0x80].type_attr = 0xEE; // Interrupt gate callable from ring 3.

        idt_load();
    }
}

pub unsafe fn load() {
    unsafe { idt_load() };
}

#[unsafe(no_mangle)]
pub extern "C" fn exception_handler_inner(
    vector: u64,
    error_code: u64,
    instruction_pointer: u64,
    code_segment: u64,
    flags: u64,
) {
    unsafe { asm!("cli", options(nomem, nostack)) };
    let fault_address = if vector == 14 { read_cr2() } else { 0 };
    // Only non-present ring-3 data reads/writes are demand-paged.
    // Коды 4 и 6 означают чтение и запись из пользовательского режима
    // при отсутствии страницы. Нарушения прав и выборка инструкции
    // не должны приводить к автоматическому выделению страницы.
    if vector == 14 && code_segment & 3 == 3 && matches!(error_code, 4 | 6) {
        let managed = crate::user_tasks::active();
        if managed {
            crate::user_tasks::enter_kernel();
        }
        let resolved = crate::vm::user_buffer(fault_address, 1, error_code == 6);
        if managed {
            crate::user_tasks::leave_kernel();
        }
        if resolved {
            return;
        }
    }
    debug::log(
        Level::Exception,
        format_args!(
            "vector={} error=0x{:016X} rip=0x{:016X} cs=0x{:04X} rflags=0x{:016X}",
            vector, error_code, instruction_pointer, code_segment, flags
        ),
    );
    if vector == 14 {
        debug::log(
            Level::Exception,
            format_args!(
                "page fault at 0x{:016X}: present={} write={} user={} reserved={} instruction={}",
                fault_address,
                error_code & 1 != 0,
                error_code & 2 != 0,
                error_code & 4 != 0,
                error_code & 8 != 0,
                error_code & 16 != 0
            ),
        );
    }

    if code_segment & 3 == 3 {
        crate::userspace::abort();
    }

    let mut vga = EmergencyWriter::new(ColorCode::new(Color::White, Color::Red));
    let _ = writeln!(vga, "FATAL EXCEPTION #{} - SYSTEM HALTED", vector);
    let _ = writeln!(
        vga,
        "ERROR=0x{:016X} RIP=0x{:016X}",
        error_code, instruction_pointer
    );
    let _ = writeln!(vga, "CS=0x{:04X} RFLAGS=0x{:016X}", code_segment, flags);
    if vector == 14 {
        let _ = writeln!(vga, "PAGE FAULT ADDRESS=0x{:016X}", fault_address);
    }
    loop {
        unsafe {
            asm!("cli; hlt", options(nomem, nostack));
        }
    }
}

fn read_cr2() -> u64 {
    let value: u64;
    unsafe {
        asm!("mov {}, cr2", out(reg) value, options(nomem, nostack, preserves_flags));
    }
    value
}
