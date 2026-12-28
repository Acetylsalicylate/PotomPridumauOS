use core::cell::UnsafeCell;

use crate::fs::{with_input, with_output};

struct Ring<const N: usize> {
    bytes: [u8; N],
    head: usize,
    len: usize,
}

impl<const N: usize> Ring<N> {
    const fn new() -> Self {
        Self {
            bytes: [0; N],
            head: 0,
            len: 0,
        }
    }

    fn push(&mut self, source: &[u8]) -> usize {
        let count = source.len().min(N - self.len);
        let tail = (self.head + self.len) % N;
        let first = count.min(N - tail);
        self.bytes[tail..tail + first].copy_from_slice(&source[..first]);
        self.bytes[..count - first].copy_from_slice(&source[first..count]);
        self.len += count;
        count
    }

    fn pop(&mut self, destination: &mut [u8]) -> usize {
        let count = destination.len().min(self.len);
        let first = count.min(N - self.head);
        destination[..first].copy_from_slice(&self.bytes[self.head..self.head + first]);
        destination[first..count].copy_from_slice(&self.bytes[..count - first]);
        self.head = (self.head + count) % N;
        self.len -= count;
        count
    }

    fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }
}

struct Terminal {
    shell: Option<u32>,
    input: Ring<4096>,
    output: Ring<16384>,
}

struct TerminalCell(UnsafeCell<Terminal>);

// with_tty protects both rings and shell ownership.
unsafe impl Sync for TerminalCell {}

static TTY: TerminalCell = TerminalCell(UnsafeCell::new(Terminal {
    shell: None,
    input: Ring::new(),
    output: Ring::new(),
}));

fn with_tty<T>(operation: impl FnOnce(&mut Terminal) -> T) -> T {
    static LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    let _guard = crate::smp::lock(&LOCK);
    operation(unsafe { &mut *TTY.0.get() })
}

pub(crate) fn shell() -> Option<u32> {
    with_tty(|tty| tty.shell)
}

pub(crate) fn start(pid: u32) {
    with_tty(|tty| {
        tty.shell = Some(pid);
        tty.input.clear();
        tty.output.clear();
    });
}

pub(crate) fn close() {
    with_tty(|tty| tty.shell = None);
}

fn push<const N: usize>(ring: &mut Ring<N>, address: u64, length: u64) -> i64 {
    with_input(address, length, |bytes| {
        let count = ring.push(bytes);
        if count == 0 && !bytes.is_empty() {
            Err(-11)
        } else {
            Ok(count as i64)
        }
    })
    .unwrap_or_else(|error| error)
}

fn pop<const N: usize>(ring: &mut Ring<N>, address: u64, length: u64) -> i64 {
    if length > 4096 {
        return -22;
    }
    with_output(address, length, |bytes| Ok(ring.pop(bytes) as i64)).unwrap_or_else(|error| error)
}

pub(crate) fn feed(address: u64, length: u64) -> i64 {
    with_tty(|tty| {
        if tty.shell.is_none() {
            -32
        } else {
            push(&mut tty.input, address, length)
        }
    })
}

pub(crate) fn drain(address: u64, length: u64) -> i64 {
    with_tty(|tty| pop(&mut tty.output, address, length))
}

pub(crate) fn read(address: u64, length: u64) -> i64 {
    with_tty(|tty| {
        let count = pop(&mut tty.input, address, length);
        if count == 0 && length != 0 && tty.shell.is_some() {
            -11
        } else {
            count
        }
    })
}

pub(crate) fn write(address: u64, length: u64) -> i64 {
    with_tty(|tty| push(&mut tty.output, address, length))
}
