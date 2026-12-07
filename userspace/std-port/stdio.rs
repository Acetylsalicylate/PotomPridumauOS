use crate::io::{self, Read, Write};

pub struct Stdin;
pub struct Stdout;
pub type Stderr = Stdout;

impl Stdin {
    pub const fn new() -> Self {
        Self
    }
}

impl Read for Stdin {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
}

impl Stdout {
    pub const fn new() -> Self {
        Self
    }
}

impl Write for Stdout {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        crate::sys::pal::abi::write(&bytes[..bytes.len().min(4096)])
            .map_err(|error| io::Error::from_raw_os_error(-error as i32))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub const STDIN_BUF_SIZE: usize = 0;

pub fn is_ebadf(_: &io::Error) -> bool {
    false
}

pub fn panic_output() -> Option<impl Write> {
    Some(Stderr::new())
}
