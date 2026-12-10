use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::args_os().nth(1).is_some() {
        eprintln!("usage: pwd");
        return ExitCode::FAILURE;
    }
    match print_directory() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pwd: {error}");
            ExitCode::FAILURE
        }
    }
}

fn print_directory() -> io::Result<()> {
    let directory = std::env::current_dir()?;
    let mut output = io::stdout().lock();
    output.write_all(directory.as_os_str().as_encoded_bytes())?;
    output.write_all(b"\n")?;
    output.flush()
}
