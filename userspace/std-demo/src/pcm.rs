use std::arch::asm;
use std::io;
use std::thread;
use std::time::{Duration, Instant};

#[path = "../../src/audio_abi.rs"]
mod abi;
pub use abi::{BLOCK_BYTES, FRAME_BYTES, MAX_SAMPLE_RATE, MIN_SAMPLE_RATE};

fn call(number: u64, a: u64, b: u64) -> io::Result<usize> {
    let result: u64;
    unsafe {
        asm!("int 0x80", inlateout("rax") number => result, in("rdi") a, in("rsi") b);
    }
    let result = result as i64;
    if result < 0 {
        Err(io::Error::from_raw_os_error(-result as i32))
    } else {
        Ok(result as usize)
    }
}

pub struct Output {
    mono: bool,
    buffer: [u8; abi::BLOCK_BYTES],
    buffered: usize,
}

impl Output {
    pub fn open(rate: u32, mono: bool) -> io::Result<Self> {
        call(abi::START, u64::from(rate), 0)?;
        Ok(Self {
            mono,
            buffer: [0; abi::BLOCK_BYTES],
            buffered: 0,
        })
    }

    pub fn write(&mut self, samples: impl IntoIterator<Item = [u8; 2]>) -> io::Result<()> {
        for sample in samples {
            self.buffer[self.buffered..self.buffered + 2].copy_from_slice(&sample);
            self.buffered += 2;
            if self.mono {
                self.buffer[self.buffered..self.buffered + 2].copy_from_slice(&sample);
                self.buffered += 2;
            }
            if self.buffered == self.buffer.len() {
                self.flush()?;
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.buffered != 0 {
            wait_for_dma(|| {
                call(
                    abi::QUEUE,
                    self.buffer.as_ptr().addr() as u64,
                    self.buffered as u64,
                )
            })?;
            self.buffered = 0;
        }
        Ok(())
    }

    /// Flush the prebuffer and start DMA without waiting for it to finish.
    pub fn start(&mut self) -> io::Result<()> {
        self.flush()?;
        match call(abi::DRAIN, 0, 0) {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub fn finish(mut self) -> io::Result<()> {
        self.flush()?;
        wait_for_dma(|| call(abi::DRAIN, 0, 0))?;
        // DMA can finish before QEMU's audio backend has played the last period.
        thread::sleep(Duration::from_millis(20));
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = call(abi::STOP, 0, 0);
    }
}

fn wait_for_dma(mut step: impl FnMut() -> io::Result<usize>) -> io::Result<()> {
    // At 8 kHz the full DMA ring holds about four seconds of stereo PCM.
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        match step() {
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "audio device stopped progressing",
                    ));
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    }
}
