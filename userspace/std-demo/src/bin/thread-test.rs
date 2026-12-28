//! Запуск через параметр загрузки --thread-test или команду /bin/thread-test
//! в терминале рабочего стола.
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

static DROPS: AtomicUsize = AtomicUsize::new(0);
struct Local(Cell<usize>);
impl Drop for Local {
    fn drop(&mut self) {
        DROPS.fetch_add(1, SeqCst);
    }
}
thread_local! {static LOCAL: Local = Local(Cell::new(0));}

#[allow(dead_code)]
#[path = "../../../src/process_abi.rs"]
mod process_abi;

fn check_simd(id: usize) {
    use std::arch::x86_64::{__cpuid, __cpuid_count, _xgetbv};
    let features = __cpuid(1).ecx;
    let avx = features & (3 << 27) == 3 << 27 && unsafe { _xgetbv(0) } & 6 == 6;
    let avx2 = avx && __cpuid_count(7, 0).ebx & (1 << 5) != 0;
    if id == 1 {
        let mode = if avx2 {
            "AVX2"
        } else if avx {
            "AVX"
        } else {
            "SSE"
        };
        println!("threads: SIMD context {mode}");
    }
    for pass in 0..32 {
        let input = [id, pass, !id, !pass];
        let mut output = [0usize; 4];
        // Keep the register live across THREAD_YIELD without a C ABI call.
        unsafe {
            if avx2 {
                std::arch::asm!(
                    "vmovdqu ymm15, [{src}]", "int 0x80", "vpaddq ymm15, ymm15, ymm15",
                    "vmovdqu [{dst}], ymm15",
                    src = in(reg) input.as_ptr(), dst = in(reg) output.as_mut_ptr(),
                    inout("rax") process_abi::THREAD_YIELD => _, out("xmm15") _,
                );
            } else if avx {
                std::arch::asm!(
                    "vmovdqu ymm15, [{src}]", "int 0x80", "vmovdqu [{dst}], ymm15",
                    src = in(reg) input.as_ptr(), dst = in(reg) output.as_mut_ptr(),
                    inout("rax") process_abi::THREAD_YIELD => _, out("xmm15") _,
                );
            } else {
                std::arch::asm!(
                    "movdqu xmm15, [{src}]", "int 0x80", "movdqu [{dst}], xmm15",
                    src = in(reg) input.as_ptr(), dst = in(reg) output.as_mut_ptr(),
                    inout("rax") process_abi::THREAD_YIELD => _, out("xmm15") _,
                );
            }
        }
        let count = if avx { 4 } else { 2 };
        let expected = if avx2 {
            input.map(|x| x.wrapping_mul(2))
        } else {
            input
        };
        assert_eq!(expected[..count], output[..count]);
    }
}

fn main() {
    println!(
        "threads: start, CPUs {}",
        thread::available_parallelism().unwrap()
    );
    static STARTED: AtomicBool = AtomicBool::new(false);
    static STOP: AtomicBool = AtomicBool::new(false);
    // Оба потока крутятся без yield. На одном CPU обмен флагами завершится
    // только в том случае, если таймер вытеснит каждый из них.
    let busy = thread::spawn(|| {
        STARTED.store(true, SeqCst);
        while !STOP.load(SeqCst) {
            std::hint::spin_loop();
        }
    });
    while !STARTED.load(SeqCst) {
        std::hint::spin_loop();
    }
    STOP.store(true, SeqCst);
    busy.join().unwrap();
    println!("threads: preemption ok");

    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let mut handles = Vec::new();
    for id in 1..=18 {
        let gate = gate.clone();
        handles.push(thread::spawn(move || {
            LOCAL.with(|v| assert_eq!(v.0.replace(id), 0));
            let (lock, ready) = &*gate;
            let mut go = lock.lock().unwrap();
            while !*go {
                go = ready.wait(go).unwrap();
            }
            drop(go);
            check_simd(id);
            thread::yield_now();
            LOCAL.with(|v| v.0.get())
        }));
    }
    thread::yield_now();
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    for (i, h) in handles.into_iter().enumerate() {
        assert_eq!(h.join().unwrap(), i + 1);
    }
    assert_eq!(DROPS.load(SeqCst), 18);
    println!("threads: SIMD context ok");
    for _ in 0..16 {
        thread::spawn(|| LOCAL.with(|v| assert_eq!(v.0.get(), 0)))
            .join()
            .unwrap();
    }
    assert_eq!(DROPS.load(SeqCst), 34);
    drop(thread::spawn(|| LOCAL.with(|v| v.0.set(42))));
    while DROPS.load(SeqCst) != 35 {
        thread::yield_now();
    }
    let (_guard, result) = gate
        .1
        .wait_timeout(gate.0.lock().unwrap(), Duration::from_millis(10))
        .unwrap();
    assert!(result.timed_out());
    // Уступаем процессор, удерживая мьютекс. Так остальные потоки успевают
    // попытаться захватить его даже при работе на одном CPU.
    let count = Mutex::new(0);
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..32 {
                    let mut n = count.lock().unwrap();
                    thread::yield_now();
                    *n += 1;
                }
            });
        }
    });
    assert_eq!(*count.lock().unwrap(), 128);
    println!("threads: PASS");
}
