// Run with rustc --edition 2024 --test tests/physical_memory.rs on x86-64.
#![allow(dead_code)]
#[path = "../src/mem.rs"]
mod mem;
#[path = "../src/multiboot2.rs"]
mod multiboot2;

use mem::*;
use multiboot2::MemoryMapEntry;

#[test]
fn constrained_allocation_skips_high_frame_and_splits_low_block() {
    const PAGE: u64 = FRAME_SIZE as u64;
    const LOW: u64 = 1 << 24;
    const HIGH: u64 = MAX_MANAGED_PHYSICAL_ADDRESS - PAGE;
    static MAP: [MemoryMapEntry; 2] = [
        MemoryMapEntry {
            base_addr: LOW,
            length: LOW,
            typ: 1,
            reserved: 0,
        },
        MemoryMapEntry {
            base_addr: HIGH,
            length: PAGE * 2,
            typ: 1,
            reserved: 0,
        },
    ];
    let total = init_physical_allocator(MAP.iter(), &[]).unwrap();
    assert_eq!(total, 4097);
    assert_eq!(
        allocate_frame_below(LOW + PAGE - 1),
        Err(FrameAllocatorError::OutOfMemory)
    );
    let low = allocate_frame_below(1 << 30).unwrap();
    assert_eq!(low, LOW);
    assert_eq!(
        allocate_frame_below(LOW + PAGE),
        Err(FrameAllocatorError::OutOfMemory)
    );
    free_frame(low).unwrap();
    let high = allocate_frame().unwrap();
    assert_eq!(high, HIGH);
    let block = allocate_block(12).unwrap();
    assert_eq!(block.start_address(), LOW);
    assert_eq!(allocate_frame(), Err(FrameAllocatorError::OutOfMemory));
    free_block(block).unwrap();
    free_frame(high).unwrap();
    assert_eq!(free_frame_count(), Ok(total));
}

#[test]
fn move_overlapping_and_unaligned_ranges() {
    for len in 0..40 {
        for (src, dst) in [(1, 2), (3, 1), (1, 1), (1, 19)] {
            let mut bytes = core::array::from_fn::<_, 64, _>(|i| i as u8);
            let mut expected = bytes;
            expected.copy_within(src..src + len, dst);
            let p = bytes.as_mut_ptr();
            unsafe { memmove(p.add(dst).cast(), p.add(src).cast(), len) };
            assert_eq!(bytes, expected);
        }
    }
}
