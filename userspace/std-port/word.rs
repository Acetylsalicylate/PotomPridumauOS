use crate::sync::atomic::AtomicU32;
use crate::sys::pal::{abi, process_abi::*};
use crate::time::Duration;

pub type Primitive = u32;
pub type SmallPrimitive = u32;
pub type Futex = AtomicU32;
pub type SmallFutex = AtomicU32;

pub fn futex_wait(word: &Futex, expected: u32, timeout: Option<Duration>) -> bool {
    // u64::MAX означает бессрочное ожидание. По договору со std только
    // тайм-аут даёт false. При несовпадении слова вызывающий проверит условие снова.
    let ns = timeout
        .and_then(|t| u64::try_from(t.as_nanos()).ok())
        .unwrap_or(u64::MAX);
    abi::syscall4(
        WAIT_WORD,
        word.as_ptr().addr() as u64,
        expected.into(),
        ns,
        0,
    ) != 0
}
pub fn futex_wake(word: &Futex) -> bool {
    abi::syscall(SIGNAL_WORD, word.as_ptr().addr() as u64, 1) as i64 > 0
}
pub fn futex_wake_all(word: &Futex) {
    abi::syscall(SIGNAL_WORD, word.as_ptr().addr() as u64, u64::MAX);
}
