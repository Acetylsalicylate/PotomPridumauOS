use core::arch::asm;
use core::fmt::Write;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::debug::{self, Level};
use crate::keyboard;
use crate::nvidia::error::NvidiaError;
use crate::nvidia::set_gpu;
use crate::nvidia::tu104::probe_rtx2080_super;
use crate::pic;
use crate::scheduler;
use crate::smp;
use crate::timer::{self, DEFAULT_FREQUENCY_HZ, TimerError};
use crate::vga::{Color, ColorCode, VgaWriter};
use crate::{framebuffer, idt, input};
use crate::{init, is_ok};

#[unsafe(no_mangle)]
pub extern "C" fn kernel_main(multiboot_info_addr: usize, multiboot_magic: u32) -> ! {
    unsafe { asm!("cli", options(nomem, nostack)) };
    debug::initialize();
    crate::fpu::init_boot_cpu();
    debug::log(
        Level::Info,
        format_args!(
            "kernel entry: multiboot magic=0x{:08X}, info=0x{:X}",
            multiboot_magic, multiboot_info_addr
        ),
    );
    if !is_ok::multiboot_magic(multiboot_magic) {
        debug::log(Level::Error, format_args!("invalid Multiboot2 magic"));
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
        debug::log(
            Level::Error,
            format_args!("invalid Multiboot2 information address"),
        );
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
    let mode = match init::multiboot2_info(multiboot_info_addr, &mut vga) {
        Ok(mode) => mode,
        Err(error) => {
            debug::log(
                Level::Error,
                format_args!("memory and heap initialization failed: {:?}", error),
            );
            vga.set_color(Color::White, Color::Red);
            let _ = writeln!(vga, "ERROR: Kernel initialization failed: {:?}", error);
            halt();
        }
    };
    if let Some(mode) = mode {
        if let Err(error) = framebuffer::initialize(mode) {
            debug::log(
                Level::Warn,
                format_args!("framebuffer mapping failed: {error:?}"),
            );
        }
    }
    debug::log(Level::Info, format_args!("memory self-tests completed"));

    if !framebuffer::available() {
        vga.enable_cursor();
    }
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
    debug::log(Level::Info, format_args!("IDT loaded and PIC remapped"));
    if timer::initialize(0) != Err(TimerError::InvalidFrequency) {
        debug::log(
            Level::Error,
            format_args!("PIT accepted an invalid zero frequency"),
        );
        vga.set_color(Color::White, Color::Red);
        let _ = writeln!(vga, "ERROR: PIT rejected an invalid frequency.");
        halt();
    }
    if let Err(error) = timer::initialize(DEFAULT_FREQUENCY_HZ) {
        debug::log(
            Level::Error,
            format_args!("PIT initialization failed: {:?}", error),
        );
        vga.set_color(Color::White, Color::Red);
        let _ = writeln!(vga, "ERROR: PIT initialization failed: {:?}", error);
        halt();
    }
    if timer::initialize(DEFAULT_FREQUENCY_HZ) != Err(TimerError::AlreadyInitialized) {
        debug::log(
            Level::Error,
            format_args!("PIT accepted duplicate initialization"),
        );
        vga.set_color(Color::White, Color::Red);
        let _ = writeln!(vga, "ERROR: PIT allowed duplicate initialization.");
        halt();
    }

    let hpet = timer::initialize_clock(multiboot_info_addr);
    debug::log(
        Level::Info,
        format_args!("monotonic clock: {}", if hpet { "HPET" } else { "PIT" }),
    );

    let cpu_count = match smp::initialize(multiboot_info_addr) {
        Ok(count) => {
            debug::log(
                Level::Info,
                format_args!("SMP initialized with {} CPUs", count),
            );
            count
        }
        Err(error) => {
            debug::log(
                Level::Warn,
                format_args!(
                    "SMP setup incomplete ({:?}); continuing on available CPUs",
                    error
                ),
            );
            if let Err(register_error) = scheduler::register_cpu(0) {
                debug::log(
                    Level::Error,
                    format_args!("scheduler initialization failed: {:?}", register_error),
                );
                halt();
            }
            smp::online_count().max(1)
        }
    };

    if cpu_count > 1 {
        // Exercise remote invalidation before starting scheduled work.
        let probe = 0xffff_8000_0000_0000;
        let frame = crate::mem::allocate_frame().expect("SMP VM probe");
        crate::vm::map_page(probe, frame, crate::vm::PageFlags::KERNEL_READ_WRITE)
            .expect("map SMP probe");
        assert_eq!(crate::vm::unmap_page(probe), Ok(frame));
        crate::mem::free_frame(frame).expect("free SMP probe");
        debug::log(Level::Info, format_args!("TLB shootdown self-test passed"));
    }
    vga.set_color(Color::LightGreen, Color::Black);
    let _ = writeln!(vga, "IDT loaded. PIC remapped. Keyboard enabled.");
    let _ = writeln!(vga, "MLFQ scheduler online on {} CPU(s).", cpu_count);
    let _ = writeln!(vga, "PIT timer configured at {} Hz.", DEFAULT_FREQUENCY_HZ);
    let _ = writeln!(vga, "Caps Lock and Shift modifiers are supported.");
    let _ = writeln!(vga, "PageUp/PageDown scroll console history.");
    let _ = writeln!(vga);
    vga.set_color(Color::White, Color::Black);
    let _ = write!(vga, "> ");
    if !framebuffer::available() {
        vga.update_cursor();
    }

    let _ = writeln!(vga, "Searching for NVIDIA GPU...");

    match probe_rtx2080_super(&mut vga) {
        #[allow(unused_variables)]
        Ok(gpu) => {
            vga.set_color(Color::LightGreen, Color::Black);
            let _ = writeln!(vga, "NVIDIA GPU detected");
            set_gpu(gpu);
        }
        Err(NvidiaError::DeviceNotFound) => {
            vga.set_color(Color::Yellow, Color::Black);
            let _ = writeln!(vga, "NVIDIA GPU not found");
        }
        Err(NvidiaError::InvalidBar0) => {
            vga.set_color(Color::Yellow, Color::Black);
            let _ = writeln!(vga, "Invalid BAR0");
        }
        Err(NvidiaError::InvalidBar1) => {
            vga.set_color(Color::Yellow, Color::Black);
            let _ = writeln!(vga, "Invalid BAR1");
        }
        Err(NvidiaError::MmioMappingFailed) => {
            vga.set_color(Color::Yellow, Color::Black);
            let _ = writeln!(vga, "MMIO mapping failed");
        }
        Err(NvidiaError::DeviceNotResponding) => {
            vga.set_color(Color::Yellow, Color::Black);
            let _ = writeln!(vga, "NVIDIA GPU not responding");
        }
        Err(NvidiaError::UnsupportedChipset) => {
            vga.set_color(Color::Yellow, Color::Black);
            let _ = writeln!(vga, "Unsupported NVIDIA GPU chipset");
        }
        Err(NvidiaError::Timeout) => {
            vga.set_color(Color::Yellow, Color::Black);
            let _ = writeln!(vga, "NVIDIA GPU probe timeout");
        }
        Err(NvidiaError::InvalidRegister) => {
            vga.set_color(Color::Yellow, Color::Black);
            let _ = writeln!(vga, "Invalid NVIDIA register");
        }
    }

    unsafe { keyboard::set_vga(vga) };
    input::initialize(framebuffer::available());
    unsafe {
        asm!("sti", options(nomem, nostack));
    }

    let source = if smp::local_timer::verify() {
        pic::mask_timer();
        debug::log(
            Level::Info,
            format_args!(
                "local APIC timers verified on {cpu_count} CPUs at {} Hz",
                smp::local_timer::FREQUENCY_HZ
            ),
        );
        "APIC"
    } else {
        while timer::ticks() < 3 {
            unsafe { asm!("hlt", options(nostack)) };
        }
        debug::log(
            Level::Info,
            format_args!("PIT timer self-test passed with {} ticks", timer::ticks()),
        );
        "PIT"
    };
    if !framebuffer::available() {
        let mut timer_status =
            VgaWriter::at(24, 0, ColorCode::new(Color::LightGreen, Color::Black));
        let _ = write!(timer_status, "{source} timer self-test passed.");
    }

    check_scheduler();
    crate::usb::initialize();
    crate::userspace::boot_examples(multiboot_info_addr);
    if let Err(error) = crate::fs::unmount() {
        debug::log(
            Level::Error,
            format_args!("FAT32 final sync failed: {error}"),
        );
    }
    debug::log(
        Level::Info,
        format_args!("kernel resumed after userspace examples"),
    );

    loop {
        crate::usb::poll();
        unsafe { asm!("hlt", options(nomem, nostack, preserves_flags)) }
    }
}

static PROBE_A: AtomicU64 = AtomicU64::new(0);
static PROBE_B: AtomicU64 = AtomicU64::new(0);

fn run_probe(progress: &AtomicU64) -> ! {
    loop {
        progress.fetch_add(1, Ordering::Relaxed);
        unsafe { asm!("hlt", options(nomem, nostack, preserves_flags)) };
    }
}

fn probe_a() -> ! {
    run_probe(&PROBE_A)
}

fn probe_b() -> ! {
    run_probe(&PROBE_B)
}

fn check_scheduler() {
    let a =
        scheduler::spawn(probe_a, scheduler::CpuMask::single(0)).expect("spawn scheduler probe A");
    let b =
        scheduler::spawn(probe_b, scheduler::CpuMask::single(0)).expect("spawn scheduler probe B");
    let deadline = timer::Deadline::after_millis(1000);
    loop {
        let a_runs = PROBE_A.load(Ordering::Relaxed);
        let b_runs = PROBE_B.load(Ordering::Relaxed);
        if a_runs >= 2 && b_runs >= 2 {
            scheduler::reclaim_boot_probe(a);
            scheduler::reclaim_boot_probe(b);
            debug::log(
                Level::Info,
                format_args!("scheduler self-test passed: A={a_runs}, B={b_runs}"),
            );
            return;
        }
        assert!(
            !deadline.expired(),
            "scheduler probes did not make progress"
        );
        unsafe { asm!("hlt", options(nomem, nostack, preserves_flags)) };
    }
}

fn halt() -> ! {
    loop {
        unsafe { asm!("cli; hlt", options(nomem, nostack)) }
    }
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    unsafe { asm!("cli", options(nomem, nostack)) };
    debug::log(Level::Panic, format_args!("{}", info));
    let mut vga = VgaWriter::at(24, 0, ColorCode::new(Color::White, Color::Red));
    let _ = write!(vga, "KERNEL PANIC: {}", info);
    halt();
}
