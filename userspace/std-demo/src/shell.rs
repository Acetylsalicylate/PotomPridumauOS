use std::arch::asm;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::potompridumau;
use std::path::Path;
use std::{env, fs};

const MAX_LINE: usize = 4096;
const HISTORY_LIMIT: usize = 128;
const HISTORY_FILE: &str = "/data/.shell_history";
const COMMANDS: &[&str] = &[
    "help", "history", "play", "video", "edit", "stop", "cd", "ls", "cat", "mkdir", "rmdir", "rm",
    "mv", "cp", "touch", "write", "append", "truncate", "sync", "exit",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum HistoryMode {
    On,
    Off,
    Unrecorded,
}

struct History {
    entries: VecDeque<String>,
    mode: HistoryMode,
}

impl History {
    fn load() -> Self {
        let mut entries: VecDeque<String> = fs::read_to_string(HISTORY_FILE)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        while entries.len() > HISTORY_LIMIT {
            entries.pop_front();
        }
        Self {
            entries,
            mode: HistoryMode::On,
        }
    }
}

#[path = "../../src/fs_abi.rs"]
#[allow(dead_code)]
mod abi;

pub(crate) fn run() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut line = Vec::new();
    let mut history = History::load();
    let mut player = Player {
        managed: potompridumau::pid().is_ok(),
        child: None,
    };
    println!("Filesystem shell. Type help for commands.");
    loop {
        let prompt = format!("{}> ", env::current_dir()?.display());
        print!("{prompt}");
        io::stdout().flush()?;
        line.clear();
        let Some(complete) = read_line(&mut input, &mut line, &mut history, &prompt)? else {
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
        if !words.is_empty() && words[0] != "history" && history.mode != HistoryMode::Off {
            let command = String::from_utf8_lossy(&line).trim().to_owned();
            if history.entries.back() != Some(&command) {
                let full = history.entries.len() == HISTORY_LIMIT;
                if full {
                    history.entries.pop_front();
                }
                history.entries.push_back(command.clone());
                if history.mode == HistoryMode::On {
                    let result = if full {
                        write_history(&history.entries)
                    } else {
                        append_history(&command)
                    };
                    if let Err(error) = result {
                        eprintln!("history: could not save: {error}");
                    }
                }
            }
        }
        match command(&words, &mut player, &mut history) {
            Ok(true) => {
                sync_if_mounted()?;
                return Ok(());
            }
            Ok(false) => {}
            Err(error) => eprintln!("{}: {error}", words[0]),
        }
    }
}

fn read_line(
    input: &mut impl Read,
    line: &mut Vec<u8>,
    history: &History,
    prompt: &str,
) -> io::Result<Option<bool>> {
    let mut output = io::stdout().lock();
    let mut byte = [0];
    let mut too_long = false;
    let mut cursor = 0;
    let mut history_index = history.entries.len();
    let mut draft = None;
    while input.read(&mut byte)? != 0 {
        match byte[0] {
            b'\n' => {
                output.write_all(b"\n")?;
                return Ok(Some(!too_long));
            }
            b'\t' if !too_long => {
                complete_line(line, &mut cursor, &mut output, prompt)?;
                history_index = history.entries.len();
                draft = None;
            }
            0x1b => {
                let key = read_escape(input)?;
                match key.as_deref() {
                    Some("[A") if history.mode != HistoryMode::Off && history_index > 0 => {
                        if history_index == history.entries.len() {
                            draft = Some(line.clone());
                        }
                        history_index -= 1;
                        let old_len = line.len();
                        *line = history.entries[history_index].as_bytes().to_vec();
                        cursor = line.len();
                        redraw(
                            &mut output,
                            prompt,
                            line,
                            cursor,
                            old_len.saturating_sub(line.len()),
                        )?;
                    }
                    Some("[B")
                        if history.mode != HistoryMode::Off
                            && history_index < history.entries.len() =>
                    {
                        history_index += 1;
                        let old_len = line.len();
                        *line = if history_index == history.entries.len() {
                            draft.take().unwrap_or_default()
                        } else {
                            history.entries[history_index].as_bytes().to_vec()
                        };
                        cursor = line.len();
                        redraw(
                            &mut output,
                            prompt,
                            line,
                            cursor,
                            old_len.saturating_sub(line.len()),
                        )?;
                    }
                    Some("[D") => cursor = previous_boundary(line, cursor),
                    Some("[C") => cursor = next_boundary(line, cursor),
                    Some("[H") | Some("[1~") => cursor = 0,
                    Some("[F") | Some("[4~") => cursor = line.len(),
                    Some("[3~") if cursor < line.len() => {
                        let end = next_boundary(line, cursor);
                        line.drain(cursor..end);
                        redraw(&mut output, prompt, line, cursor, end - cursor)?;
                    }
                    _ => {}
                }
                if matches!(
                    key.as_deref(),
                    Some("[D" | "[C" | "[H" | "[1~" | "[F" | "[4~")
                ) {
                    move_cursor(&mut output, prompt, line, cursor)?;
                }
            }
            0x12 if history.mode != HistoryMode::Off => {
                reverse_search(input, line, &mut cursor, history, prompt, &mut output)?;
                history_index = history.entries.len();
                draft = None;
            }
            0x08 | 0x7f if cursor > 0 => {
                let start = previous_boundary(line, cursor);
                let removed = cursor - start;
                line.drain(start..cursor);
                cursor = start;
                redraw(&mut output, prompt, line, cursor, removed)?;
            }
            0x08 | 0x7f | 0x04 => {}
            control if control.is_ascii_control() => {}
            character if !too_long && line.len() < MAX_LINE => {
                if cursor == line.len() {
                    // Echoing a long compiler command over serial should be linear.
                    line.push(character);
                    cursor += 1;
                    output.write_all(&byte)?;
                    output.flush()?;
                } else {
                    line.insert(cursor, character);
                    cursor += 1;
                    redraw(&mut output, prompt, line, cursor, 0)?;
                }
            }
            _ => too_long = true,
        }
    }
    Ok((!line.is_empty()).then_some(!too_long))
}

fn read_escape(input: &mut impl Read) -> io::Result<Option<String>> {
    let mut sequence = Vec::new();
    let mut byte = [0];
    while sequence.len() < 8 && input.read(&mut byte)? != 0 {
        sequence.push(byte[0]);
        if (0x40..=0x7e).contains(&byte[0]) {
            return Ok(String::from_utf8(sequence).ok());
        }
    }
    Ok(None)
}

fn reverse_search(
    input: &mut impl Read,
    line: &mut Vec<u8>,
    cursor: &mut usize,
    history: &History,
    prompt: &str,
    output: &mut impl Write,
) -> io::Result<()> {
    let original = line.clone();
    let mut query = Vec::new();
    let mut before = history.entries.len();
    let mut found;
    let mut display_len = prompt.chars().count() + String::from_utf8_lossy(line).chars().count();
    let mut cancelled = false;
    let mut byte = [0];
    loop {
        let query_text = String::from_utf8_lossy(&query);
        found = history
            .entries
            .iter()
            .take(before)
            .rposition(|entry| entry.contains(query_text.as_ref()));
        let matched = found
            .map(|index| history.entries[index].as_str())
            .unwrap_or("(no match)");
        let display = format!("{prompt}(reverse-i-search)`{query_text}': {matched}");
        output.write_all(b"\r")?;
        output.write_all(display.as_bytes())?;
        for _ in display.chars().count()..display_len {
            output.write_all(b" ")?;
        }
        output.flush()?;
        display_len = display.chars().count();
        if input.read(&mut byte)? == 0 {
            *line = original;
            *cursor = line.len();
            return Ok(());
        }
        match byte[0] {
            b'\n' => break,
            0x07 => {
                cancelled = true;
                break;
            }
            0x12 => {
                if let Some(index) = found {
                    before = index;
                }
            }
            0x08 | 0x7f if !query.is_empty() => {
                let start = previous_boundary(&query, query.len());
                query.truncate(start);
                before = history.entries.len();
            }
            control if control.is_ascii_control() => {}
            character => {
                query.push(character);
                before = history.entries.len();
            }
        }
    }
    if cancelled {
        *line = original;
    } else if let Some(index) = found {
        *line = history.entries[index].as_bytes().to_vec();
    } else {
        *line = original;
    }
    *cursor = line.len();
    let visible_len = prompt.chars().count() + String::from_utf8_lossy(line).chars().count();
    redraw(
        output,
        prompt,
        line,
        *cursor,
        display_len.saturating_sub(visible_len),
    )?;
    Ok(())
}

fn append_history(command: &str) -> io::Result<()> {
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(HISTORY_FILE);
    let mut file = match file {
        Ok(file) => file,
        Err(error) if error.raw_os_error() == Some(19) => return Ok(()),
        Err(error) => return Err(error),
    };
    match writeln!(file, "{command}") {
        Err(error) if error.raw_os_error() == Some(19) => Ok(()),
        result => result,
    }
}

fn write_history(history: &VecDeque<String>) -> io::Result<()> {
    let mut contents = String::new();
    for command in history {
        contents.push_str(command);
        contents.push('\n');
    }
    match fs::write(HISTORY_FILE, contents) {
        Err(error) if error.raw_os_error() == Some(19) => Ok(()),
        result => result,
    }
}

fn history_command(arguments: &[String], history: &mut History) -> io::Result<()> {
    match arguments {
        [] => {
            for (index, command) in history.entries.iter().enumerate() {
                println!("{:>3}  {command}", index + 1);
            }
            println!(
                "History mode: {}",
                match history.mode {
                    HistoryMode::On => "on",
                    HistoryMode::Off => "off",
                    HistoryMode::Unrecorded => "uo",
                }
            );
        }
        [operation] if operation == "purge" => {
            history.entries.clear();
            match fs::remove_file(HISTORY_FILE) {
                Ok(()) => {}
                Err(error)
                    if error.kind() == io::ErrorKind::NotFound
                        || error.raw_os_error() == Some(19) => {}
                Err(error) => return Err(error),
            }
            println!("History purged");
        }
        [operation, count] if operation == "last" => {
            let count = count.parse::<usize>().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "usage: history last N")
            })?;
            for _ in 0..count.min(history.entries.len()) {
                history.entries.pop_back();
            }
            write_history(&history.entries)?;
            println!("Removed the last {count} history entries");
        }
        [operation] if operation == "on" => {
            history.mode = HistoryMode::On;
            write_history(&history.entries)?;
            println!("History enabled and saved to {HISTORY_FILE}");
        }
        [operation] if operation == "off" => {
            history.mode = HistoryMode::Off;
            println!("History disabled");
        }
        [operation] if operation == "uo" => {
            history.mode = HistoryMode::Unrecorded;
            println!("History enabled for this session only");
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "usage: history [purge | last N | on | off | uo]",
            ));
        }
    }
    Ok(())
}

fn previous_boundary(line: &[u8], cursor: usize) -> usize {
    let mut index = cursor.saturating_sub(1);
    while index > 0 && line[index] & 0xc0 == 0x80 {
        index -= 1;
    }
    index
}

fn next_boundary(line: &[u8], cursor: usize) -> usize {
    let mut index = (cursor + 1).min(line.len());
    while index < line.len() && line[index] & 0xc0 == 0x80 {
        index += 1;
    }
    index
}

fn redraw(
    output: &mut impl Write,
    prompt: &str,
    line: &[u8],
    cursor: usize,
    erased: usize,
) -> io::Result<()> {
    output.write_all(b"\r")?;
    output.write_all(prompt.as_bytes())?;
    output.write_all(line)?;
    for _ in 0..erased {
        output.write_all(b" ")?;
    }
    output.write_all(b"\x08".repeat(erased + line.len() - cursor).as_slice())?;
    output.flush()
}

fn move_cursor(
    output: &mut impl Write,
    prompt: &str,
    line: &[u8],
    cursor: usize,
) -> io::Result<()> {
    output.write_all(b"\r")?;
    output.write_all(prompt.as_bytes())?;
    output.write_all(&line[..cursor])?;
    output.flush()
}

fn complete_line(
    line: &mut Vec<u8>,
    cursor: &mut usize,
    output: &mut impl Write,
    prompt: &str,
) -> io::Result<()> {
    let before = std::str::from_utf8(&line[..*cursor]).unwrap_or("");
    let token_start = before
        .rfind(char::is_whitespace)
        .map_or(0, |index| index + 1);
    let prefix = &before[token_start..];
    let preceding = words(&before[..token_start]).unwrap_or_default();
    let mut candidates = if preceding.is_empty() {
        command_names()
            .into_iter()
            .filter(|name| name.starts_with(prefix))
            .collect()
    } else if preceding.len() == 1 && preceding[0] == "postman" {
        ["list", "installed", "info", "-i", "-r"]
            .into_iter()
            .filter(|name| name.starts_with(prefix))
            .map(str::to_owned)
            .collect()
    } else if preceding.len() == 1 && preceding[0] == "history" {
        ["purge", "last", "on", "off", "uo"]
            .into_iter()
            .filter(|name| name.starts_with(prefix))
            .map(str::to_owned)
            .collect()
    } else if preceding.first().is_some_and(|word| word == "postman")
        && matches!(
            preceding.get(1).map(String::as_str),
            Some("info" | "-i" | "-r")
        )
    {
        let root = if preceding[1] == "-r" {
            "/data/postman"
        } else {
            "/packages"
        };
        package_candidates(root, prefix)
    } else if preceding.len() == 1 && matches!(preceding[0].as_str(), "wc" | "tail" | "grep" | "ld")
    {
        options_for(&preceding[0])
            .iter()
            .copied()
            .filter(|name| name.starts_with(prefix))
            .map(str::to_owned)
            .collect()
    } else {
        path_candidates(prefix)
    };
    candidates.sort();
    candidates.dedup();
    if candidates.is_empty() {
        return Ok(());
    }
    if candidates.len() == 1 {
        let mut completion = candidates.remove(0);
        let directory = completion.ends_with('/');
        if !directory {
            completion.push(' ');
        }
        line.splice(token_start..*cursor, completion.bytes());
        *cursor = token_start + completion.len();
        return redraw(output, prompt, line, *cursor, 0);
    }
    let common = common_prefix(&candidates);
    if common.len() > prefix.len() {
        line.splice(token_start..*cursor, common.bytes());
        *cursor = token_start + common.len();
    } else {
        output.write_all(b"\n")?;
        for candidate in candidates {
            writeln!(output, "{candidate}")?;
        }
    }
    redraw(output, prompt, line, *cursor, 0)
}

fn command_names() -> Vec<String> {
    let mut names: Vec<String> = COMMANDS.iter().map(|name| (*name).to_owned()).collect();
    for dir in ["/bin", "/data/bin"] {
        if let Ok(entries) = fs::read_dir(dir) {
            names.extend(
                entries
                    .flatten()
                    .filter_map(|entry| entry.file_name().into_string().ok()),
            );
        }
    }
    names.sort();
    names.dedup();
    names
}

fn options_for(command: &str) -> &'static [&'static str] {
    match command {
        "wc" => &["-l", "-w", "-c"],
        "tail" => &["-n"],
        "grep" => &["-n"],
        "ld" => &["-e", "-o"],
        _ => &[],
    }
}

fn path_candidates(prefix: &str) -> Vec<String> {
    let path = Path::new(prefix);
    let (parent, name) = if prefix.ends_with('/') {
        (path, "")
    } else {
        (
            path.parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(prefix),
        )
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let filename = entry.file_name().into_string().ok()?;
            if !filename.starts_with(name) {
                return None;
            }
            let mut candidate = if parent == Path::new(".") {
                filename
            } else {
                parent.join(filename).to_string_lossy().into_owned()
            };
            if entry.file_type().ok()?.is_dir() {
                candidate.push('/');
            }
            Some(candidate)
        })
        .collect()
}

fn package_candidates(root: &str, prefix: &str) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            (name.starts_with(prefix) && entry.file_type().ok()?.is_dir()).then_some(name)
        })
        .collect()
}

fn common_prefix(candidates: &[String]) -> String {
    let Some(first) = candidates.first() else {
        return String::new();
    };
    let length = candidates.iter().skip(1).fold(first.len(), |length, item| {
        first.as_bytes()[..length]
            .iter()
            .zip(item.as_bytes())
            .take_while(|(left, right)| left == right)
            .count()
    });
    let mut length = length;
    while !first.is_char_boundary(length) {
        length -= 1;
    }
    first[..length].to_owned()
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

fn command(words: &[String], player: &mut Player, history: &mut History) -> io::Result<bool> {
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
            println!("edit FILE     video [-fs] FILE   (desktop)");
            println!("postman list | installed | info NAME | -i [-c] NAME | -r NAME");
            println!("ld [-e ENTRY] [-o FILE] OBJECT...");
            println!("history [purge | last N | on | off | uo]");
            println!("Optional development tools: lua, micropython, slimcc, as");
        }
        ["history", ..] => history_command(&words[1..], history)?,
        ["edit", path] => {
            let file = fs::canonicalize(path)?;
            std_demo::desktop::request_file(std_demo::desktop::EDITOR, &file)?;
        }
        ["video", path] | ["video", "-fs", path] => {
            let desktop = potompridumau::parent_pid()?
                .ok_or_else(|| io::Error::other("video requires the desktop"))?;
            fs::metadata(if args.len() == 3 {
                "/bin/ffplay"
            } else {
                "/bin/desktop-player"
            })?;
            let file = fs::canonicalize(path)?;
            let mut request = vec![std_demo::desktop::PLAY_VIDEO, u8::from(args.len() == 3)];
            request.extend_from_slice(file.as_os_str().as_encoded_bytes());
            potompridumau::ipc::send(desktop, &request)?;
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
