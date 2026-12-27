#![feature(potompridumau_process)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{self, IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, fs};

mod audio;
mod shell;

fn main() {
    let arguments: Vec<_> = env::args().collect();
    if arguments.iter().any(|argument| argument == "--shell") {
        if let Err(error) = shell::run() {
            eprintln!("shell: {error}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(index) = arguments.iter().position(|argument| argument == "--play") {
        let Some(path) = arguments.get(index + 1) else {
            eprintln!("audio: --play needs an MP3 or WAV path");
            std::process::exit(1);
        };
        if let Err(error) = audio::play(path) {
            eprintln!("audio: {path}: {error}");
            std::process::exit(1);
        }
        return;
    }
    let mut values: Vec<_> = (1..=5).map(|value| value * value).collect();
    values.push(36);
    let summary = format!("std: {:?}, sum={}", values, values.iter().sum::<i32>());
    println!("{summary}");
    io::stdout().flush().unwrap();
    eprintln!("std: stderr ready");

    let layout = Layout::from_size_align(4096, 4096).unwrap();
    unsafe {
        let first = System.alloc_zeroed(layout);
        assert!(!first.is_null());
        assert_eq!(first.addr() % 4096, 0);
        assert!(
            std::slice::from_raw_parts(first, 4096)
                .iter()
                .all(|&byte| byte == 0)
        );
        System.dealloc(first, layout);
        let reused = System.alloc(layout);
        assert_eq!(reused, first);
        System.dealloc(reused, layout);
    }
    // Request more than the entire 2 MiB std heap.
    assert!(Vec::<u8>::new().try_reserve_exact(2 * 1024 * 1024 + 1).is_err());

    assert_eq!(thread::available_parallelism().unwrap().get(), 1);
    thread::sleep(Duration::ZERO);
    for delay in [Duration::from_nanos(1), Duration::from_millis(25)] {
        let start = Instant::now();
        thread::sleep(delay);
        let elapsed = start.elapsed();
        assert!(elapsed >= delay, "sleep returned after {elapsed:?}");
        println!("std: slept for {elapsed:?} (requested {delay:?})");
    }

    println!("std: argv={arguments:?}");
    check_filesystem(&arguments);

    let key = "POTOM_STD_DEMO";
    assert!(env::vars_os().next().is_none());
    // Userspace runs a single thread and starts with an empty environment.
    unsafe { env::set_var(key, "first") };
    let snapshot = env::vars();
    unsafe { env::set_var(key, "значение=2") };
    assert_eq!(env::var(key).unwrap(), "значение=2");
    assert_eq!(snapshot.collect::<Vec<_>>(), [(key.into(), "first".into())]);
    unsafe { env::remove_var(key) };
    assert_eq!(env::var(key), Err(env::VarError::NotPresent));
    println!("std: environment checks passed");

    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    println!("std: Unix time={}", now.as_secs());
    let offset = Duration::new(1, 250);
    assert_eq!(
        (UNIX_EPOCH - offset)
            .duration_since(UNIX_EPOCH)
            .unwrap_err()
            .duration(),
        offset
    );

    if arguments.iter().any(|argument| argument == "--read") {
        let stdin = io::stdin();
        let mut line = String::new();
        println!("std: reading COM1 (Ctrl+D to finish)");
        loop {
            line.clear();
            if stdin.read_line(&mut line).unwrap() == 0 {
                break;
            }
            println!("std: stdin={line:?}");
        }
    }
}

fn check_filesystem(arguments: &[String]) {
    assert_eq!(env::current_dir().unwrap(), Path::new("/"));
    assert!(io::stdin().is_terminal());
    assert!(io::stdout().is_terminal());
    assert!(io::stderr().is_terminal());
    assert!(!fs::exists("").unwrap());
    let root: Vec<_> = fs::read_dir("/")
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    println!("std: root filesystem={root:?}");

    let sample = "/examples/hello.txt";
    let requested = arguments
        .windows(2)
        .find(|pair| pair[0] == "--file")
        .map(|pair| pair[1].as_str());
    let Some(path) = requested.or_else(|| fs::exists(sample).unwrap().then_some(sample)) else {
        return;
    };
    let absolute = fs::canonicalize(path).unwrap();
    let parent = absolute.parent().unwrap();
    let name = absolute.file_name().unwrap();
    env::set_current_dir(parent).unwrap();
    assert_eq!(env::current_dir().unwrap(), parent);
    assert_eq!(fs::canonicalize(Path::new(name)).unwrap(), absolute);

    let entry = fs::read_dir(".")
        .unwrap()
        .map(Result::unwrap)
        .find(|entry| entry.file_name() == name)
        .unwrap();
    assert!(entry.file_type().unwrap().is_file());
    let mut file = fs::File::open(entry.path()).unwrap();
    assert!(!file.is_terminal());
    let length = file.metadata().unwrap().len();
    assert_eq!(entry.metadata().unwrap().len(), length);
    let mut clone = file.try_clone().unwrap();
    assert_eq!(file.seek(SeekFrom::End(0)).unwrap(), length);
    assert_eq!(clone.read(&mut [0]).unwrap(), 0);
    clone.rewind().unwrap();
    let total = io::copy(&mut file, &mut io::sink()).unwrap();
    assert_eq!(total, length);
    assert_eq!(
        fs::OpenOptions::new()
            .write(true)
            .open(&absolute)
            .unwrap_err()
            .kind(),
        io::ErrorKind::ReadOnlyFilesystem
    );
    assert_eq!(
        fs::metadata(absolute.join("child")).unwrap_err().kind(),
        io::ErrorKind::NotADirectory
    );
    env::set_current_dir("/").unwrap();
    println!("std: read {total} bytes from {}", absolute.display());
}
