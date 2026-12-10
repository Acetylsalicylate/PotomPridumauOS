use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    match echo() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("echo: {error}");
            ExitCode::FAILURE
        }
    }
}

fn echo() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    let newline = args.next_if(|arg| arg == "-n").is_none();
    let mut output = io::stdout().lock();
    for (index, arg) in args.enumerate() {
        if index != 0 {
            output.write_all(b" ")?;
        }
        output.write_all(arg.as_encoded_bytes())?;
    }
    if newline {
        output.write_all(b"\n")?;
    }
    output.flush()
}
