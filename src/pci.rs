use core::arch::asm;
use core::hint::spin_loop;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::io::{inw, outw};

const CONFIG_ADDRESS: u16 = 0xCF8;
const CONFIG_DATA: u16 = 0xCFC;
static CONFIG_BUSY: AtomicBool = AtomicBool::new(false);

#[inline]
/// # Safety
/// The caller must own the device port and use its required access width.
pub unsafe fn outl(port: u16, value: u32) {
    unsafe {
        asm!(
            "out dx, eax",
            in("dx") port,
            in("eax") value,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[inline]
/// # Safety
/// The caller must own the device port and use its required access width.
pub unsafe fn inl(port: u16) -> u32 {
    let value: u32;
    unsafe {
        asm!(
            "in eax, dx",
            out("eax") value,
            in("dx") port,
            options(nomem, nostack, preserves_flags)
        );
    }
    value
}

fn pci_address(bus: u8, slot: u8, func: u8, offset: u8) -> u32 {
    (1u32 << 31)                            // Enable bit (always 1)
        | ((bus as u32) << 16)              // Bus number (0..255)
        | (((slot as u32) & 0x1F) << 11)    // Device / slot (0..31)
        | (((func as u32) & 0x07) << 8)     // Function (0..7)
        | ((offset as u32) & 0xFC) // Offset (aligned to 4 bytes!)
}

fn with_config<T>(access: impl FnOnce() -> T) -> T {
    let flags: u64;
    // The address latch is shared by all CPUs and both ports form one transaction.
    unsafe { asm!("pushfq; pop {}; cli", out(reg) flags) };
    while CONFIG_BUSY
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        spin_loop();
    }
    let result = access();
    CONFIG_BUSY.store(false, Ordering::Release);
    if flags & (1 << 9) != 0 {
        unsafe { asm!("sti", options(nostack)) };
    }
    result
}

pub fn pci_read_u32(bus: u8, slot: u8, func: u8, offset: u8) -> u32 {
    with_config(|| unsafe {
        outl(CONFIG_ADDRESS, pci_address(bus, slot, func, offset));
        inl(CONFIG_DATA)
    })
}

pub fn pci_write_u32(bus: u8, slot: u8, func: u8, offset: u8, value: u32) {
    with_config(|| unsafe {
        outl(CONFIG_ADDRESS, pci_address(bus, slot, func, offset));
        outl(CONFIG_DATA, value);
    });
}

#[derive(Debug, Clone, Copy)]
pub struct PciDevice {
    pub bus: u8,
    pub slot: u8,
    pub func: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_code: u8,
    pub subclass: u8,
}

pub(crate) fn find_device(mut matches: impl FnMut(PciDevice, u8) -> bool) -> Option<PciDevice> {
    for bus in 0..=255u8 {
        for slot in 0..32u8 {
            let id = pci_read_u32(bus, slot, 0, 0);
            if id as u16 == u16::MAX {
                continue;
            }
            let header = pci_read_u32(bus, slot, 0, 0x0c);
            let functions = if header & (1 << 23) != 0 { 8 } else { 1 };
            for func in 0..functions {
                let id = if func == 0 {
                    id
                } else {
                    pci_read_u32(bus, slot, func, 0)
                };
                if id as u16 == u16::MAX {
                    continue;
                }
                let class = pci_read_u32(bus, slot, func, 0x08);
                let device = PciDevice {
                    bus,
                    slot,
                    func,
                    vendor_id: id as u16,
                    device_id: (id >> 16) as u16,
                    class_code: (class >> 24) as u8,
                    subclass: (class >> 16) as u8,
                };
                if matches(device, (class >> 8) as u8) {
                    return Some(device);
                }
            }
        }
    }
    None
}

pub fn find_ac97() -> Option<PciDevice> {
    find_device(|device, _| device.vendor_id == 0x8086 && device.device_id == 0x2415)
}

impl PciDevice {
    /// Probe a memory BAR while memory decoding is disabled.
    pub(crate) fn memory_bar(&self, index: u8) -> Option<(u64, u64)> {
        if index >= 6 {
            return None;
        }
        let offset = 0x10 + 4 * index;
        with_config(|| unsafe {
            let select = |offset| {
                outl(
                    CONFIG_ADDRESS,
                    pci_address(self.bus, self.slot, self.func, offset),
                )
            };

            let mut previous = 0x10;
            while previous < offset {
                select(previous);
                previous += if inl(CONFIG_DATA) & 7 == 4 { 8 } else { 4 };
            }
            if previous != offset {
                return None;
            }

            select(offset);
            let low = inl(CONFIG_DATA);
            let wide = match low & 7 {
                0 => false,
                4 if index < 5 => true,
                _ => return None,
            };
            let mut high = 0;
            if wide {
                select(offset + 4);
                high = inl(CONFIG_DATA);
            }

            select(4);
            let command = inw(CONFIG_DATA);
            outw(CONFIG_DATA, command & !0x02);

            select(offset);
            outl(CONFIG_DATA, u32::MAX);
            if wide {
                select(offset + 4);
                outl(CONFIG_DATA, u32::MAX);
            }
            select(offset);
            let low_mask = inl(CONFIG_DATA) & !0xf;
            outl(CONFIG_DATA, low);
            let high_mask = if wide {
                select(offset + 4);
                let mask = inl(CONFIG_DATA);
                outl(CONFIG_DATA, high);
                mask
            } else {
                u32::MAX
            };
            select(4);
            outw(CONFIG_DATA, command);

            let base = (u64::from(high) << 32) | u64::from(low & !0xf);
            let mask = (u64::from(high_mask) << 32) | u64::from(low_mask);
            let size = (!mask).wrapping_add(1);
            (base != 0 && size.is_power_of_two() && base & (size - 1) == 0).then_some((base, size))
        })
    }

    pub(crate) fn capability(&self, id: u8) -> Option<u8> {
        if pci_read_u32(self.bus, self.slot, self.func, 4) & (1 << 20) == 0 {
            return None;
        }
        let mut offset = pci_read_u32(self.bus, self.slot, self.func, 0x34) as u8;
        let mut visited = 0u64;
        while offset >= 0x40 && offset & 3 == 0 {
            let bit = 1u64 << (offset / 4);
            if visited & bit != 0 {
                break;
            }
            visited |= bit;
            let header = pci_read_u32(self.bus, self.slot, self.func, offset);
            if header as u8 == id {
                return Some(offset);
            }
            offset = (header >> 8) as u8;
        }
        None
    }

    pub(crate) fn update_capability_control(&self, offset: u8, clear: u16, set: u16) {
        with_config(|| unsafe {
            outl(
                CONFIG_ADDRESS,
                pci_address(self.bus, self.slot, self.func, offset),
            );
            let control_port = CONFIG_DATA + 2;
            outw(control_port, (inw(control_port) & !clear) | set);
        });
    }

    /// Modify the PCI command register without writing to PCI Status.
    pub(crate) fn update_command(&self, clear: u16, set: u16) -> u16 {
        with_config(|| unsafe {
            outl(
                CONFIG_ADDRESS,
                pci_address(self.bus, self.slot, self.func, 4),
            );
            let old = inw(CONFIG_DATA);
            outw(CONFIG_DATA, (old & !clear) | set);
            old
        })
    }

    pub fn read_bar_io(&self, bar_index: u8) -> Option<u16> {
        if bar_index >= 6 {
            return None;
        }
        let offset = 0x10 + bar_index * 4;
        let bar = pci_read_u32(self.bus, self.slot, self.func, offset);
        if bar & 0b11 != 0b01 {
            return None;
        }
        u16::try_from(bar & !0b11).ok().filter(|&base| base != 0)
    }

    pub fn enable_bus_master_and_io(&self) {
        with_config(|| unsafe {
            outl(
                CONFIG_ADDRESS,
                pci_address(self.bus, self.slot, self.func, 0x04),
            );
            // PCI Status, at 0x06, has write-one-to-clear bits.
            outw(CONFIG_DATA, inw(CONFIG_DATA) | 0x05);
        });
    }
}
