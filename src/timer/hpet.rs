//! ACPI HPET main counter. It runs independently of IRQ delivery and is
//! shared by all CPUs. Scheduling uses a different interrupt source.
use crate::{acpi, vm};
use core::ptr;

const VIRTUAL_BASE: u64 = 0xffff_ffff_fed0_0000;
const CONFIG: usize = 0x10;
const COUNTER: usize = 0xf0;
const ENABLE: u32 = 1;
const LEGACY_ROUTE: u32 = 2;

pub(super) struct Hpet {
    base: usize,
    period_fs: u32,
    origin: u64,
}

impl Hpet {
    // BSP only, before starting APs. Leave the successful mapping in place
    // for the lifetime of the system, including while a user CR3 is active.
    pub(super) fn initialize(info_addr: usize) -> Option<Self> {
        let table = acpi::table(info_addr, b"HPET")?;
        if table.len() < 56 || table[40] != 0 {
            return None;
        }
        let address = u64::from_le_bytes(table[44..52].try_into().unwrap());
        if address == 0 || !address.is_multiple_of(1024) {
            return None;
        }
        let offset = address % vm::PAGE_SIZE as u64;
        vm::map_mmio_page(VIRTUAL_BASE, address - offset).ok()?;
        let mut clock = Self {
            base: (VIRTUAL_BASE + offset) as usize,
            period_fs: 0,
            origin: 0,
        };
        if clock.start() {
            Some(clock)
        } else {
            let _ = vm::unmap_page(VIRTUAL_BASE);
            None
        }
    }

    fn start(&mut self) -> bool {
        let capabilities = self.read(0);
        self.period_fs = self.read(4);
        // A 32-bit counter can wrap while a CPU is not servicing interrupts.
        if capabilities & (1 << 13) == 0 || !(1..=100_000_000).contains(&self.period_fs) {
            return false;
        }
        let old = self.read(CONFIG);
        // Keep the PIT and RTC on their usual interrupt lines.
        self.configure((old & !LEGACY_ROUTE) | ENABLE);
        let low = self.read(COUNTER);
        for _ in 0..10_000 {
            if self.read(COUNTER) != low {
                self.origin = self.counter();
                return true;
            }
            core::hint::spin_loop();
        }
        self.configure(old);
        false
    }

    fn read(&self, offset: usize) -> u32 {
        unsafe { ptr::read_volatile((self.base + offset) as *const u32) }
    }

    fn configure(&self, value: u32) {
        unsafe { ptr::write_volatile((self.base + CONFIG) as *mut u32, value) }
    }

    fn counter(&self) -> u64 {
        // Some chipsets and VMs split even an aligned 64-bit MMIO read.
        loop {
            let hi = self.read(COUNTER + 4);
            let lo = self.read(COUNTER);
            if self.read(COUNTER + 4) == hi {
                return (u64::from(hi) << 32) | u64::from(lo);
            }
        }
    }

    pub(super) fn nanos(&self) -> u64 {
        let ticks = self.counter().wrapping_sub(self.origin);
        let ns = u128::from(ticks) * u128::from(self.period_fs) / 1_000_000;
        u64::try_from(ns).unwrap_or(u64::MAX)
    }
}
