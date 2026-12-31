use crate::pci::{find_device, PciDevice};
use crate::vm;
use crate::vga::VgaWriter;

use crate::nvidia::error::NvidiaError;
use crate::nvidia::device::NvidiaGpu;
use crate::vm::MmioRegion;

use core::fmt::Write;

pub const NVIDIA_VENDOR_ID: u16 = 0x10DE;
pub const RTX_2080_SUPER_DEVICE_ID: u16 = 0x1E81;   // fuck nvidia
const NVIDIA_MMIO_BASE: u64 = 0xffff_a240_0000_0000;

const NV_PMC_BOOT_0: u64 = 0x0000_0000;
// const PCM_BOOT_0: u64 = 0x164000A1;

// let boot0 = gpu.bar0.read32(NV_PMC_BOOT_0)?;

#[derive(Debug, Clone, Copy)]
pub struct GpuInfo {
    pub architecture: u8,
    pub implementation: u8,
    pub chipset: u16,
    pub revision: u8,
}


impl GpuInfo {
    pub const fn from_boot0(boot0: u32) -> Self {
        Self {
            architecture: ((boot0 >> 24) & 0x1F) as u8,
            implementation: ((boot0 >> 20) & 0xF) as u8,
            chipset: ((boot0 >> 20) & 0x1FF) as u16,
            revision: (boot0 & 0xFF) as u8,
        }
    }
    pub const fn is_turing(&self) -> bool {
        self.architecture == 0x16
    }

    pub const fn chip_name(&self) -> &'static str {
        match self.chipset {
            0x162 => "TU102",
            0x164 => "TU104",
            0x166 => "TU106",
            0x167 => "TU117",
            0x168 => "TU116",
            _ => "Unknown",
        }
    }
}

pub fn probe_rtx2080_super(vga: &mut VgaWriter) -> Result<NvidiaGpu, NvidiaError> {
    let gpu: PciDevice = find_device(|dev, _prog_if| {
    let _ = writeln!(
        vga,
        "PCI: {:04X}:{:04X}",
        dev.vendor_id,
        dev.device_id
    );

    dev.vendor_id == NVIDIA_VENDOR_ID && dev.device_id == RTX_2080_SUPER_DEVICE_ID}).ok_or(NvidiaError::DeviceNotFound)?;

    // 2. Читаем BAR0 (MMIO) и BAR1 (окно VRAM)
    let (bar0_phys, bar0_size) = gpu.memory_bar(0).ok_or(NvidiaError::InvalidBar0)?;
    let (bar1_phys, bar1_size) = gpu.memory_bar(1).ok_or(NvidiaError::InvalidBar1)?;

    let bar0 = MmioRegion::new(
        NVIDIA_MMIO_BASE,
        bar0_phys,
        bar0_size,
    ).map_err(|_| NvidiaError::MmioMappingFailed)?;

    // Для чтения регистра достаточно Memory Space.
    gpu.update_command(0, 0x02);

    let boot0 = bar0.read32(NV_PMC_BOOT_0).map_err(|_| NvidiaError::InvalidRegister)?;

    let bar0_virt: u64 = NVIDIA_MMIO_BASE;
    vm::map_mmio_page(bar0_virt, bar0_phys).map_err(|_| NvidiaError::MmioMappingFailed)?;

    if boot0 == u32::MAX || boot0 == 0 {
        return Err(NvidiaError::DeviceNotResponding);
    }

    let info = GpuInfo::from_boot0(boot0);

    if info.chipset != 0x164 {
        return Err(NvidiaError::UnsupportedChipset);
    }

    let _ = writeln!(vga, "Chip: {}", info.chip_name());
    let _ = writeln!(vga, "Turing: {}", info.is_turing());

    let ngpu = NvidiaGpu::new(
        info,
        bar0,
        bar1_phys,
        bar1_size,
    );
    let _ = writeln!(vga, "{:X?}", info);

    let _ = writeln!(
        vga,
        "NVIDIA GPU detected: BDF={:02x}:{:02x}.{}, BAR0={:#x} ({:#x}), BAR1={:#x} ({:#x}), PMC_BOOT_0={:#010x}",
        gpu.bus, gpu.slot, gpu.func, bar0_phys, bar0_size, bar1_phys, bar1_size, boot0
    );

    Ok(ngpu)
}
