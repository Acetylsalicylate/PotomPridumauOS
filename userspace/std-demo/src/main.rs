use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{self, Write};
use std::time::Instant;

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
}
