use crate::io;
use crate::num::NonZeroUsize;
use crate::sys::pal::abi;
use crate::time::Duration;

pub fn available_parallelism() -> io::Result<NonZeroUsize> {
    // Ядро может видеть несколько CPU, но пользовательские потоки пока делят BSP.
    Ok(NonZeroUsize::MIN)
}

pub fn sleep(duration: Duration) {
    if duration.is_zero() {
        return;
    }
    let result = abi::syscall(5, duration.as_secs(), u64::from(duration.subsec_nanos()));
    assert_eq!(result as i64, 0, "sleep syscall failed");
}

use crate::ffi::CStr;
use crate::sys::pal::process_abi::*;
use crate::thread::ThreadInit;
pub const DEFAULT_MIN_STACK_SIZE: usize = 2 * 1024 * 1024;
pub struct Thread(u64);
extern "C" fn start(data: usize) -> ! {
    let init = unsafe { Box::from_raw(core::ptr::with_exposed_provenance_mut::<ThreadInit>(data)) };
    init.init()();
    // Деструкторы ещё могут обращаться к TLS. Слот возвращаем ядру после очистки.
    crate::sys::thread_local::key::cleanup();
    abi::syscall(THREAD_END, 0, 0);
    crate::process::abort()
}
impl Thread {
    pub unsafe fn new(stack: usize, init: Box<ThreadInit>) -> io::Result<Self> {
        // При успехе владение Box переходит к start. При ошибке поток
        // не запустится, поэтому освободить память должен создатель.
        let data = Box::into_raw(init);
        let id = abi::syscall4(
            THREAD_START,
            start as *const () as u64,
            data.expose_provenance() as u64,
            stack.max(65536) as u64,
            0,
        );
        if (id as i64) < 0 {
            unsafe { drop(Box::from_raw(data)) };
            return Err(io::Error::from_raw_os_error(
                (id as i64).wrapping_neg() as i32
            ));
        }
        Ok(Self(id))
    }
    pub fn join(self) {
        let status = abi::syscall(THREAD_JOIN, self.0, 0);
        // После join право на результат исчерпано. Drop повторно вызвал бы THREAD_RELEASE.
        core::mem::forget(self);
        assert_eq!(status, 0, "native thread join failed");
    }
}
impl Drop for Thread {
    fn drop(&mut self) {
        abi::syscall(THREAD_RELEASE, self.0, 0);
    }
}
pub fn current_os_id() -> Option<u64> {
    let id = abi::syscall(THREAD_ID, 0, 0);
    ((id as i64) > 0).then_some(id)
}
pub fn yield_now() {
    abi::syscall(THREAD_YIELD, 0, 0);
}
pub fn set_name(_: &CStr) {}
