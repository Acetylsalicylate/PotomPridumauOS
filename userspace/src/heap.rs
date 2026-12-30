use core::alloc::Layout;
use core::cell::UnsafeCell;
use core::ptr;

const BLOCK_SIZE: usize = 16;
// The compositor retains one front buffer per window and a shared scratch buffer.
pub const HEAP_SIZE: usize = if cfg!(target_os = "none") {
    512 * 1024
} else {
    2 * 1024 * 1024
};

core::arch::global_asm!(
    ".globl __heap_size",
    ".set __heap_size, {size}",
    size = const HEAP_SIZE,
);
const BLOCK_COUNT: usize = HEAP_SIZE / BLOCK_SIZE;

unsafe extern "C" {
    static mut __heap_start: u8;
}

struct Bitmap(UnsafeCell<[u64; BLOCK_COUNT / 64]>);

use core::sync::atomic::{AtomicBool, Ordering};
static BUSY: AtomicBool = AtomicBool::new(false);
struct HeapGuard;
impl HeapGuard {
    fn acquire() -> Self {
        while BUSY
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            #[cfg(target_os = "potompridumau")]
            super::abi::syscall(super::process_abi::THREAD_YIELD, 0, 0);
            #[cfg(not(target_os = "potompridumau"))]
            core::hint::spin_loop();
        }
        Self
    }
}
impl Drop for HeapGuard {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}
// Потоки делят одну кучу. HeapGuard защищает битовую карту на всё время
// поиска и пометки блоков, включая досрочный выход из функции.
unsafe impl Sync for Bitmap {}

static USED: Bitmap = Bitmap(UnsafeCell::new([0; BLOCK_COUNT / 64]));

pub unsafe fn alloc(layout: Layout) -> *mut u8 {
    let count = layout.size().max(1).div_ceil(BLOCK_SIZE);
    if count > BLOCK_COUNT {
        return ptr::null_mut();
    }
    let base = (&raw mut __heap_start).expose_provenance();
    let alignment = layout.align().max(BLOCK_SIZE);
    let _guard = HeapGuard::acquire();
    let used = unsafe { &mut *USED.0.get() };
    let mut block = 0;
    while block <= BLOCK_COUNT - count {
        let Some(address) = (base + block * BLOCK_SIZE).checked_next_multiple_of(alignment) else {
            break;
        };
        block = (address - base) / BLOCK_SIZE;
        if block > BLOCK_COUNT - count {
            break;
        }
        let end = block + count;
        if let Some(occupied) =
            (block..end).find(|&index| used[index / 64] & (1 << (index % 64)) != 0)
        {
            block = occupied + 1;
            continue;
        }
        for index in block..end {
            used[index / 64] |= 1 << (index % 64);
        }
        return ptr::with_exposed_provenance_mut(address);
    }
    ptr::null_mut()
}

pub unsafe fn dealloc(pointer: *mut u8, layout: Layout) {
    let base = (&raw mut __heap_start).expose_provenance();
    let start = (pointer.addr() - base) / BLOCK_SIZE;
    let count = layout.size().max(1).div_ceil(BLOCK_SIZE);
    let _guard = HeapGuard::acquire();
    let used = unsafe { &mut *USED.0.get() };
    for index in start..start + count {
        used[index / 64] &= !(1 << (index % 64));
    }
}
