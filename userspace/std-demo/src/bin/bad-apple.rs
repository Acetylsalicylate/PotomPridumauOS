#![feature(potompridumau_gui, potompridumau_process)]

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::os::potompridumau::gui;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};
use std_demo::pcm::Output;

const PATH: &str = "/video/bad-apple.pav";
const HEADER: u64 = 24;
const AUDIO_LEAD: u64 = 160;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid PAV1 video")
}

struct Video {
    width: u32,
    height: u32,
    fps: u32,
    rate: u32,
    frames: u32,
    audio_offset: u64,
    audio_bytes: u64,
}

impl Video {
    fn read(input: &mut File) -> io::Result<Self> {
        let mut header = [0; HEADER as usize];
        input.read_exact(&mut header)?;
        let field =
            |offset| u16::from_le_bytes(header[offset..offset + 2].try_into().unwrap()).into();
        let audio_offset = u64::from_le_bytes(header[16..24].try_into().unwrap());
        let length = input.metadata()?.len();
        if &header[..4] != b"PAV1"
            || !(HEADER..length).contains(&audio_offset)
            || (length - audio_offset) % 2 != 0
        {
            return Err(invalid());
        }
        let video = Self {
            width: field(4),
            height: field(6),
            fps: field(8),
            rate: field(10),
            frames: u32::from_le_bytes(header[12..16].try_into().unwrap()),
            audio_offset,
            audio_bytes: length - audio_offset,
        };
        if !(1..=320).contains(&video.width)
            || !(1..=200).contains(&video.height)
            || !(1..=60).contains(&video.fps)
            || !(8000..=48000).contains(&video.rate)
            || video.frames == 0
        {
            return Err(invalid());
        }
        Ok(video)
    }
}

fn frame(input: &mut impl Read, gray: &mut [u8], encoded: &mut [u8]) -> io::Result<()> {
    let mut length = [0; 4];
    input.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length == gray.len() {
        return input.read_exact(gray);
    }
    if length == 0 || length % 3 != 0 || length >= gray.len() {
        return Err(invalid());
    }
    input.read_exact(&mut encoded[..length])?;
    let mut offset = 0;
    for run in encoded[..length].chunks_exact(3) {
        let count = u16::from_le_bytes([run[0], run[1]]) as usize;
        if count == 0 {
            return Err(invalid());
        }
        let end = offset + count;
        gray.get_mut(offset..end).ok_or_else(invalid)?.fill(run[2]);
        offset = end;
    }
    if offset != gray.len() {
        return Err(invalid());
    }
    Ok(())
}

fn audio_until(
    output: &mut Output,
    file: &mut File,
    target: u64,
    queued: &mut u64,
) -> io::Result<()> {
    let mut buffer = [0; 4096];
    while *queued < target {
        let count = (target - *queued).min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..count])?;
        output.write(buffer[..count].as_chunks::<2>().0.iter().copied())?;
        *queued += count as u64;
    }
    Ok(())
}

fn cancelled() -> io::Result<bool> {
    while let Some(event) = gui::poll_event()? {
        if matches!(
            event,
            gui::Event::Key {
                scan_code: 1,
                pressed: true,
                ..
            }
        ) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn play() -> io::Result<()> {
    let mut file = File::open(PATH)?;
    let video = Video::read(&mut file)?;
    let mut input = BufReader::new(file.take(video.audio_offset - HEADER));
    let display = gui::display()?;
    let scale = (display.width / video.width).min(display.height / video.height);
    if scale == 0 {
        return Err(invalid());
    }
    let width = video.width * scale;
    let height = video.height * scale;
    let (x, y) = ((display.width - width) / 2, (display.height - height) / 2);
    let mut pixels = vec![0; gui::MAX_BLIT_PIXELS];
    let clear_rows = (gui::MAX_BLIT_PIXELS / display.width as usize) as u32;
    for row in (0..display.height).step_by(clear_rows as usize) {
        let rows = clear_rows.min(display.height - row);
        gui::blit(
            0,
            row,
            display.width,
            rows,
            &pixels[..(rows * display.width) as usize],
        )?;
    }
    let count = (video.width * video.height) as usize;
    let (mut gray, mut encoded) = (vec![0; count], vec![0; count]);
    let mut pcm = File::open(PATH)?;
    pcm.seek(SeekFrom::Start(video.audio_offset))?;
    let mut audio = Output::open(video.rate, true)?;
    let target = |millis: u64| (millis * u64::from(video.rate) / 1000 * 2).min(video.audio_bytes);
    let mut queued = 0;
    audio_until(&mut audio, &mut pcm, target(AUDIO_LEAD), &mut queued)?;
    audio.start()?;
    println!("bad-apple: playing {} frames", video.frames);
    let start = Instant::now();
    let rows_per_blit = (gui::MAX_BLIT_PIXELS / width as usize) as u32;
    for index in 0..video.frames {
        let target_frame =
            Duration::from_nanos(u64::from(index) * 1_000_000_000 / u64::from(video.fps));
        while start.elapsed() < target_frame {
            if cancelled()? {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(2));
        }
        if cancelled()? {
            return Ok(());
        }
        let elapsed = start.elapsed();
        audio_until(
            &mut audio,
            &mut pcm,
            target(elapsed.as_millis() as u64 + AUDIO_LEAD),
            &mut queued,
        )?;
        frame(&mut input, &mut gray, &mut encoded)?;
        let due = (elapsed.as_nanos() * u128::from(video.fps) / 1_000_000_000) as u32;
        if due > index && index + 1 < video.frames {
            continue;
        }
        for row in (0..height).step_by(rows_per_blit as usize) {
            let rows = rows_per_blit.min(height - row);
            let stripe = &mut pixels[..(width * rows) as usize];
            for (line, pixels) in stripe.chunks_exact_mut(width as usize).enumerate() {
                let source = ((row + line as u32) / scale * video.width) as usize;
                for (column, pixel) in pixels.iter_mut().enumerate() {
                    *pixel = u32::from(gray[source + column / scale as usize]) * 0x010101;
                }
            }
            gui::blit(x, y + row, width, rows, stripe)?;
        }
    }
    audio_until(&mut audio, &mut pcm, video.audio_bytes, &mut queued)?;
    audio.finish()?;
    println!("bad-apple: playback complete");
    Ok(())
}

fn main() -> ExitCode {
    match play() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("bad-apple: {error}");
            ExitCode::FAILURE
        }
    }
}
