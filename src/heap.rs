use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::hint::spin_loop;
use core::mem::{align_of, size_of};
use core::ptr;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::mem::{self, FrameAllocatorError};
use crate::vm::{self, PageFlags, VirtualMemoryError};

pub const HEAP_CAPACITY: usize = 128 * 1024 * 1024;

const HEAP_START: u64 = 0xFFFF_9000_0000_0000;
const HEAP_END: u64 = HEAP_START + HEAP_CAPACITY as u64;
const FREE_NODE_ALIGNMENT: usize = align_of::<FreeNode>();
const MIN_FREE_REGION_SIZE: usize = size_of::<FreeNode>();
const INTERRUPT_FLAG: usize = 1 << 9;

#[repr(C, align(8))]
struct FreeNode {
    size: usize,
    next: *mut FreeNode,
}

#[repr(C, align(8))]
struct AllocationHeader {
    start: usize,
    size: usize,
}

struct HeapState {
    initialized: bool,
    heap_end: u64,
    free_head: *mut FreeNode,
}

impl HeapState {
    const fn new() -> Self {
        Self {
            initialized: false,
            heap_end: HEAP_START,
            free_head: ptr::null_mut(),
        }
    }
}

struct HeapAllocator {
    locked: AtomicBool,
    state: UnsafeCell<HeapState>,
}

unsafe impl Sync for HeapAllocator {}

#[global_allocator]
static GLOBAL_ALLOCATOR: HeapAllocator = HeapAllocator::new();

impl HeapAllocator {
    const fn new() -> Self {
        Self {
            locked: AtomicBool::new(false),
            state: UnsafeCell::new(HeapState::new()),
        }
    }

    fn lock(&self) -> HeapLock<'_> {
        HeapLock::acquire(&self.locked)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeapError {
    AlreadyInitialized,
    AddressSpaceExhausted,
    PhysicalMemory(FrameAllocatorError),
    VirtualMemory(VirtualMemoryError),
}

/// Initialize the global allocator after physical and virtual memory are ready.
pub fn initialize() -> Result<(), HeapError> {
    let _lock = GLOBAL_ALLOCATOR.lock();
    let state = unsafe { &mut *GLOBAL_ALLOCATOR.state.get() };
    if state.initialized {
        return Err(HeapError::AlreadyInitialized);
    }

    state.initialized = true;
    Ok(())
}

/// Kernel heap growth persists across user sessions. Its contiguous, 2 MiB
/// aligned range uses one additional leaf table per 512 data pages. The
/// upper levels are already present after the boot allocator self-test.
pub(crate) fn backing_frames() -> usize {
    let _lock = GLOBAL_ALLOCATOR.lock();
    let end = unsafe { (*GLOBAL_ALLOCATOR.state.get()).heap_end };
    let pages = (end - HEAP_START) as usize / mem::FRAME_SIZE;
    pages + pages.div_ceil(512)
}

unsafe impl GlobalAlloc for HeapAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _lock = self.lock();
        let state = unsafe { &mut *self.state.get() };
        if !state.initialized {
            return ptr::null_mut();
        }

        let alignment = layout.align().max(align_of::<AllocationHeader>());
        let size = layout.size().max(1);
        let Some(minimum_size) = size
            .checked_add(size_of::<AllocationHeader>())
            .and_then(|size| size.checked_add(alignment - 1))
            .and_then(|size| size.checked_add(FREE_NODE_ALIGNMENT - 1))
        else {
            return ptr::null_mut();
        };
        if minimum_size > HEAP_CAPACITY {
            return ptr::null_mut();
        }

        loop {
            if let Some(allocation) = allocate_from_free_list(state, size, alignment) {
                return allocation;
            }
            if expand_heap(state).is_err() {
                return ptr::null_mut();
            }
        }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, _layout: Layout) {
        if pointer.is_null() {
            return;
        }

        let _lock = self.lock();
        let state = unsafe { &mut *self.state.get() };
        let header = unsafe {
            pointer
                .sub(size_of::<AllocationHeader>())
                .cast::<AllocationHeader>()
                .read()
        };
        insert_free_region(state, header.start, header.size);
    }
}

fn allocate_from_free_list(
    state: &mut HeapState,
    size: usize,
    alignment: usize,
) -> Option<*mut u8> {
    let mut previous = ptr::null_mut::<FreeNode>();
    let mut current = state.free_head;

    while !current.is_null() {
        let region_start = current as usize;
        let region_size = unsafe { (*current).size };
        let next = unsafe { (*current).next };
        let region_end = region_start.checked_add(region_size)?;
        let header_size = size_of::<AllocationHeader>();
        let payload_start = align_up(region_start.checked_add(header_size)?, alignment)?;
        let header_start = payload_start.checked_sub(header_size)?;
        let payload_end = payload_start.checked_add(size)?;
        let allocation_end = align_up(payload_end, FREE_NODE_ALIGNMENT)?;
        if allocation_end > region_end {
            previous = current;
            current = next;
            continue;
        }

        // Обрезки меньше FreeNode нельзя вернуть в список. Включаем их в размер
        // выделенного блока, чтобы dealloc позднее восстановил весь диапазон.
        let prefix_size = header_start - region_start;
        let suffix_size = region_end - allocation_end;
        let allocation_start = if prefix_size < MIN_FREE_REGION_SIZE {
            region_start
        } else {
            header_start
        };
        let allocation_end = if suffix_size < MIN_FREE_REGION_SIZE {
            region_end
        } else {
            allocation_end
        };

        if previous.is_null() {
            state.free_head = next;
        } else {
            unsafe { (*previous).next = next };
        }
        if prefix_size >= MIN_FREE_REGION_SIZE {
            insert_free_region(state, region_start, prefix_size);
        }
        if suffix_size >= MIN_FREE_REGION_SIZE {
            insert_free_region(state, allocation_end, suffix_size);
        }

        unsafe {
            (header_start as *mut AllocationHeader).write(AllocationHeader {
                start: allocation_start,
                size: allocation_end - allocation_start,
            });
        }
        return Some(payload_start as *mut u8);
    }

    None
}

// Расширение кучи само вызывает менеджер страниц. На этом пути нельзя
// выделять память через глобальную кучу, поскольку её блокировка уже захвачена.
fn expand_heap(state: &mut HeapState) -> Result<(), HeapError> {
    if state.heap_end >= HEAP_END {
        return Err(HeapError::AddressSpaceExhausted);
    }

    let virtual_address = state.heap_end;
    let physical_address = mem::allocate_frame().map_err(HeapError::PhysicalMemory)?;
    if let Err(error) = vm::map_page(
        virtual_address,
        physical_address,
        PageFlags::KERNEL_READ_WRITE,
    ) {
        mem::free_frame(physical_address).map_err(HeapError::PhysicalMemory)?;
        return Err(HeapError::VirtualMemory(error));
    }

    state.heap_end += mem::FRAME_SIZE as u64;
    insert_free_region(state, virtual_address as usize, mem::FRAME_SIZE);
    Ok(())
}

// Список упорядочен по адресу. После вставки достаточно проверить двух
// соседей: новый участок может соединить их в один непрерывный блок.
fn insert_free_region(state: &mut HeapState, start: usize, size: usize) {
    let mut previous = ptr::null_mut::<FreeNode>();
    let mut next = state.free_head;
    while !next.is_null() && (next as usize) < start {
        previous = next;
        next = unsafe { (*next).next };
    }

    let node = start as *mut FreeNode;
    unsafe {
        node.write(FreeNode { size, next });
    }
    if previous.is_null() {
        state.free_head = node;
    } else {
        unsafe { (*previous).next = node };
    }

    let mut merged = node;
    if !previous.is_null() {
        let previous_end = (previous as usize) + unsafe { (*previous).size };
        if previous_end == start {
            unsafe {
                (*previous).size += size;
                (*previous).next = next;
            }
            merged = previous;
        }
    }

    if !next.is_null() {
        let merged_end = (merged as usize) + unsafe { (*merged).size };
        if merged_end == next as usize {
            unsafe {
                (*merged).size += (*next).size;
                (*merged).next = (*next).next;
            }
        }
    }
}

fn align_up(value: usize, alignment: usize) -> Option<usize> {
    value
        .checked_add(alignment - 1)
        .map(|value| value & !(alignment - 1))
}

struct HeapLock<'a> {
    locked: &'a AtomicBool,
    restore_interrupts: bool,
}

impl<'a> HeapLock<'a> {
    fn acquire(locked: &'a AtomicBool) -> Self {
        let flags: usize;
        unsafe {
            core::arch::asm!("pushfq", "pop {}", out(reg) flags, options(nomem));
            core::arch::asm!("cli", options(nostack));
        }

        while locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            crate::smp::poll_tlb();
            spin_loop();
        }

        Self {
            locked,
            restore_interrupts: flags & INTERRUPT_FLAG != 0,
        }
    }
}

impl Drop for HeapLock<'_> {
    fn drop(&mut self) {
        self.locked.store(false, Ordering::Release);
        if self.restore_interrupts {
            unsafe { core::arch::asm!("sti", options(nostack)) };
        }
    }
}
