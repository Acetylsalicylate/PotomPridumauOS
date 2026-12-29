use crate::nvidia::tu104::GpuInfo;
use crate::nvidia::error::NvidiaError;

use crate::vm::MmioRegion;

const NVIDIA_MMIO_BASE: u64 = 0xffff_a240_0000_0000;

pub struct NvidiaGpu {
    pub info: GpuInfo,
    pub bar0: MmioRegion,
    pub bar1_phys: u64,
    pub bar1_size: u64,
}

impl NvidiaGpu {
    pub fn new(info: GpuInfo, bar0_phys: u64, bar0_size: u64, bar1_phys: u64, bar1_size: u64) -> Self {
        Self {
            info,
            bar0: MmioRegion::new(NVIDIA_MMIO_BASE, bar0_phys, bar0_size),
            bar1_phys,
            bar1_size,
        }
    }
    pub fn read32(&self, offset: u64) -> Result<u32, NvidiaError> {
        if offset & 3 != 0 {
            return Err(NvidiaError::InvalidRegister);
        }

        let bar0_virt: u64 = NVIDIA_MMIO_BASE;
        unsafe { Ok(core::ptr::read_volatile((bar0_virt + offset) as *const u32)) }
    }
    pub fn write32(&self, offset: u64, value: u32) -> Result<(), NvidiaError> {
        if offset & 3 != 0 {
            return Err(NvidiaError::InvalidRegister);
        }

        let bar0_virt: u64 = NVIDIA_MMIO_BASE;
        unsafe { core::ptr::write_volatile((bar0_virt + offset) as *mut u32, value) };
        Ok(())
    }
    pub fn read_masked32(&self, offset: u64, mask: u32) -> Result<u32, NvidiaError> {
        let value = self.read32(offset)?;
        Ok(value & mask)
    }
}