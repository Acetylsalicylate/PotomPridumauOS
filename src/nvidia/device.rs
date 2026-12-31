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
    pub fn new(
        info: GpuInfo,
        bar0: MmioRegion,
        bar1_phys: u64,
        bar1_size: u64,
    ) -> Self {
        Self {
            info,
            bar0,
            bar1_phys,
            bar1_size,
        }
    }
}