use std::arch::asm;
use std::io::{self, Read, Write};
use std::os::potompridumau;
use std::path::Path;
use std::{env, fs};

#[path = "../../src/fs_abi.rs"]
#[allow(dead_code)]
mod abi;

pub(crate) fn run() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut line = Vec::new();
    let mut player = Player {
        managed: potompridumau::pid().is_ok(),
        child: None,
    };
    println!("Filesystem shell. Type help for commands.");
    loop {
        print!("{}> ", env::current_dir()?.display());
        io::stdout().flush()?;
        line.clear();
        let Some(complete) = read_line(&mut input, &mut line)? else {
            sync_if_mounted()?;
            return Ok(());
        };
        if !complete {
            eprintln!("shell: command is too long");
            continue;
        }
        let Some(words) = std::str::from_utf8(&line).ok().and_then(words) else {
            eprintln!("shell: invalid UTF-8, unfinished quote, or unfinished escape");
            continue;
        };
        match command(&words, &mut player) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => eprintln!("{}: {error}", words[0]),
        }
    }
}

fn read_line(input: &mut impl Read, line: &mut Vec<u8>) -> io::Result<Option<bool>> {
    let mut output = io::stdout().lock();
    let mut byte = [0];
    let mut too_long = false;
    while input.read(&mut byte)? != 0 {
        match byte[0] {
            b'\n' => {
                output.write_all(b"\n")?;
                return Ok(Some(!too_long));
            }
            _ if too_long => {}
            0x08 | 0x7f => {
                if let Some(last) = line.pop() {
                    if last & 0xc0 == 0x80 {
                        while line.last().is_some_and(|part| part & 0xc0 == 0x80) {
                            line.pop();
                        }
                        if line.last().is_some_and(|part| part & 0xc0 == 0xc0) {
                            line.pop();
                        }
                    }
                    output.write_all(b"\x08 \x08")?;
                    output.flush()?;
                }
            }
            control if control.is_ascii_control() && control != b'\t' => {}
            _ if line.len() == 4096 => too_long = true,
            character => {
                line.push(character);
                output.write_all(&byte)?;
                output.flush()?;
            }
        }
    }
    Ok((!line.is_empty()).then_some(!too_long))
}

fn words(line: &str) -> Option<Vec<String>> {
    let mut result = Vec::new();
    let mut token = String::new();
    let mut quoted = None;
    let mut token_started = false;
    let mut escaped = false;

    for ch in line.trim_end_matches('\n').chars() {
        if escaped {
            token.push(ch);
            escaped = false;
        } else if quoted == Some(ch) {
            quoted = None;
        } else if ch == '\\' && quoted != Some('\'') {
            escaped = true;
            token_started = true;
        } else if quoted.is_some() {
            token.push(ch);
        } else if ch == '\'' || ch == '"' {
            quoted = Some(ch);
            token_started = true;
        } else if ch.is_ascii_whitespace() {
            if token_started {
                result.push(std::mem::take(&mut token));
                token_started = false;
            }
        } else {
            token_started = true;
            token.push(ch);
        }
    }
    if quoted.is_some() || escaped {
        return None;
    }
    if token_started {
        result.push(token);
    }
    Some(result)
}

fn command(words: &[String], player: &mut Player) -> io::Result<bool> {
    let args: Vec<_> = words.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => {}
        ["help"] => {
            println!("ls [PATH]     pwd             cd PATH");
            println!("cat FILE      cp SRC DST      mv SRC DST");
            println!("mkdir DIR     rmdir DIR       rm FILE");
            println!("touch FILE    write FILE TEXT append FILE TEXT");
            println!("truncate FILE LENGTH          sync       exit");
            println!("echo [-n] [TEXT ...]   wc [-lwc] FILE ...");
            println!("head [-n COUNT] FILE ...   tail [-n COUNT] FILE");
            println!("grep [-n] PATTERN FILE     stat PATH ...");
            println!("sort FILE     uniq FILE     kilo FILE");
            println!("play [MP3/WAV]    stop");
            println!("postman list | installed | info NAME | -i [-c] NAME | -r NAME");
            println!("ld [-e ENTRY] [-o FILE] OBJECT...");
            println!("Optional development tools: lua, micropython, slimcc, as");
        }
        ["play"] => player.play("/music/snp1.mp3")?,
        ["play", path] => player.play(path)?,
        ["stop"] => player.stop()?,
        ["cd", path] => env::set_current_dir(path)?,
        ["ls"] => ls(".")?,
        ["ls", path] => ls(path)?,
        ["cat", path] => cat(path)?,
        ["mkdir", path] => fs::create_dir(path)?,
        ["rmdir", path] => fs::remove_dir(path)?,
        ["rm", path] => fs::remove_file(path)?,
        ["mv", old, new] => fs::rename(old, new)?,
        ["cp", old, new] => {
            fs::copy(old, new)?;
        }
        ["touch", path] => {
            fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(path)?;
        }
        [operation @ ("write" | "append"), path, text @ ..] => {
            let mut file = if *operation == "append" {
                fs::OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open(path)?
            } else {
                fs::File::create(path)?
            };
            writeln!(file, "{}", text.join(" "))?;
        }
        ["truncate", path, size] => {
            let size = size.parse().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "expected a byte count")
            })?;
            fs::OpenOptions::new()
                .write(true)
                .open(path)?
                .set_len(size)?;
        }
        ["sync"] => sync()?,
        ["exit"] => {
            sync_if_mounted()?;
            return Ok(true);
        }
        [name, arguments @ ..] => {
            let path = if name.contains('/') {
                Path::new(name).to_path_buf()
            } else {
                let builtin = Path::new("/bin").join(name);
                if builtin.try_exists()? {
                    builtin
                } else {
                    Path::new("/data/bin").join(name)
                }
            };
            // Flush the prompt and any previous output before entering the child.
            io::stdout().flush()?;
            match potompridumau::run(&path, arguments)? {
                Some(0) => {}
                Some(status) => eprintln!("{name}: exited with status {status}"),
                None => eprintln!("{name}: terminated by a fault"),
            }
        }
    }
    Ok(false)
}

struct Player {
    managed: bool,
    child: Option<u32>,
}

impl Player {
    fn running(&mut self) -> io::Result<Option<u32>> {
        if let Some(pid) = self.child
            && potompridumau::try_wait(pid)?.is_some()
        {
            self.child = None;
        }
        Ok(self.child)
    }

    fn play(&mut self, path: &str) -> io::Result<()> {
        if !self.managed {
            return crate::audio::play(path);
        }
        if self.running()?.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::ResourceBusy,
                "use stop before starting another track",
            ));
        }
        self.child = Some(potompridumau::spawn(
            Path::new("/bin/std-demo"),
            &["--play", path],
        )?);
        Ok(())
    }

    fn stop(&mut self) -> io::Result<()> {
        if let Some(pid) = self.running()? {
            potompridumau::terminate(pid)?;
            potompridumau::wait(pid)?;
            self.child = None;
            println!("Playback stopped");
        } else {
            println!("No track playing");
        }
        Ok(())
    }
}

fn cat(path: &str) -> io::Result<()> {
    let mut file = fs::File::open(path)?;
    let mut output = io::stdout().lock();
    let mut buffer = [0; 4096];
    let mut last = b'\n';
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count])?;
        last = buffer[count - 1];
    }
    if last != b'\n' {
        output.write_all(b"\n")?;
    }
    output.flush()
}

fn ls(path: &str) -> io::Result<()> {
    let path = Path::new(path);
    if !fs::metadata(path)?.is_dir() {
        println!("{}", path.display());
        return Ok(());
    }
    for child in fs::read_dir(path)? {
        let child = child?;
        let marker = if child.file_type()?.is_dir() { "/" } else { "" };
        println!("{}{marker}", child.file_name().to_string_lossy());
    }
    Ok(())
}

fn sync() -> io::Result<()> {
    let result: i64;
    unsafe {
        asm!("int 0x80", inlateout("rax") abi::SYNC_VOLUME as i64 => result);
    }
    if result < 0 {
        return Err(io::Error::from_raw_os_error(-result as i32));
    }
    Ok(())
}

fn sync_if_mounted() -> io::Result<()> {
    match sync() {
        Err(error) if error.raw_os_error() == Some(19) => Ok(()),
        result => result,
    }
}
