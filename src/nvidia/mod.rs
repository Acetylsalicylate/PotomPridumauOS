pub mod tu104;
pub mod error;
pub mod device;

use crate::nvidia::device::NvidiaGpu;

use spin::Mutex;

static NVIDIA_GPU: Mutex<Option<NvidiaGpu>> = Mutex::new(None);

pub fn set_gpu(gpu: NvidiaGpu) {
    *NVIDIA_GPU.lock() = Some(gpu);
}

pub fn with_gpu<F, R>(f: F) -> Option<R> where F: FnOnce(&mut NvidiaGpu) -> R, {
    let mut guard = NVIDIA_GPU.lock();
    guard.as_mut().map(f)
}