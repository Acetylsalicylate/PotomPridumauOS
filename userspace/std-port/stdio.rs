use crate::io::{self, Read, Write};

pub struct Stdin {
    after_cr: bool,
    eof: bool,
}
pub struct Stdout;
pub type Stderr = Stdout;

impl Stdin {
    pub const fn new() -> Self {
        Self {
            after_cr: false,
            eof: false,
        }
    }
}

impl Read for Stdin {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.eof || buffer.is_empty() {
            return Ok(0);
        }
        let length = buffer.len().min(4096);
        loop {
            let count =
                crate::sys::pal::abi::syscall(3, buffer.as_mut_ptr().addr() as u64, length as u64)
                    as i64;
            if count == -11 {
                // Give the vCPU back to the host while waiting for more input.
                crate::thread::sleep(core::time::Duration::from_millis(1));
                continue;
            }
            if count < 0 {
                return Err(io::Error::from_raw_os_error(-count as i32));
            }
            let mut written = 0;
            for index in 0..count as usize {
                let byte = buffer[index];
                if byte == 4 {
                    self.eof = true;
                    break;
                }
                let skip = self.after_cr && byte == b'\n';
                self.after_cr = byte == b'\r';
                if !skip {
                    buffer[written] = if self.after_cr { b'\n' } else { byte };
                    written += 1;
                }
            }
            if written != 0 || self.eof {
                return Ok(written);
            }
        }
    }
}

impl Stdout {
    pub const fn new() -> Self {
        Self
    }
}

impl Write for Stdout {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            match crate::sys::pal::abi::write(&bytes[..bytes.len().min(4096)]) {
                Err(-11) => crate::thread::sleep(core::time::Duration::from_millis(1)),
                result => {
                    return result.map_err(|error| io::Error::from_raw_os_error(-error as i32));
                }
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub const STDIN_BUF_SIZE: usize = 4096;

pub fn is_ebadf(_: &io::Error) -> bool {
    false
}

pub fn panic_output() -> Option<impl Write> {
    Some(Stderr::new())
}
