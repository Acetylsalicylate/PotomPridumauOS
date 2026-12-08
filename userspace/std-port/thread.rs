use crate::io;
use crate::num::NonZeroUsize;
use crate::sys::pal::abi;
use crate::time::Duration;

pub fn available_parallelism() -> io::Result<NonZeroUsize> {
    Ok(NonZeroUsize::MIN)
}

pub fn sleep(duration: Duration) {
    if duration.is_zero() {
        return;
    }
    let result = abi::syscall(5, duration.as_secs(), u64::from(duration.subsec_nanos()));
    assert_eq!(result as i64, 0, "sleep syscall failed");
}
