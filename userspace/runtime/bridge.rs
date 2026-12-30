//! Shared C ABI for user programs.
#![no_std]

#[path = "../src/abi.rs"]
#[allow(dead_code)]
mod abi;
#[path = "../src/audio_abi.rs"]
#[allow(dead_code)]
mod audio;
#[path = "../src/fs_abi.rs"]
#[allow(dead_code)]
mod fs;
#[path = "../src/gui_abi.rs"]
#[allow(dead_code)]
mod gui;

#[path = "../src/process_abi.rs"]
#[allow(dead_code)]
mod process;

#[unsafe(no_mangle)]
extern "C" fn potom_mmap(hint: usize, length: usize, prot: u32, flags: u32) -> i64 {
    call(
        process::MMAP,
        hint as u64,
        length as u64,
        prot as u64,
        flags as u64,
    )
}

#[unsafe(no_mangle)]
extern "C" fn potom_munmap(address: usize, length: usize) -> i64 {
    call(process::MUNMAP, address as u64, length as u64, 0, 0)
}

fn call(number: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
    abi::syscall4(number, a, b, c, d) as i64
}

#[unsafe(no_mangle)]
extern "C" fn potom_exit(status: i32) -> ! {
    abi::exit(status)
}

#[unsafe(no_mangle)]
extern "C" fn potom_nanos() -> u64 {
    abi::syscall(2, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_pause_ms(ms: u32) {
    abi::syscall(5, u64::from(ms / 1000), u64::from(ms % 1000) * 1_000_000);
}

#[unsafe(no_mangle)]
extern "C" fn potom_open(path: *const u8, length: usize, flags: u64) -> i64 {
    call(fs::OPEN, path.addr() as u64, length as u64, flags, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_close(fd: i32) -> i64 {
    call(fs::CLOSE, fd as u64, 0, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_read(fd: i32, bytes: *mut u8, length: usize) -> i64 {
    if fd == 0 {
        call(3, bytes.addr() as u64, length as u64, 0, 0)
    } else {
        call(fs::READ, fd as u64, bytes.addr() as u64, length as u64, 0)
    }
}

#[unsafe(no_mangle)]
extern "C" fn potom_write(fd: i32, bytes: *const u8, length: usize) -> i64 {
    let address = bytes.addr() as u64;
    if matches!(fd, 1 | 2) {
        call(0, address, length as u64, 0, 0)
    } else {
        call(fs::WRITE, fd as u64, address, length as u64, 0)
    }
}

#[unsafe(no_mangle)]
extern "C" fn potom_seek(fd: i32, offset: i64, origin: i32) -> i64 {
    call(fs::SEEK, fd as u64, offset as u64, origin as u64, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_fstat(fd: i32) -> i64 {
    call(fs::FSTAT, fd as u64, 0, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_stat(path: *const u8, length: usize) -> i64 {
    call(fs::STAT, path.addr() as u64, length as u64, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_mkdir(path: *const u8, length: usize) -> i64 {
    call(fs::MKDIR, path.addr() as u64, length as u64, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_chdir(path: *const u8, length: usize) -> i64 {
    call(fs::CHDIR, path.addr() as u64, length as u64, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_display() -> i64 {
    call(gui::DISPLAY_INFO, 0, 0, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_blit(x: u32, y: u32, width: u32, height: u32, pixels: *const u32) -> i64 {
    call(
        gui::DISPLAY_BLIT,
        gui::pair(x, y),
        gui::pair(width, height),
        pixels.addr() as u64,
        u64::from(width) * u64::from(height),
    )
}

#[unsafe(no_mangle)]
extern "C" fn potom_poll(event: *mut gui::Event) -> i64 {
    call(
        gui::INPUT_POLL,
        event.addr() as u64,
        size_of::<gui::Event>() as u64,
        0,
        0,
    )
}

#[unsafe(no_mangle)]
extern "C" fn potom_audio_start(rate: u32) -> i64 {
    call(audio::START, u64::from(rate), 0, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_audio_queue(samples: *const u8, length: usize) -> i64 {
    call(audio::QUEUE, samples.addr() as u64, length as u64, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_audio_drain() -> i64 {
    call(audio::DRAIN, 0, 0, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_audio_stop() -> i64 {
    call(audio::STOP, 0, 0, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_resize(fd: i32, length: i64) -> i64 {
    call(fs::RESIZE, fd as u64, length as u64, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_seconds() -> i64 {
    (abi::syscall(2, 0, 0) / 1_000_000_000) as i64
}

#[unsafe(no_mangle)]
extern "C" fn potom_unlink(path: *const u8, length: usize) -> i64 {
    call(fs::UNLINK, path.addr() as u64, length as u64, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_rename(old: *const u8, n: usize, new: *const u8, m: usize) -> i64 {
    call(
        fs::RENAME,
        old.addr() as u64,
        n as u64,
        new.addr() as u64,
        m as u64,
    )
}

#[unsafe(no_mangle)]
extern "C" fn potom_rmdir(path: *const u8, length: usize) -> i64 {
    call(fs::RMDIR, path.addr() as u64, length as u64, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_readdir(fd: i32, out: *mut u8, capacity: usize) -> i64 {
    call(
        fs::READ_DIR,
        fd as u64,
        out.addr() as u64,
        capacity as u64,
        0,
    )
}

#[unsafe(no_mangle)]
extern "C" fn potom_sync(fd: i32) -> i64 {
    call(fs::SYNC, fd as u64, 0, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_is_terminal(fd: i32) -> i64 {
    call(process::IS_TERMINAL, fd as u64, 0, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_getpid() -> i64 {
    call(process::GETPID, 0, 0, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_getcwd(out: *mut u8, capacity: usize) -> i64 {
    call(fs::GETCWD, out.addr() as u64, capacity as u64, 0, 0)
}

#[unsafe(no_mangle)]
extern "C" fn potom_canonicalize(
    path: *const u8,
    length: usize,
    out: *mut u8,
    capacity: usize,
) -> i64 {
    call(
        fs::CANONICALIZE,
        path.addr() as u64,
        length as u64,
        out.addr() as u64,
        capacity as u64,
    )
}

#[unsafe(no_mangle)]
extern "C" fn potom_epoch() -> i64 {
    abi::syscall(4, 0, 0) as i64
}

// The serial shell uses synchronous RUN. Desktop tasks use SPAWN + WAIT.
#[unsafe(no_mangle)]
extern "C" fn potom_run(path: *const u8, len: usize, args: *const u8, size: usize) -> i64 {
    let managed = call(process::GETPID, 0, 0, 0, 0) >= 0;
    let number = if managed {
        process::SPAWN
    } else {
        process::RUN
    };
    let pid = call(
        number,
        path.addr() as u64,
        len as u64,
        args.addr() as u64,
        size as u64,
    );
    if !managed || pid < 0 {
        return pid;
    }
    loop {
        let status = call(process::WAIT, pid as u64, 1, 0, 0);
        if status != process::WAIT_PENDING as i64 {
            return status;
        }
    }
}

macro_rules! thread_calls {
    ($($name:ident => $number:ident),*) => {$(
        #[unsafe(no_mangle)]
        extern "C" fn $name(a: u64, b: u64, c: u64) -> i64 {
            call(process::$number, a, b, c, 0)
        }
    )*};
}

thread_calls!(
    potom_thread_start => THREAD_START,
    potom_thread_end => THREAD_END,
    potom_thread_join => THREAD_JOIN,
    potom_thread_release => THREAD_RELEASE,
    potom_thread_id => THREAD_ID,
    potom_thread_yield => THREAD_YIELD,
    potom_wait_word => WAIT_WORD,
    potom_signal_word => SIGNAL_WORD
);

// Keep the C window protocol independent of the widget toolkit and its
// Rust panic handler. SDL and the C SDK can link it with their own libm.
use abi::{syscall, syscall4};
use core::sync::atomic::{AtomicU32, Ordering};

#[repr(C)]
struct GuiBuffer {
    pixels: *const u32,
    width: u16,
    height: u16,
}

#[unsafe(no_mangle)]
extern "C" fn gui_send(p: u64, n: u64) -> i64 {
    syscall4(process::IPC_SEND, syscall(process::GETPPID, 0, 0), p, n, 0) as i64
}
#[unsafe(no_mangle)]
extern "C" fn gui_receive(out: &mut [u8; 8]) -> i64 {
    gui_receive_bytes(out.as_mut_ptr(), out.len())
}

/// Same parent check as gui_receive, with room for a UTF-8 open-file request.
#[unsafe(no_mangle)]
extern "C" fn gui_receive_bytes(out: *mut u8, capacity: usize) -> i64 {
    if out.is_null() || capacity == 0 {
        return -22;
    }
    let mut bytes = [0; process::MAX_MESSAGE_BYTES];
    let mut sender = 0u32;
    let n = syscall4(
        process::IPC_RECEIVE,
        bytes.as_mut_ptr() as u64,
        bytes.len() as u64,
        &raw mut sender as u64,
        0,
    ) as i64;
    if n <= 0 {
        return n;
    }
    if sender as u64 != syscall(process::GETPPID, 0, 0) || n as usize > capacity {
        return 0;
    }
    // The caller provides a writable buffer of capacity bytes.
    unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), out, n as usize) };
    n
}
#[unsafe(no_mangle)]
extern "C" fn gui_prepare(width: u16, height: u16) -> i64 {
    let len = usize::from(width) * usize::from(height);
    if len == 0 {
        return -22;
    }
    syscall(gui::SHARED_CREATE, ((len + 1) * 4) as u64, 0) as i64
}
#[unsafe(no_mangle)]
extern "C" fn gui_present(buf: &GuiBuffer) -> i64 {
    let len = usize::from(buf.width) * usize::from(buf.height);
    let address = gui_prepare(buf.width, buf.height);
    if address <= 0 {
        return address;
    }
    let pixels = unsafe { core::slice::from_raw_parts(buf.pixels, len) };
    let shared = unsafe { core::slice::from_raw_parts(address as *const AtomicU32, len + 1) };
    shared[0].fetch_add(1, Ordering::SeqCst);
    for (out, pixel) in shared[1..].iter().zip(pixels) {
        out.store(*pixel, Ordering::Relaxed);
    }
    shared[0].fetch_add(1, Ordering::Release);
    gui_send([1u8].as_ptr() as u64, 1)
}
