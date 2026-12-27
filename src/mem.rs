#![allow(suspicious_runtime_symbol_definitions)]

use core::arch::asm;
use core::cell::UnsafeCell;
use core::ffi::{c_int, c_void};
use core::hint::spin_loop;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::multiboot2::MemoryMapEntry;

pub const FRAME_SIZE: usize = 4096;
pub const MAX_MANAGED_PHYSICAL_ADDRESS: u64 = 4 * 1024 * 1024 * 1024;

const FRAME_COUNT: usize = (MAX_MANAGED_PHYSICAL_ADDRESS as usize) / FRAME_SIZE;
const MAX_BUDDY_ORDER: u8 = FRAME_COUNT.trailing_zeros() as u8;
const LEVELS: usize = MAX_BUDDY_ORDER as usize + 1;
const INTERRUPT_FLAG: usize = 1 << 9;
// Для порядка k один бит описывает свободный блок из 2^k фреймов.
// OFFSETS хранит начало каждого уровня в общем массиве 64-битных слов.
const OFFSETS: [usize; LEVELS + 1] = {
    let mut offsets = [0; LEVELS + 1];
    let mut level = 0;
    while level < LEVELS {
        offsets[level + 1] = offsets[level] + (FRAME_COUNT >> level).div_ceil(64);
        level += 1;
    }
    offsets
};

// Each bit indexes a nonempty word in the next layer.
const GROUPS: usize = FRAME_COUNT.div_ceil(64 * 64);
struct BuddyAllocator {
    bitmap: [u64; OFFSETS[LEVELS]],
    groups: [[u64; GROUPS]; LEVELS],
    roots: [[u64; GROUPS.div_ceil(64)]; LEVELS],
    // Только первый фрейм выделенного блока хранит порядок плюс единицу.
    // Ноль означает, что с этого адреса нельзя освобождать блок.
    allocated_order: [u8; FRAME_COUNT],
}

struct SharedAllocator(UnsafeCell<BuddyAllocator>);
// SAFETY: only the exclusive AllocatorLock guard can access the cell.
unsafe impl Sync for SharedAllocator {}
static STATE: SharedAllocator = SharedAllocator(UnsafeCell::new(BuddyAllocator {
    bitmap: [0; OFFSETS[LEVELS]],
    groups: [[0; GROUPS]; LEVELS],
    roots: [[0; GROUPS.div_ceil(64)]; LEVELS],
    allocated_order: [0; FRAME_COUNT],
}));
pub(crate) static MANAGED_FRAMES: AtomicUsize = AtomicUsize::new(0);
static FREE_FRAME_COUNT: AtomicUsize = AtomicUsize::new(0);
static INITIALIZED: AtomicBool = AtomicBool::new(false);
static LOCKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhysicalMemoryRegion {
    pub start: u64,
    pub end: u64,
}

#[derive(Debug, Eq, PartialEq)]
pub struct FrameBlock {
    start_address: u64,
    order: u8,
}

impl FrameBlock {
    pub const fn start_address(&self) -> u64 {
        self.start_address
    }

    pub const fn order(&self) -> u8 {
        self.order
    }

    pub const fn frame_count(&self) -> usize {
        1usize << self.order
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameAllocatorError {
    AlreadyInitialized,
    NotInitialized,
    NoUsableMemory,
    OutOfMemory,
    InvalidOrder,
    UnalignedAddress,
    MisalignedBlockAddress,
    AddressOutOfRange,
    FrameNotAllocated,
}

/// Initialize the buddy allocator from usable Multiboot2 memory-map entries.
///
/// Only complete 4 KiB frames within available regions are managed. Reserved
/// regions take precedence over available entries.
pub fn init_physical_allocator(
    entries: impl Iterator<Item = &'static MemoryMapEntry> + Clone,
    reserved_regions: &[PhysicalMemoryRegion],
) -> Result<usize, FrameAllocatorError> {
    let mut guard = AllocatorLock::acquire();
    let state = guard.state();
    if INITIALIZED.load(Ordering::Relaxed) {
        return Err(FrameAllocatorError::AlreadyInitialized);
    }

    // A failed initialization can be retried. No allocations exist yet.
    let mut free_frames = 0;
    for entry in entries.clone() {
        if entry.typ != 1 {
            continue;
        }

        let end = entry
            .base_addr
            .saturating_add(entry.length)
            .min(MAX_MANAGED_PHYSICAL_ADDRESS);
        if entry.base_addr >= end {
            continue;
        }

        let first_frame = entry.base_addr.saturating_add(FRAME_SIZE as u64 - 1) / FRAME_SIZE as u64;
        let end_frame = end / FRAME_SIZE as u64;
        state.mark_available(first_frame as usize, end_frame as usize, &mut free_frames);
    }

    // Non-available firmware regions always override overlapping usable ranges.
    for entry in entries {
        if entry.typ == 1 {
            continue;
        }
        state.reserve_region(
            PhysicalMemoryRegion {
                start: entry.base_addr,
                end: entry.base_addr.saturating_add(entry.length),
            },
            &mut free_frames,
        );
    }

    for region in reserved_regions {
        state.reserve_region(*region, &mut free_frames);
    }

    state.coalesce_free_blocks();

    if free_frames == 0 {
        return Err(FrameAllocatorError::NoUsableMemory);
    }

    MANAGED_FRAMES.store(free_frames, Ordering::Relaxed);
    FREE_FRAME_COUNT.store(free_frames, Ordering::Relaxed);
    INITIALIZED.store(true, Ordering::Release);
    Ok(free_frames)
}

/// Allocate and return the physical start address of one 4 KiB frame.
///
/// The returned memory is not zeroed. Map it before dereferencing the address.
pub fn allocate_frame() -> Result<u64, FrameAllocatorError> {
    allocate_frame_below(MAX_MANAGED_PHYSICAL_ADDRESS)
}

/// Only return frames entirely below the exclusive physical limit.
pub(crate) fn allocate_frame_below(limit: u64) -> Result<u64, FrameAllocatorError> {
    allocate_below(0, limit).map(|block| block.start_address())
}

/// Allocate a physically contiguous block containing `2^order` frames.
pub fn allocate_block(order: u8) -> Result<FrameBlock, FrameAllocatorError> {
    allocate_below(order, MAX_MANAGED_PHYSICAL_ADDRESS)
}

fn allocate_below(order: u8, limit: u64) -> Result<FrameBlock, FrameAllocatorError> {
    let mut guard = AllocatorLock::acquire();
    let state = guard.state();
    if !INITIALIZED.load(Ordering::Acquire) {
        return Err(FrameAllocatorError::NotInitialized);
    }
    if order > MAX_BUDDY_ORDER {
        return Err(FrameAllocatorError::InvalidOrder);
    }

    let end_frame = (limit.min(MAX_MANAGED_PHYSICAL_ADDRESS) / FRAME_SIZE as u64) as usize;
    for found_order in order..=MAX_BUDDY_ORDER {
        let Some(mut block_index) = state.first_free(found_order) else {
            continue;
        };
        // Even for a larger parent, only the leftmost requested child must fit.
        if (block_index << found_order) + (1usize << order) > end_frame {
            continue;
        }
        state.update(found_order, block_index, false);
        let mut split_order = found_order;
        // Оставляем левую половину для запроса, правую возвращаем в список
        // свободных блоков меньшего порядка. Так сохраняется нижний адрес блока.
        while split_order > order {
            split_order -= 1;
            block_index *= 2;
            state.update(split_order, block_index + 1, true);
        }

        let start_frame = block_index << order;
        state.allocated_order[start_frame] = order + 1;
        FREE_FRAME_COUNT.store(
            FREE_FRAME_COUNT.load(Ordering::Relaxed) - (1usize << order),
            Ordering::Relaxed,
        );
        return Ok(FrameBlock {
            start_address: (start_frame * FRAME_SIZE) as u64,
            order,
        });
    }

    Err(FrameAllocatorError::OutOfMemory)
}

/// Return a frame previously allocated by `allocate_frame`.
pub fn free_frame(address: u64) -> Result<(), FrameAllocatorError> {
    free_block(FrameBlock {
        start_address: address,
        order: 0,
    })
}

/// Return whether this address is the start of an allocated order-0 frame.
pub fn is_frame_allocated(address: u64) -> Result<bool, FrameAllocatorError> {
    if address % FRAME_SIZE as u64 != 0 {
        return Err(FrameAllocatorError::UnalignedAddress);
    }
    if address >= MAX_MANAGED_PHYSICAL_ADDRESS {
        return Err(FrameAllocatorError::AddressOutOfRange);
    }

    let mut guard = AllocatorLock::acquire();
    let state = guard.state();
    if !INITIALIZED.load(Ordering::Acquire) {
        return Err(FrameAllocatorError::NotInitialized);
    }

    let frame = (address / FRAME_SIZE as u64) as usize;
    Ok(state.allocated_order[frame] == 1)
}

pub(crate) fn block_is_free_or_coalesced(
    address: u64,
    order: u8,
) -> Result<bool, FrameAllocatorError> {
    if address % FRAME_SIZE as u64 != 0 {
        return Err(FrameAllocatorError::UnalignedAddress);
    }
    if address >= MAX_MANAGED_PHYSICAL_ADDRESS {
        return Err(FrameAllocatorError::AddressOutOfRange);
    }
    if order > MAX_BUDDY_ORDER {
        return Err(FrameAllocatorError::InvalidOrder);
    }

    let frame = (address / FRAME_SIZE as u64) as usize;
    let block_frames = 1usize << order;
    if frame % block_frames != 0 {
        return Err(FrameAllocatorError::MisalignedBlockAddress);
    }

    let mut guard = AllocatorLock::acquire();
    let state = guard.state();
    if !INITIALIZED.load(Ordering::Acquire) {
        return Err(FrameAllocatorError::NotInitialized);
    }

    for candidate_order in order..=MAX_BUDDY_ORDER {
        if state.is_free_block(candidate_order, frame >> candidate_order) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Return a block previously allocated by `allocate_block`.
pub fn free_block(block: FrameBlock) -> Result<(), FrameAllocatorError> {
    let address = block.start_address;
    if address % FRAME_SIZE as u64 != 0 {
        return Err(FrameAllocatorError::UnalignedAddress);
    }
    if address >= MAX_MANAGED_PHYSICAL_ADDRESS {
        return Err(FrameAllocatorError::AddressOutOfRange);
    }
    if block.order > MAX_BUDDY_ORDER {
        return Err(FrameAllocatorError::InvalidOrder);
    }

    let mut guard = AllocatorLock::acquire();
    let state = guard.state();
    if !INITIALIZED.load(Ordering::Acquire) {
        return Err(FrameAllocatorError::NotInitialized);
    }

    let frame = (address / FRAME_SIZE as u64) as usize;
    let block_frames = 1usize << block.order;
    if frame % block_frames != 0 {
        return Err(FrameAllocatorError::MisalignedBlockAddress);
    }
    if frame + block_frames > FRAME_COUNT {
        return Err(FrameAllocatorError::AddressOutOfRange);
    }
    if state.allocated_order[frame] != block.order + 1 {
        return Err(FrameAllocatorError::FrameNotAllocated);
    }

    state.allocated_order[frame] = 0;
    let mut order = block.order;
    let mut block_index = frame >> order;
    while order < MAX_BUDDY_ORDER {
        // У двух половин одного родителя различается только младший бит индекса.
        // Соседний по адресу блок из другой пары объединять с текущим нельзя.
        let buddy_index = block_index ^ 1;
        if !state.is_free_block(order, buddy_index) {
            break;
        }
        state.update(order, buddy_index, false);
        block_index >>= 1;
        order += 1;
    }
    state.update(order, block_index, true);
    FREE_FRAME_COUNT.store(
        FREE_FRAME_COUNT.load(Ordering::Relaxed) + block_frames,
        Ordering::Relaxed,
    );
    Ok(())
}

/// Return the current number of free frames.
pub fn free_frame_count() -> Result<usize, FrameAllocatorError> {
    if !INITIALIZED.load(Ordering::Acquire) {
        return Err(FrameAllocatorError::NotInitialized);
    }
    Ok(FREE_FRAME_COUNT.load(Ordering::Relaxed))
}

impl BuddyAllocator {
    fn mark_available(&mut self, start_frame: usize, end_frame: usize, free_frames: &mut usize) {
        let end_frame = end_frame.min(FRAME_COUNT);
        for frame in start_frame.min(end_frame)..end_frame {
            if !self.is_free_block(0, frame) {
                self.update(0, frame, true);
                *free_frames += 1;
            }
        }
    }

    fn reserve_region(&mut self, region: PhysicalMemoryRegion, free_frames: &mut usize) {
        if region.start >= region.end || region.start >= MAX_MANAGED_PHYSICAL_ADDRESS {
            return;
        }

        let start_frame = (region.start / FRAME_SIZE as u64) as usize;
        let end = region.end.min(MAX_MANAGED_PHYSICAL_ADDRESS);
        let end_frame = (end.saturating_add(FRAME_SIZE as u64 - 1) / FRAME_SIZE as u64) as usize;

        for frame in start_frame..end_frame.min(FRAME_COUNT) {
            if self.is_free_block(0, frame) {
                self.update(0, frame, false);
                *free_frames -= 1;
            }
        }
    }

    fn coalesce_free_blocks(&mut self) {
        for order in 0..MAX_BUDDY_ORDER {
            let parent_count = FRAME_COUNT >> (order + 1);
            for parent in 0..parent_count {
                let left_child = parent * 2;
                if self.is_free_block(order, left_child)
                    && self.is_free_block(order, left_child + 1)
                {
                    self.update(order, left_child, false);
                    self.update(order, left_child + 1, false);
                    self.update(order + 1, parent, true);
                }
            }
        }
    }

    // Сводные битовые карты позволяют пропускать целые группы пустых слов.
    // На каждом уровне выбираем младший установленный бит для поиска снизу вверх.
    fn first_free(&self, order: u8) -> Option<usize> {
        let level = order as usize;
        for (i, &root) in self.roots[level].iter().enumerate() {
            if root == 0 {
                continue;
            }
            let group = i * 64 + root.trailing_zeros() as usize;
            let word = group * 64 + self.groups[level][group].trailing_zeros() as usize;
            return Some(word * 64 + self.bitmap[OFFSETS[level] + word].trailing_zeros() as usize);
        }
        None
    }
    fn is_free_block(&self, order: u8, index: usize) -> bool {
        self.bitmap[OFFSETS[order as usize] + index / 64] & (1 << (index % 64)) != 0
    }
    fn update(&mut self, order: u8, index: usize, free: bool) {
        let level = order as usize;
        let word = index / 64;
        let bits = &mut self.bitmap[OFFSETS[level] + word];
        let before = *bits;
        let bit = 1 << (index % 64);
        if free {
            *bits |= bit
        } else {
            *bits &= !bit
        }
        if (before == 0) == (*bits == 0) {
            return;
        }
        let group = word / 64;
        let summary = &mut self.groups[level][group];
        *summary ^= 1 << (word % 64);
        let root = &mut self.roots[level][group / 64];
        let mask = 1 << (group % 64);
        if *summary == 0 {
            *root &= !mask
        } else {
            *root |= mask
        }
    }
}

struct AllocatorLock {
    restore_interrupts: bool,
}

impl AllocatorLock {
    fn state(&mut self) -> &mut BuddyAllocator {
        // SAFETY: the borrow cannot outlive this unique guard.
        unsafe { &mut *STATE.0.get() }
    }
    fn acquire() -> Self {
        #[cfg(test)]
        let flags = 0usize;
        #[cfg(not(test))]
        let flags = unsafe {
            let flags: usize;
            asm!("pushfq", "pop {}", out(reg) flags, options(nomem));
            asm!("cli", options(nostack));
            flags
        };

        while LOCKED
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            while LOCKED.load(Ordering::Relaxed) {
                spin_loop();
            }
        }

        Self {
            restore_interrupts: flags & INTERRUPT_FLAG != 0,
        }
    }
}

impl Drop for AllocatorLock {
    fn drop(&mut self) {
        LOCKED.store(false, Ordering::Release);
        if self.restore_interrupts {
            unsafe { asm!("sti", options(nostack)) };
        }
    }
}

#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn memcpy(dest: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    unsafe { copy_forward(dest, src, n) }
}

#[inline(always)]
unsafe fn copy_forward(dest: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    unsafe {
        asm!("cld", "rep movsb", inout("rdi") dest => _, inout("rsi") src => _,
        inout("rcx") n => _, options(nostack))
    };
    dest
}

#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn memmove(dest: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    let d = dest as *mut u8;
    let s = src as *const u8;
    if d as usize == s as usize {
        return dest;
    }
    if (d as usize).wrapping_sub(s as usize) >= n {
        return unsafe { copy_forward(dest, src, n) };
    }
    // Backward overlap. Never set DF while interrupts may run.
    let mut remaining = n;
    while remaining >= 8 {
        remaining -= 8;
        unsafe {
            d.add(remaining)
                .cast::<u64>()
                .write_unaligned(s.add(remaining).cast::<u64>().read_unaligned())
        };
    }
    for i in (0..remaining).rev() {
        unsafe { d.add(i).write_volatile(s.add(i).read_volatile()) };
    }
    dest
}

#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn memset(s: *mut c_void, c: c_int, n: usize) -> *mut c_void {
    unsafe {
        asm!("cld", "rep stosb", inout("rdi") s => _, in("al") c as u8,
        inout("rcx") n => _, options(nostack))
    };
    s
}

#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn memcmp(s1: *const c_void, s2: *const c_void, n: usize) -> c_int {
    let p1 = s1 as *const u8;
    let p2 = s2 as *const u8;
    for i in 0..n {
        let (a, b) = unsafe { (p1.add(i).read_volatile(), p2.add(i).read_volatile()) };
        if a != b {
            return (a as c_int) - (b as c_int);
        }
    }
    0
}

#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn bcmp(s1: *const c_void, s2: *const c_void, n: usize) -> c_int {
    unsafe { memcmp(s1, s2, n) }
}
