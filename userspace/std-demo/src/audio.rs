use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

use nanomp3::{Channels, Options, Reader};
use std_demo::pcm::{self as abi, Output};

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

struct Wave {
    rate: u32,
    channels: Channels,
    length: u64,
}

fn wave_format(file: &mut File) -> io::Result<Wave> {
    let mut header = [0; 12];
    file.read_exact(&mut header)?;
    if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
        return Err(invalid("expected a RIFF/WAVE file"));
    }
    let end = 8 + u64::from(u32::from_le_bytes(header[4..8].try_into().unwrap()));
    if end > file.metadata()?.len() {
        return Err(invalid("truncated RIFF container"));
    }

    let mut stream = None;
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
            b"fmt " if stream.is_none() && length >= 16 => {
                let mut format = [0; 16];
                file.read_exact(&mut format)?;
                let channels = match u16::from_le_bytes([format[2], format[3]]) {
                    1 => Channels::Mono,
                    2 => Channels::Stereo,
                    _ => return Err(invalid("expected mono or stereo WAV")),
                };
                let rate = u32::from_le_bytes(format[4..8].try_into().unwrap());
                let frame_bytes = u16::from(channels.num()) * 2;
                if !((abi::MIN_SAMPLE_RATE..=abi::MAX_SAMPLE_RATE).contains(&rate)
                    && format[..2] == [1, 0]
                    && format[8..12] == (rate * u32::from(frame_bytes)).to_le_bytes()
                    && format[12..14] == frame_bytes.to_le_bytes()
                    && format[14..] == [16, 0])
                {
                    return Err(invalid("expected 16-bit PCM WAV at 8000–48000 Hz"));
                }
                stream = Some((rate, channels, frame_bytes));
            }
            b"fmt " => return Err(invalid("invalid WAVE format chunk")),
            b"data" => {
                let (rate, channels, frame_bytes) =
                    stream.ok_or_else(|| invalid("missing WAVE format chunk"))?;
                if length == 0 || !length.is_multiple_of(u64::from(frame_bytes)) {
                    return Err(invalid("WAV contains no PCM or an incomplete PCM frame"));
                }
                return Ok(Wave {
                    rate,
                    channels,
                    length,
                });
            }
            _ => {}
        }
        file.seek(SeekFrom::Start(next))?;
    }
    Err(invalid("missing WAVE data chunk"))
}

pub fn play(path: &str) -> io::Result<()> {
    let mut file = File::open(path)?;
    let mut signature = [0; 4];
    file.read_exact(&mut signature)?;
    file.rewind()?;
    let played = if &signature == b"RIFF" {
        play_wave(path, file)?
    } else {
        play_mp3(path, file)?
    };
    println!("audio: playback complete ({played} bytes of PCM)");
    Ok(())
}

fn play_wave(path: &str, mut file: File) -> io::Result<u64> {
    let Wave {
        rate,
        channels,
        length,
    } = wave_format(&mut file)?;
    let mut output = Output::open(rate, channels == Channels::Mono)?;
    println!("audio: playing {path} (WAV, {rate} Hz, {channels:?})");
    let mut buffer = [0; abi::BLOCK_BYTES];
    let mut remaining = length;
    while remaining > 0 {
        let count = remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..count])?;
        output.write(buffer[..count].as_chunks::<2>().0.iter().copied())?;
        remaining -= count as u64;
    }
    output.finish()?;
    Ok(length / u64::from(channels.num()) * 2)
}

fn mp3_error(error: nanomp3::Error) -> io::Error {
    match error {
        nanomp3::Error::Io(error) => error,
        error => io::Error::new(io::ErrorKind::InvalidData, error),
    }
}

#[inline(never)]
fn play_mp3(path: &str, file: File) -> io::Result<u64> {
    let mut reader = Reader::<_, i16>::with_options(file, Options::default().skip_scan(true))
        .map_err(mp3_error)?;
    let rate = reader.sample_rate();
    let channels = reader
        .channels()
        .ok_or_else(|| invalid("no MP3 audio found"))?;
    let mut frame = reader.read_frame().map_err(mp3_error)?;
    if frame.is_none() {
        return Err(invalid("no decodable MP3 samples"));
    }
    let mut output = Output::open(rate, channels == Channels::Mono)?;
    println!("audio: playing {path} (MP3, {rate} Hz, {channels:?})");
    let mut samples = 0;
    while let Some(decoded) = frame {
        output.write(decoded.iter().map(|&sample| sample.to_le_bytes()))?;
        samples += decoded.len() as u64;
        frame = reader.read_frame().map_err(mp3_error)?;
    }
    output.finish()?;
    Ok(samples * u64::from(abi::FRAME_BYTES as u32) / u64::from(channels.num()))
}
