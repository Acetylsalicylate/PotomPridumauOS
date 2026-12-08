use std::alloc::{GlobalAlloc, Layout, System};
use std::env;
use std::io::{self, Write};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn main() {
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
    assert!(Vec::<u8>::new().try_reserve_exact(1024 * 1024).is_err());

    assert_eq!(thread::available_parallelism().unwrap().get(), 1);
    thread::sleep(Duration::ZERO);
    for delay in [Duration::from_nanos(1), Duration::from_millis(25)] {
        let start = Instant::now();
        thread::sleep(delay);
        let elapsed = start.elapsed();
        assert!(elapsed >= delay, "sleep returned after {elapsed:?}");
        println!("std: slept for {elapsed:?} (requested {delay:?})");
    }

    let arguments: Vec<_> = env::args().collect();
    println!("std: argv={arguments:?}");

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
