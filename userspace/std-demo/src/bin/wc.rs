use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    match wc() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("wc: {error}");
            ExitCode::FAILURE
        }
    }
}

fn wc() -> io::Result<bool> {
    let mut selected = [false; 3];
    let mut parse_options = true;
    let mut paths = Vec::new();
    for arg in std::env::args_os().skip(1) {
        match arg.as_encoded_bytes() {
            b"--" if parse_options => parse_options = false,
            [b'-', flags @ ..] if parse_options && !flags.is_empty() => {
                for flag in flags {
                    match flag {
                        b'l' => selected[0] = true,
                        b'w' => selected[1] = true,
                        b'c' => selected[2] = true,
                        _ => return usage(),
                    }
                }
            }
            _ => paths.push(arg),
        }
    }
    if paths.is_empty() {
        return usage();
    }
    if !selected.contains(&true) {
        selected.fill(true);
    }

    let mut totals = [0; 3];
    let mut success = true;
    let mut output = io::stdout().lock();
    for path in &paths {
        match File::open(path).and_then(count) {
            Ok(counts) => {
                for (total, count) in totals.iter_mut().zip(counts) {
                    *total += count;
                }
                print_counts(&mut output, selected, counts, path.as_encoded_bytes())?;
            }
            Err(error) => {
                eprintln!("wc: {}: {error}", Path::new(path).display());
                success = false;
            }
        }
    }
    if paths.len() > 1 {
        print_counts(&mut output, selected, totals, b"total")?;
    }
    output.flush()?;
    Ok(success)
}

fn usage() -> io::Result<bool> {
    eprintln!("usage: wc [-lwc] [--] FILE ...");
    Ok(false)
}

fn count(mut input: impl Read) -> io::Result<[u64; 3]> {
    let mut counts = [0; 3];
    let mut in_word = false;
    let mut buffer = [0; 4096];
    loop {
        let size = input.read(&mut buffer)?;
        if size == 0 {
            return Ok(counts);
        }
        counts[2] += size as u64;
        for &byte in &buffer[..size] {
            let whitespace = matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
            counts[0] += u64::from(byte == b'\n');
            counts[1] += u64::from(!whitespace && !in_word);
            in_word = !whitespace;
        }
    }
}

fn print_counts(
    output: &mut impl Write,
    selected: [bool; 3],
    counts: [u64; 3],
    name: &[u8],
) -> io::Result<()> {
    for (enabled, count) in selected.into_iter().zip(counts) {
        if enabled {
            write!(output, "{count} ")?;
        }
    }
    output.write_all(name)?;
    output.write_all(b"\n")
}
