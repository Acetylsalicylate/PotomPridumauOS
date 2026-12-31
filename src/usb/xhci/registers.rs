//! PCI BAR mapping, MMIO accesses and MSI-X setup.
use super::{Error, PAGE};
use crate::pci::{PciDevice, pci_read_u32};
use crate::{smp, vm};
use core::ptr;

const MMIO_BASE: u64 = 0xffff_a000_0000_0000;
const MSIX_BASE: u64 = 0xffff_a100_0000_0000;
const MMIO_WINDOW: usize = 1024 * 1024;

pub(super) struct Registers {
    address: u64,
    mapped: usize,
    limit: usize,
}

impl Registers {
    pub(super) fn new(device: PciDevice) -> Result<Self, Error> {
        let (physical, size) = device.memory_bar(0).ok_or(Error::Mmio)?;
        let size = size.min(MMIO_WINDOW as u64) as usize;
        if size < PAGE {
            return Err(Error::Mmio);
        }
        Self::map(Self::location(device, MMIO_BASE), physical, size)
    }

    fn location(device: PciDevice, base: u64) -> u64 {
        let index =
            (u64::from(device.bus) << 8) | (u64::from(device.slot) << 3) | u64::from(device.func);
        base + index * MMIO_WINDOW as u64
    }

    fn map(address: u64, physical: u64, length: usize) -> Result<Self, Error> {
        if physical % PAGE as u64 != 0 {
            return Err(Error::Mmio);
        }
        let mut registers = Self {
            address,
            mapped: 0,
            limit: length,
        };
        while registers.mapped < registers.limit {
            let offset = registers.mapped as u64;
            vm::map_mmio_page(registers.address + offset, physical + offset)
                .map_err(|_| Error::Mmio)?;
            registers.mapped += PAGE;
        }
        Ok(registers)
    }

    pub(super) fn contains(&self, offset: usize, bytes: usize) -> bool {
        offset <= self.limit && bytes <= self.limit - offset
    }

    pub(super) fn read(&self, offset: usize) -> u32 {
        assert!(offset.is_multiple_of(4) && self.contains(offset, 4));
        unsafe { ptr::read_volatile((self.address as usize + offset) as *const u32) }
    }

    pub(super) fn write(&self, offset: usize, value: u32) {
        assert!(offset.is_multiple_of(4) && self.contains(offset, 4));
        unsafe { ptr::write_volatile((self.address as usize + offset) as *mut u32, value) };
    }

    pub(super) fn write64(&self, offset: usize, value: u64) {
        self.write(offset, value as u32);
        self.write(offset + 4, (value >> 32) as u32);
    }
}

impl Drop for Registers {
    fn drop(&mut self) {
        for offset in (0..self.mapped).step_by(PAGE) {
            let _ = vm::unmap_page(self.address + offset as u64);
        }
    }
}

const MSIX_ENABLE: u16 = 1 << 15;
const MSIX_FUNCTION_MASK: u16 = 1 << 14;

pub(super) struct Msix {
    pci: PciDevice,
    capability: u8,
}

impl Msix {
    pub(super) fn enable(pci: PciDevice) -> Option<Self> {
        let message = smp::local_msi_address()?;
        let capability = pci.capability(0x11)?;
        if capability > 0xf4 {
            return None;
        }
        let read = |offset| pci_read_u32(pci.bus, pci.slot, pci.func, offset);
        let entries = ((read(capability) >> 16) & 0x7ff) as usize + 1;
        let table = read(capability + 4);
        let offset = u64::from(table & !7);
        let (bar, bar_size) = pci.memory_bar((table & 7) as u8)?;
        let end = offset + (entries * 16) as u64;
        if end > bar_size {
            return None;
        }
        let physical = bar.checked_add(offset)?;
        let in_page = (physical % PAGE as u64) as usize;
        let table = Registers::map(
            Registers::location(pci, MSIX_BASE),
            physical - in_page as u64,
            in_page + entries * 16,
        )
        .ok()?;

        pci.update_capability_control(capability, 0, MSIX_FUNCTION_MASK);
        if let Some(msi) = pci.capability(0x05) {
            pci.update_capability_control(msi, 1, 0);
        }
        // Only interrupter zero is used. Mask stale entries left by firmware.
        for entry in 0..entries {
            table.write(in_page + entry * 16 + 12, 1);
        }
        table.write(in_page, message);
        table.write(in_page + 4, 0);
        table.write(in_page + 8, u32::from(crate::usb::IRQ_VECTOR));
        table.write(in_page + 12, 0);
        let _ = table.read(in_page + 12); // Flush posted writes before unmasking.
        pci.update_capability_control(capability, MSIX_FUNCTION_MASK, MSIX_ENABLE);
        Some(Self { pci, capability })
    }
}

impl Drop for Msix {
    fn drop(&mut self) {
        self.pci
            .update_capability_control(self.capability, MSIX_ENABLE, MSIX_FUNCTION_MASK);
    }
}
