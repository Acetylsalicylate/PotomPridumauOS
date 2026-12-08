use std::arch::asm;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::thread;
use std::time::{Duration, Instant};

#[path = "../../src/audio_abi.rs"]
mod abi;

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

struct Output;

impl Output {
    fn open() -> io::Result<Self> {
        call(abi::START, 0, 0)?;
        Ok(Self)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = call(abi::STOP, 0, 0);
    }
}

fn wait_for_dma(mut step: impl FnMut() -> io::Result<usize>) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match step() {
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "AC'97 DMA stopped progressing",
                    ));
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn pcm_length(file: &mut File) -> io::Result<u64> {
    let mut header = [0; 12];
    file.read_exact(&mut header)?;
    if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
        return Err(invalid("expected a RIFF/WAVE file"));
    }
    let end = 8 + u64::from(u32::from_le_bytes(header[4..8].try_into().unwrap()));
    if end > file.metadata()?.len() {
        return Err(invalid("truncated RIFF container"));
    }

    let mut found_format = false;
    while file.stream_position()? + 8 <= end {
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk)?;
        let length = u64::from(u32::from_le_bytes(chunk[4..].try_into().unwrap()));
        // RIFF chunk payloads are padded to even byte offsets.
        let next = file.stream_position()? + length.next_multiple_of(2);
        if next > end {
            return Err(invalid("truncated WAVE chunk"));
        }
        match &chunk[..4] {
            b"fmt " if !found_format && length >= 16 => {
                let mut format = [0; 16];
                file.read_exact(&mut format)?;
                let sample_rate = abi::SAMPLE_RATE.to_le_bytes();
                let byte_rate = (abi::SAMPLE_RATE * abi::FRAME_BYTES as u32).to_le_bytes();
                if format[..4] != [1, 0, 2, 0]
                    || format[4..8] != sample_rate
                    || format[8..12] != byte_rate
                    || format[12..] != [abi::FRAME_BYTES as u8, 0, 16, 0]
                {
                    return Err(invalid(
                        "expected 48 kHz stereo PCM with signed 16-bit samples",
                    ));
                }
                found_format = true;
            }
            b"fmt " => return Err(invalid("invalid WAVE format chunk")),
            b"data"
                if found_format && length > 0 && length.is_multiple_of(abi::FRAME_BYTES as u64) =>
            {
                return Ok(length);
            }
            b"data" => return Err(invalid("missing WAVE format or incomplete PCM frames")),
            _ => {}
        }
        file.seek(SeekFrom::Start(next))?;
    }
    Err(invalid("missing WAVE data chunk"))
}

pub fn play(path: &str) -> io::Result<()> {
    let mut file = File::open(path)?;
    let length = pcm_length(&mut file)?;
    let _output = Output::open()?;
    println!("audio: playing {path} ({length} bytes of PCM)");
    let mut buffer = [0; abi::BLOCK_BYTES];
    let mut remaining = length;
    while remaining > 0 {
        let count = remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..count])?;
        wait_for_dma(|| call(abi::QUEUE, buffer.as_ptr().addr() as u64, count as u64))?;
        remaining -= count as u64;
    }
    wait_for_dma(|| call(abi::DRAIN, 0, 0))?;
    println!("audio: playback complete ({length} bytes of PCM)");
    Ok(())
}
