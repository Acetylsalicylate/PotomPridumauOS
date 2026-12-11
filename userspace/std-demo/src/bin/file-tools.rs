//! Small file utilities sharing one executable image in the boot filesystem.
use std::collections::VecDeque;
use std::env;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::process::ExitCode;

fn invalid(usage: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, usage)
}

fn main() -> ExitCode {
    let mut args = env::args();
    let path = args.next().unwrap_or_default();
    let name = Path::new(&path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let args: Vec<_> = args.collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let result = match (name, args.as_slice()) {
        ("tail", ["-n", count, path]) => count
            .parse::<usize>()
            .map_err(|_| invalid("usage: tail [-n COUNT] FILE"))
            .and_then(|count| tail(path, count)),
        ("tail", [path]) => tail(path, 10),
        ("grep", ["-n", pattern, path]) => grep(path, pattern, true),
        ("grep", [pattern, path]) => grep(path, pattern, false),
        ("sort" | "uniq", [path]) => order(path, name == "sort"),
        ("stat", [path, rest @ ..]) => stat(path, rest),
        _ => Err(invalid(match name {
            "tail" => "usage: tail [-n COUNT] FILE",
            "grep" => "usage: grep [-n] PATTERN FILE",
            "sort" => "usage: sort FILE",
            "uniq" => "usage: uniq FILE",
            "stat" => "usage: stat PATH ...",
            _ => "available as tail, grep, sort, uniq or stat",
        })),
    };
    match result {
        Ok(status) => ExitCode::from(status),
        Err(error) => {
            eprintln!("{name}: {error}");
            ExitCode::from(2)
        }
    }
}

fn tail(path: &str, count: usize) -> io::Result<u8> {
    let mut input = BufReader::new(File::open(path)?);
    if count == 0 {
        return Ok(0);
    }
    let mut lines = VecDeque::new();
    let mut line = Vec::new();
    while input.read_until(b'\n', &mut line)? != 0 {
        if lines.len() == count {
            let mut reusable: Vec<u8> = lines.pop_front().unwrap();
            reusable.clear();
            lines.push_back(std::mem::replace(&mut line, reusable));
        } else {
            lines.push_back(std::mem::take(&mut line));
        }
    }
    let mut output = io::stdout().lock();
    for line in lines {
        output.write_all(&line)?;
    }
    output.flush()?;
    Ok(0)
}

fn grep(path: &str, needle: &str, numbers: bool) -> io::Result<u8> {
    let mut output = io::stdout().lock();
    let mut matched = false;
    for (number, line) in BufReader::new(File::open(path)?).lines().enumerate() {
        let line = line?;
        if line.contains(needle) {
            matched = true;
            if numbers {
                write!(output, "{}:", number + 1)?;
            }
            writeln!(output, "{line}")?;
        }
    }
    output.flush()?;
    Ok(u8::from(!matched))
}

fn order(path: &str, sort: bool) -> io::Result<u8> {
    let input = BufReader::new(File::open(path)?);
    let mut output = io::stdout().lock();
    if sort {
        let mut lines = input.lines().collect::<io::Result<Vec<_>>>()?;
        lines.sort_unstable();
        for line in lines {
            writeln!(output, "{line}")?;
        }
    } else {
        let mut previous = None;
        for line in input.lines() {
            let line = line?;
            if previous.as_ref() != Some(&line) {
                writeln!(output, "{line}")?;
                previous = Some(line);
            }
        }
    }
    output.flush()?;
    Ok(0)
}

fn stat(first: &str, rest: &[&str]) -> io::Result<u8> {
    let mut output = io::stdout().lock();
    let mut failed = false;
    for path in std::iter::once(first).chain(rest.iter().copied()) {
        match fs::metadata(path) {
            Ok(meta) => writeln!(
                output,
                "{}: {}, {} bytes, {}",
                path,
                if meta.is_dir() { "directory" } else { "file" },
                meta.len(),
                if meta.permissions().readonly() {
                    "read-only"
                } else {
                    "writable"
                },
            )?,
            Err(error) => {
                failed = true;
                eprintln!("stat: {path}: {error}");
            }
        }
    }
    output.flush()?;
    Ok(u8::from(failed))
}
