//! Local periodic wakeups on the scheduling vector. Until every processor
//! has demonstrated interrupt delivery the PIC timer remains available.
use super::{APIC_LVT_TIMER, MAX_CPUS, SCHEDULE_VECTOR, lapic_read, lapic_write, online_count};
use crate::timer::{self, Deadline};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

const INITIAL_COUNT: usize = 0x380;
const CURRENT_COUNT: usize = 0x390;
const DIVIDE_CONFIG: usize = 0x3e0;
const DIVIDE_BY_16: u32 = 3;
const MASKED: u32 = 1 << 16;
const PERIODIC: u32 = 1 << 17;
pub(crate) const FREQUENCY_HZ: u32 = 1000;
const SCHEDULER_DIVISOR: u64 = (FREQUENCY_HZ / timer::DEFAULT_FREQUENCY_HZ) as u64;
const _: () = assert!(FREQUENCY_HZ.is_multiple_of(timer::DEFAULT_FREQUENCY_HZ));

static RELOAD: AtomicU32 = AtomicU32::new(0);

#[repr(align(64))]
struct Local {
    armed: AtomicBool,
    interrupts: AtomicU64,
}

static LOCAL: [Local; MAX_CPUS] = [const {
    Local {
        armed: AtomicBool::new(false),
        interrupts: AtomicU64::new(0),
    }
}; MAX_CPUS];

/// Measure the divided APIC bus clock on the BSP. PIT ticks cannot be
/// used here because bootstrap still has interrupts disabled.
pub(super) fn calibrate() {
    if !timer::has_continuous_clock() {
        return;
    }
    lapic_write(APIC_LVT_TIMER, MASKED | SCHEDULE_VECTOR);
    lapic_write(DIVIDE_CONFIG, DIVIDE_BY_16);
    lapic_write(INITIAL_COUNT, u32::MAX);
    let start = timer::elapsed_nanos();
    let initial = lapic_read(CURRENT_COUNT);
    for _ in 0..2_000_000 {
        let elapsed = timer::elapsed_nanos().saturating_sub(start);
        if elapsed >= 10_000_000 {
            let current = lapic_read(CURRENT_COUNT);
            if current != 0 && current < initial {
                let counts = u64::from(initial - current);
                let period_ns = 1_000_000_000 / u64::from(FREQUENCY_HZ);
                let reload = (counts * period_ns + elapsed / 2) / elapsed;
                if let Ok(reload) = u32::try_from(reload) {
                    RELOAD.store(reload, Ordering::Release);
                }
            }
            break;
        }
        core::hint::spin_loop();
    }
    lapic_write(INITIAL_COUNT, 0);
}

pub(super) fn start(cpu: usize) {
    let reload = RELOAD.load(Ordering::Acquire);
    if reload != 0 {
        LOCAL[cpu].armed.store(true, Ordering::Relaxed);
        lapic_write(DIVIDE_CONFIG, DIVIDE_BY_16);
        lapic_write(APIC_LVT_TIMER, PERIODIC | SCHEDULE_VECTOR);
        lapic_write(INITIAL_COUNT, reload);
    }
}

pub(crate) fn enabled() -> bool {
    RELOAD.load(Ordering::Acquire) != 0
}

fn stop(cpu: usize) {
    if LOCAL[cpu].armed.swap(false, Ordering::Relaxed) {
        lapic_write(APIC_LVT_TIMER, MASKED | SCHEDULE_VECTOR);
        lapic_write(INITIAL_COUNT, 0);
    }
}

/// Called on the BSP with IF set. Never halt on an untested interrupt source.
pub(crate) fn verify() -> bool {
    if !enabled() {
        return false;
    }
    let limit = Deadline::after_millis(100);
    let online = &LOCAL[..online_count()];
    // Bound the probe even if the reference counter stalls during startup.
    for _ in 0..2_000_000 {
        if online
            .iter()
            .all(|cpu| cpu.interrupts.load(Ordering::Acquire) >= 3)
        {
            return true;
        }
        if limit.expired() {
            break;
        }
        core::hint::spin_loop();
    }
    RELOAD.store(0, Ordering::Release);
    stop(0);
    false
}

/// Preserve the kernel scheduler's original quantum while waking idle CPUs,
/// timed user waits and synchronous I/O at the finer local timer interval.
pub(crate) fn interrupt(cpu: usize) -> bool {
    if !enabled() {
        // A failed startup check switches back to IPIs on this same vector.
        if LOCAL[cpu].armed.load(Ordering::Relaxed) {
            stop(cpu);
        }
        return true;
    }
    let count = LOCAL[cpu]
        .interrupts
        .fetch_add(1, Ordering::Release)
        .wrapping_add(1);
    count.is_multiple_of(SCHEDULER_DIVISOR)
}
