use crate::fs::File;
use crate::io::{Stderr, StderrLock, Stdin, StdinLock, Stdout, StdoutLock};
use crate::sys::pal::{abi::syscall, process_abi::IS_TERMINAL};

pub trait Terminal {
    fn is_terminal(&self) -> bool;
}

macro_rules! console {
    ($fd:expr, $($ty:ty),+) => {$(
        impl Terminal for $ty {
            fn is_terminal(&self) -> bool {
                syscall(IS_TERMINAL, $fd, 0) == 1
            }
        }
    )+};
}

console!(0, Stdin, StdinLock<'_>);
console!(1, Stdout, StdoutLock<'_>);
console!(2, Stderr, StderrLock<'_>);

impl Terminal for File {
    fn is_terminal(&self) -> bool {
        false
    }
}

pub fn is_terminal(stream: &impl Terminal) -> bool {
    stream.is_terminal()
}
