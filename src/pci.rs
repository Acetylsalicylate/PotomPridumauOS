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

pub fn find_ac97() -> Option<PciDevice> {
    // В простом QEMU почти всё висит на bus 0, но можно пройтись по всем 256 шинам
    for bus in 0..=255u8 {
        for slot in 0..32u8 {
            // Сначала проверяем функцию 0
            let id = pci_read_u32(bus, slot, 0, 0x00);
            let vendor_id = (id & 0xFFFF) as u16;
            if vendor_id == 0xFFFF {
                continue; // Слот пуст
            }

            // Проверяем бит 7 в Header Type (смещение 0x0C, байт 2),
            // чтобы узнать, многофункциональное ли это устройство
            let header_type = ((pci_read_u32(bus, slot, 0, 0x0C) >> 16) & 0xFF) as u8;
            let max_func = if (header_type & 0x80) != 0 { 8 } else { 1 };

            for func in 0..max_func {
                let reg0 = pci_read_u32(bus, slot, func, 0x00);
                let v_id = (reg0 & 0xFFFF) as u16;
                if v_id == 0xFFFF {
                    continue;
                }
                let d_id = ((reg0 >> 16) & 0xFFFF) as u16;

                let reg8 = pci_read_u32(bus, slot, func, 0x08);
                let class_code = ((reg8 >> 24) & 0xFF) as u8;
                let subclass = ((reg8 >> 16) & 0xFF) as u8;

                if v_id == 0x8086 && d_id == 0x2415 {
                    return Some(PciDevice {
                        bus,
                        slot,
                        func,
                        vendor_id: v_id,
                        device_id: d_id,
                        class_code,
                        subclass,
                    });
                }
            }
        }
    }
    None
}

impl PciDevice {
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
