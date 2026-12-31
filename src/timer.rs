use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use core::time::Duration;

use crate::io::outb;
use crate::pic;

pub const DEFAULT_FREQUENCY_HZ: u32 = 100;
const PIT_INPUT_FREQUENCY_HZ: u32 = 1_193_182;
const PIT_COMMAND_PORT: u16 = 0x43;
const PIT_CHANNEL_0_PORT: u16 = 0x40;

static INITIALIZED: AtomicBool = AtomicBool::new(false);
static TICKS: AtomicU64 = AtomicU64::new(0);
static DIVISOR: AtomicU64 = AtomicU64::new(0);
static WAITING_FROM_USERSPACE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimerError {
    AlreadyInitialized,
    InvalidFrequency,
}

/// Configure PIT channel 0 to raise IRQ0 at the requested frequency.
pub fn initialize(frequency_hz: u32) -> Result<(), TimerError> {
    if INITIALIZED.load(Ordering::Acquire) {
        return Err(TimerError::AlreadyInitialized);
    }

    if frequency_hz == 0 {
        return Err(TimerError::InvalidFrequency);
    }

    let divisor = PIT_INPUT_FREQUENCY_HZ / frequency_hz;
    if divisor == 0 || divisor > u16::MAX as u32 {
        return Err(TimerError::InvalidFrequency);
    }

    let divisor = divisor as u16;
    unsafe {
        outb(PIT_COMMAND_PORT, 0x36);
        outb(PIT_CHANNEL_0_PORT, divisor as u8);
        outb(PIT_CHANNEL_0_PORT, (divisor >> 8) as u8);
    }
    DIVISOR.store(u64::from(divisor), Ordering::Relaxed);
    INITIALIZED.store(true, Ordering::Release);
    Ok(())
}

/// Return the number of PIT interrupts processed since initialization.
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Acquire)
}

/// Monotonic time since PIT startup, at timer-tick resolution.
pub fn elapsed_nanos() -> u64 {
    let interval = u128::from(DIVISOR.load(Ordering::Relaxed));
    let nanos = u128::from(ticks()) * interval * 1_000_000_000 / u128::from(PIT_INPUT_FREQUENCY_HZ);
    u64::try_from(nanos).unwrap_or(u64::MAX)
}

/// Wait with interrupts enabled until at least `target` ticks have elapsed.
pub fn wait_until_ticks(target: u64) {
    while ticks() < target {
        unsafe {
            asm!("hlt", options(nomem, nostack, preserves_flags));
        }
    }
}

/// Wait with interrupts enabled for at least `ms` milliseconds.
pub fn wait_millis(ms: u64) {
    if ms == 0 {
        return;
    }
    let target = ticks().saturating_add(sleep_ticks(Duration::from_millis(ms)));
    wait_until_ticks(target);
}

/// Wait for an IRQ during synchronous USB I/O, including from a syscall.
pub(crate) fn wait_for_io_interrupt() {
    let flags: u64;
    unsafe { asm!("pushfq; pop {}", out(reg) flags) };
    if flags & (1 << 9) != 0 {
        unsafe { asm!("hlt", options(nomem, nostack, preserves_flags)) };
    } else {
        WAITING_FROM_USERSPACE.store(true, Ordering::Relaxed);
        unsafe { asm!("sti; hlt; cli", options(nostack)) };
        WAITING_FROM_USERSPACE.store(false, Ordering::Relaxed);
    }
}

/// Sleep on the BSP from a userspace interrupt gate, returning with IRQs disabled.
pub(crate) fn sleep_from_userspace(duration: Duration) {
    if duration.is_zero() {
        return;
    }

    let target = u128::from(sleep_ticks(duration));
    let mut elapsed = 0;
    let mut previous = ticks();
    WAITING_FROM_USERSPACE.store(true, Ordering::Relaxed);
    while elapsed < target {
        // STI defers interrupt delivery until HLT, so a pending IRQ wakes the CPU.
        unsafe { asm!("sti; hlt; cli", options(nostack)) };
        let current = ticks();
        elapsed += u128::from(current.wrapping_sub(previous));
        previous = current;
    }
    WAITING_FROM_USERSPACE.store(false, Ordering::Relaxed);
}

pub(crate) fn sleep_ticks(duration: Duration) -> u64 {
    let interval = u128::from(DIVISOR.load(Ordering::Relaxed)) * 1_000_000_000;
    // The first IRQ can arrive immediately if the current PIT period is ending.
    let ticks = (duration.as_nanos() * u128::from(PIT_INPUT_FREQUENCY_HZ)).div_ceil(interval) + 1;
    u64::try_from(ticks).unwrap_or(u64::MAX)
}

#[unsafe(no_mangle)]
pub extern "C" fn timer_handler_inner(
    saved_stack: usize,
    fpu_saved: *const u8,
    output: *mut crate::scheduler::SwitchContext,
) {
    TICKS.fetch_add(1, Ordering::Relaxed);
    unsafe { pic::eoi(0) };
    crate::smp::broadcast_schedule_ipi();
    let code_segment = unsafe { (saved_stack as *const u64).add(16).read() };
    if code_segment & 3 == 3 && crate::user_tasks::active() {
        // This abandons the IRQ stack after saving the user registers and FPU.
        unsafe { crate::user_tasks::preempt(&*(saved_stack as *const _), &*fpu_saved.cast()) };
    }
    // Legacy programs remain attached to the boot context.
    let context = if code_segment & 3 == 3 || WAITING_FROM_USERSPACE.load(Ordering::Relaxed) {
        crate::scheduler::SwitchContext {
            stack: saved_stack,
            fpu_state: fpu_saved as usize,
        }
    } else {
        crate::scheduler::timer_switch(0, saved_stack, fpu_saved)
    };
    unsafe { output.write(context) };
}

#[unsafe(no_mangle)]
pub extern "C" fn schedule_handler_inner(
    saved_stack: usize,
    fpu_saved: *const u8,
    output: *mut crate::scheduler::SwitchContext,
) {
    let Some(cpu) = crate::smp::current_cpu_index() else {
        crate::smp::eoi_local();
        unsafe {
            output.write(crate::scheduler::SwitchContext {
                stack: saved_stack,
                fpu_state: fpu_saved as usize,
            })
        };
        return;
    };
    crate::smp::eoi_local();
    if unsafe { (saved_stack as *const u64).add(16).read() } & 3 == 3 {
        unsafe { crate::user_tasks::preempt(&*(saved_stack as *const _), &*fpu_saved.cast()) };
    }
    let context = crate::scheduler::timer_switch(cpu, saved_stack, fpu_saved);
    unsafe { output.write(context) };
}
