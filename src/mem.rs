#![allow(suspicious_runtime_symbol_definitions)]

use core::arch::asm;
use core::ffi::{c_int, c_void};
use core::hint::spin_loop;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};

use crate::multiboot2::MemoryMapEntry;

pub const FRAME_SIZE: usize = 4096;
pub const MAX_MANAGED_PHYSICAL_ADDRESS: u64 = 4 * 1024 * 1024 * 1024;

const FRAME_COUNT: usize = (MAX_MANAGED_PHYSICAL_ADDRESS as usize) / FRAME_SIZE;
const MAX_BUDDY_ORDER: u8 = FRAME_COUNT.trailing_zeros() as u8;
const BUDDY_BITMAP_WORD_COUNT: usize = buddy_bitmap_word_count();
const INTERRUPT_FLAG: usize = 1 << 9;

static FREE_BUDDY_BITMAP: [AtomicU64; BUDDY_BITMAP_WORD_COUNT] =
    [const { AtomicU64::new(0) }; BUDDY_BITMAP_WORD_COUNT];
static ALLOCATED_ORDER: [AtomicU8; FRAME_COUNT] = [const { AtomicU8::new(0) }; FRAME_COUNT];
pub(crate) static MANAGED_FRAMES: AtomicUsize = AtomicUsize::new(0);
static FREE_FRAME_COUNT: AtomicUsize = AtomicUsize::new(0);
static INITIALIZED: AtomicBool = AtomicBool::new(false);
static LOCKED: AtomicBool = AtomicBool::new(false);

const fn buddy_bitmap_word_count() -> usize {
    let mut blocks = FRAME_COUNT;
    let mut words = 0;
    loop {
        words += (blocks + u64::BITS as usize - 1) / u64::BITS as usize;
        if blocks == 1 {
            return words;
        }
        blocks >>= 1;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhysicalMemoryRegion {
    pub start: u64,
    pub end: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameBlock {
    start_address: u64,
    order: u8,
}

impl FrameBlock {
    pub const fn start_address(self) -> u64 {
        self.start_address
    }

    pub const fn order(self) -> u8 {
        self.order
    }

    pub const fn frame_count(self) -> usize {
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
    let _lock = AllocatorLock::acquire();
    if INITIALIZED.load(Ordering::Relaxed) {
        return Err(FrameAllocatorError::AlreadyInitialized);
    }

    for word in &FREE_BUDDY_BITMAP {
        word.store(0, Ordering::Relaxed);
    }
    for order in &ALLOCATED_ORDER {
        order.store(0, Ordering::Relaxed);
    }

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
        mark_available(first_frame as usize, end_frame as usize, &mut free_frames);
    }

    // Non-available firmware regions always override overlapping usable ranges.
    for entry in entries {
        if entry.typ == 1 {
            continue;
        }
        reserve_region(
            PhysicalMemoryRegion {
                start: entry.base_addr,
                end: entry.base_addr.saturating_add(entry.length),
            },
            &mut free_frames,
        );
    }

    for region in reserved_regions {
        reserve_region(*region, &mut free_frames);
    }

    coalesce_free_blocks();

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
    allocate_block(0).map(FrameBlock::start_address)
}

/// Allocate a physically contiguous block containing `2^order` frames.
pub fn allocate_block(order: u8) -> Result<FrameBlock, FrameAllocatorError> {
    let _lock = AllocatorLock::acquire();
    if !INITIALIZED.load(Ordering::Acquire) {
        return Err(FrameAllocatorError::NotInitialized);
    }
    if order > MAX_BUDDY_ORDER {
        return Err(FrameAllocatorError::InvalidOrder);
    }

    for found_order in order..=MAX_BUDDY_ORDER {
        let block_count = FRAME_COUNT >> found_order;
        let first_word = level_word_offset(found_order);
        let word_count = (block_count + u64::BITS as usize - 1) / u64::BITS as usize;

        for word_offset in 0..word_count {
            let mut available = FREE_BUDDY_BITMAP[first_word + word_offset].load(Ordering::Relaxed);
            let remaining_blocks = block_count - word_offset * u64::BITS as usize;
            if remaining_blocks < u64::BITS as usize {
                available &= (1u64 << remaining_blocks) - 1;
            }
            if available == 0 {
                continue;
            }

            let mut block_index =
                word_offset * u64::BITS as usize + available.trailing_zeros() as usize;
            clear_free_block(found_order, block_index);

            let mut split_order = found_order;
            while split_order > order {
                split_order -= 1;
                block_index *= 2;
                set_free_block(split_order, block_index + 1);
            }

            let start_frame = block_index << order;
            ALLOCATED_ORDER[start_frame].store(order + 1, Ordering::Relaxed);
            FREE_FRAME_COUNT.fetch_sub(1usize << order, Ordering::Relaxed);
            return Ok(FrameBlock {
                start_address: (start_frame * FRAME_SIZE) as u64,
                order,
            });
        }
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

    let _lock = AllocatorLock::acquire();
    if !INITIALIZED.load(Ordering::Acquire) {
        return Err(FrameAllocatorError::NotInitialized);
    }

    let frame = (address / FRAME_SIZE as u64) as usize;
    Ok(ALLOCATED_ORDER[frame].load(Ordering::Relaxed) == 1)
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

    let _lock = AllocatorLock::acquire();
    if !INITIALIZED.load(Ordering::Acquire) {
        return Err(FrameAllocatorError::NotInitialized);
    }

    for candidate_order in order..=MAX_BUDDY_ORDER {
        if is_free_block(candidate_order, frame >> candidate_order) {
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

    let _lock = AllocatorLock::acquire();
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
    if ALLOCATED_ORDER[frame].load(Ordering::Relaxed) != block.order + 1 {
        return Err(FrameAllocatorError::FrameNotAllocated);
    }

    ALLOCATED_ORDER[frame].store(0, Ordering::Relaxed);
    let mut order = block.order;
    let mut block_index = frame >> order;
    while order < MAX_BUDDY_ORDER {
        let buddy_index = block_index ^ 1;
        if !is_free_block(order, buddy_index) {
            break;
        }
        clear_free_block(order, buddy_index);
        block_index >>= 1;
        order += 1;
    }
    set_free_block(order, block_index);
    FREE_FRAME_COUNT.fetch_add(block_frames, Ordering::Relaxed);
    Ok(())
}

/// Return the current number of free frames.
pub fn free_frame_count() -> Result<usize, FrameAllocatorError> {
    let _lock = AllocatorLock::acquire();
    if !INITIALIZED.load(Ordering::Acquire) {
        return Err(FrameAllocatorError::NotInitialized);
    }
    Ok(FREE_FRAME_COUNT.load(Ordering::Relaxed))
}

fn mark_available(start_frame: usize, end_frame: usize, free_frames: &mut usize) {
    let end_frame = end_frame.min(FRAME_COUNT);
    for frame in start_frame.min(end_frame)..end_frame {
        if !is_free_block(0, frame) {
            set_free_block(0, frame);
            *free_frames += 1;
        }
    }
}

fn reserve_region(region: PhysicalMemoryRegion, free_frames: &mut usize) {
    if region.start >= region.end || region.start >= MAX_MANAGED_PHYSICAL_ADDRESS {
        return;
    }

    let start_frame = (region.start / FRAME_SIZE as u64) as usize;
    let end = region.end.min(MAX_MANAGED_PHYSICAL_ADDRESS);
    let end_frame = (end.saturating_add(FRAME_SIZE as u64 - 1) / FRAME_SIZE as u64) as usize;

    for frame in start_frame..end_frame.min(FRAME_COUNT) {
        if is_free_block(0, frame) {
            clear_free_block(0, frame);
            *free_frames -= 1;
        }
    }
}

fn coalesce_free_blocks() {
    for order in 0..MAX_BUDDY_ORDER {
        let parent_count = FRAME_COUNT >> (order + 1);
        for parent in 0..parent_count {
            let left_child = parent * 2;
            if is_free_block(order, left_child) && is_free_block(order, left_child + 1) {
                clear_free_block(order, left_child);
                clear_free_block(order, left_child + 1);
                set_free_block(order + 1, parent);
            }
        }
    }
}

fn level_word_offset(order: u8) -> usize {
    let mut offset = 0;
    let mut blocks = FRAME_COUNT;
    for _ in 0..order {
        offset += (blocks + u64::BITS as usize - 1) / u64::BITS as usize;
        blocks >>= 1;
    }
    offset
}

fn buddy_bit_location(order: u8, block_index: usize) -> (usize, u64) {
    let word_index = level_word_offset(order) + block_index / u64::BITS as usize;
    let bit = 1u64 << (block_index % u64::BITS as usize);
    (word_index, bit)
}

fn is_free_block(order: u8, block_index: usize) -> bool {
    let (word_index, bit) = buddy_bit_location(order, block_index);
    FREE_BUDDY_BITMAP[word_index].load(Ordering::Relaxed) & bit != 0
}

fn set_free_block(order: u8, block_index: usize) {
    let (word_index, bit) = buddy_bit_location(order, block_index);
    FREE_BUDDY_BITMAP[word_index].fetch_or(bit, Ordering::Relaxed);
}

fn clear_free_block(order: u8, block_index: usize) {
    let (word_index, bit) = buddy_bit_location(order, block_index);
    FREE_BUDDY_BITMAP[word_index].fetch_and(!bit, Ordering::Relaxed);
}

struct AllocatorLock {
    restore_interrupts: bool,
}

impl AllocatorLock {
    fn acquire() -> Self {
        let flags: usize;
        unsafe {
            asm!("pushfq", "pop {}", out(reg) flags, options(nomem));
            asm!("cli", options(nostack));
        }

        while LOCKED
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            spin_loop();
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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memcpy(dest: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    let d = dest as *mut u8;
    let s = src as *const u8;
    for i in 0..n {
        unsafe { d.add(i).write_volatile(s.add(i).read_volatile()) };
    }
    dest
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memmove(dest: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    let d = dest as *mut u8;
    let s = src as *const u8;
    if (d as usize) <= (s as usize) {
        for i in 0..n {
            unsafe { d.add(i).write_volatile(s.add(i).read_volatile()) };
        }
    } else {
        for i in (0..n).rev() {
            unsafe { d.add(i).write_volatile(s.add(i).read_volatile()) };
        }
    }
    dest
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memset(s: *mut c_void, c: c_int, n: usize) -> *mut c_void {
    let dst = s as *mut u8;
    let byte = c as u8;
    for i in 0..n {
        unsafe { dst.add(i).write_volatile(byte) };
    }
    s
}

#[unsafe(no_mangle)]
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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn bcmp(s1: *const c_void, s2: *const c_void, n: usize) -> c_int {
    unsafe { memcmp(s1, s2, n) }
}
