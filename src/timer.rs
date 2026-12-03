use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::io::outb;
use crate::pic;

pub const DEFAULT_FREQUENCY_HZ: u32 = 100;
const PIT_INPUT_FREQUENCY_HZ: u32 = 1_193_182;
const PIT_COMMAND_PORT: u16 = 0x43;
const PIT_CHANNEL_0_PORT: u16 = 0x40;

static INITIALIZED: AtomicBool = AtomicBool::new(false);
static TICKS: AtomicU64 = AtomicU64::new(0);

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
    INITIALIZED.store(true, Ordering::Release);
    Ok(())
}

/// Return the number of PIT interrupts processed since initialization.
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Acquire)
}

/// Wait with interrupts enabled until at least `target` ticks have elapsed.
pub fn wait_until_ticks(target: u64) {
    while ticks() < target {
        unsafe {
            asm!("hlt", options(nomem, nostack, preserves_flags));
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn timer_handler_inner() {
    TICKS.fetch_add(1, Ordering::Relaxed);
    unsafe { pic::eoi(0) };
}
