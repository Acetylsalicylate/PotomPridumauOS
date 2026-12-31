use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use core::time::Duration;

use crate::io::outb;
use crate::pic;
use crate::scheduler::{MAX_CPUS, SwitchContext};
use crate::smp::local_timer;

mod hpet;

static CLOCK: spin::Once<Option<hpet::Hpet>> = spin::Once::new();

pub const DEFAULT_FREQUENCY_HZ: u32 = 100;
const PIT_INPUT_FREQUENCY_HZ: u32 = 1_193_182;
const PIT_COMMAND_PORT: u16 = 0x43;
const PIT_CHANNEL_0_PORT: u16 = 0x40;

static INITIALIZED: AtomicBool = AtomicBool::new(false);
static TICKS: AtomicU64 = AtomicU64::new(0);
static DIVISOR: AtomicU64 = AtomicU64::new(0);
// A nested timer IRQ must return to this CPU's synchronous syscall or I/O
// stack. Waiting on an AP must not suppress kernel scheduling on the BSP.
static WAITING: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];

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

/// Select the clock once on the bootstrap processor before starting APs.
pub(crate) fn initialize_clock(info_addr: usize) -> bool {
    CLOCK
        .call_once(|| hpet::Hpet::initialize(info_addr))
        .is_some()
}

pub(crate) fn has_continuous_clock() -> bool {
    CLOCK.get().is_some_and(Option::is_some)
}

fn pit_nanos(ticks: u64) -> u64 {
    let divisor = u128::from(DIVISOR.load(Ordering::Relaxed));
    let nanos = u128::from(ticks) * divisor * 1_000_000_000 / u128::from(PIT_INPUT_FREQUENCY_HZ);
    u64::try_from(nanos).unwrap_or(u64::MAX)
}

pub fn elapsed_nanos() -> u64 {
    match CLOCK.get().and_then(Option::as_ref) {
        Some(clock) => clock.nanos(),
        None => pit_nanos(ticks()),
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Deadline(u64);

impl Deadline {
    pub(crate) const IMMEDIATE: Self = Self(0);

    pub(crate) fn after(duration: Duration) -> Self {
        if duration.is_zero() {
            return Self::IMMEDIATE;
        }
        if let Some(clock) = CLOCK.get().and_then(Option::as_ref) {
            let nanos = u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX);
            return Self(clock.nanos().saturating_add(nanos));
        }
        // The first PIT interrupt can arrive immediately. Round only on
        // this coarse fallback, and use the programmed divisor, not nominal Hz.
        let interval = u128::from(DIVISOR.load(Ordering::Relaxed)) * 1_000_000_000;
        let periods =
            (duration.as_nanos() * u128::from(PIT_INPUT_FREQUENCY_HZ)).div_ceil(interval) + 1;
        Self(pit_nanos(
            ticks().saturating_add(u64::try_from(periods).unwrap_or(u64::MAX)),
        ))
    }

    pub(crate) fn after_millis(ms: u64) -> Self {
        Self::after(Duration::from_millis(ms))
    }

    pub(crate) fn as_nanos(self) -> u64 {
        self.0
    }

    pub(crate) fn expired_at(self, now_ns: u64) -> bool {
        now_ns >= self.0
    }

    pub(crate) fn expired(self) -> bool {
        self.expired_at(elapsed_nanos())
    }

    pub(crate) fn wait(self) {
        while !self.expired() {
            self.wait_for_interrupt();
        }
    }

    pub(crate) fn wait_for_interrupt(self) {
        self.wait_if(|| true)
    }

    /// Recheck both the deadline and any IRQ notification with IF clear.
    /// STI defers interrupt delivery until HLT. A nested timer must return
    /// to this stack, even when the caller entered from an interrupt gate.
    pub(crate) fn wait_if(self, pending: impl FnOnce() -> bool) {
        let flags: u64;
        unsafe { asm!("pushfq; pop {}; cli", out(reg) flags) };
        if !self.expired() && pending() {
            let cpu = crate::smp::current_cpu_index().unwrap_or(0);
            let previous = WAITING[cpu].swap(true, Ordering::Relaxed);
            unsafe { asm!("sti; hlt; cli", options(nostack)) };
            WAITING[cpu].store(previous, Ordering::Relaxed);
        }
        if flags & (1 << 9) != 0 {
            unsafe { asm!("sti", options(nostack)) };
        }
    }
}

pub fn wait_millis(ms: u64) {
    Deadline::after_millis(ms).wait();
}

/// Poll a device after timer startup. Give short PIO handshakes a chance to
/// finish without sleeping. Longer waits yield to interrupts, with a final
/// status read on wake even if the deadline has just passed.
pub(crate) fn wait_until<E>(
    timeout_ms: u64,
    timeout: E,
    mut ready: impl FnMut() -> Result<bool, E>,
) -> Result<(), E> {
    if ready()? {
        return Ok(());
    }
    if timeout_ms == 0 {
        return Err(timeout);
    }
    let end = Deadline::after_millis(timeout_ms);
    for _ in 0..64 {
        core::hint::spin_loop();
        if ready()? {
            return Ok(());
        }
    }
    while !end.expired() {
        end.wait_for_interrupt();
        if ready()? {
            return Ok(());
        }
    }
    Err(timeout)
}

fn interrupted(saved_stack: usize, fpu_saved: *const u8) -> SwitchContext {
    SwitchContext {
        stack: saved_stack,
        fpu_state: fpu_saved as usize,
    }
}

fn schedule(
    cpu: usize,
    saved_stack: usize,
    fpu_saved: *const u8,
    scheduler_tick: bool,
) -> SwitchContext {
    let code_segment = unsafe { (saved_stack as *const u64).add(16).read() };
    let from_user = code_segment & 3 == 3;
    if from_user
        && (scheduler_tick || crate::user_tasks::timeout_due())
        && crate::user_tasks::active()
    {
        // This abandons the IRQ stack after saving the user registers and FPU.
        unsafe { crate::user_tasks::preempt(&*(saved_stack as *const _), &*fpu_saved.cast()) };
    }
    if from_user || !scheduler_tick || WAITING[cpu].load(Ordering::Relaxed) {
        interrupted(saved_stack, fpu_saved)
    } else {
        crate::scheduler::timer_switch(cpu, saved_stack, fpu_saved)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn timer_handler_inner(
    saved_stack: usize,
    fpu_saved: *const u8,
    output: *mut SwitchContext,
) {
    TICKS.fetch_add(1, Ordering::Relaxed);
    unsafe { pic::eoi(0) };
    let context = if local_timer::enabled() {
        // IRQ0 remains unmasked during the LAPIC delivery self-test.
        interrupted(saved_stack, fpu_saved)
    } else {
        crate::smp::broadcast_schedule_ipi();
        schedule(0, saved_stack, fpu_saved, true)
    };
    unsafe { output.write(context) };
}

#[unsafe(no_mangle)]
pub extern "C" fn schedule_handler_inner(
    saved_stack: usize,
    fpu_saved: *const u8,
    output: *mut SwitchContext,
) {
    crate::smp::eoi_local();
    let context = match crate::smp::current_cpu_index() {
        Some(cpu) => schedule(cpu, saved_stack, fpu_saved, local_timer::interrupt(cpu)),
        None => interrupted(saved_stack, fpu_saved),
    };
    unsafe { output.write(context) };
}
