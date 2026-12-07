use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{self, Write};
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

    let start = Instant::now();
    let elapsed = (0..1_000_000)
        .map(|_| start.elapsed())
        .find(|elapsed| !elapsed.is_zero())
        .expect("PIT clock did not advance");
    println!("std: monotonic clock advanced by {elapsed:?}");

    let arguments: Vec<_> = std::env::args().collect();
    println!("std: argv={arguments:?}");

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
