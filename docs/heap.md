# Kernel heap

The global allocator is implemented in [`src/heap.rs`](../src/heap.rs) and
exposed through the public `heap` module. It provides the allocator used by
Rust's `alloc` crate; the crate has `no_std`, so allocation support does not
come from an operating-system allocator.

## Initialization and address space

The allocator must be initialized only after the physical frame allocator and
the virtual memory manager are ready. Kernel boot follows that order in
[`src/init.rs`](../src/init.rs): it initializes the PMM, adopts the active page
tables through the VMM, then calls `heap::initialize()`. Before initialization,
allocation returns null. A second initialization is reported as
`HeapError::AlreadyInitialized`.

The heap reserves a 128 MiB virtual range beginning at `0xFFFF_9000_0000_0000`.
The reservation is grown on demand, one 4 KiB frame at a time; it does not
consume 128 MiB of physical memory at boot. Each growth allocates a frame from
the PMM and maps it at the next heap virtual address with kernel read/write
permissions. If mapping fails, the allocator tries to return the frame to the
PMM and reports a cleanup failure if that return also fails. Exhausting the
reserved virtual range or failing either memory operation makes allocation
fail.

## Allocations and free regions

The allocator implements `core::alloc::GlobalAlloc` and protects its shared
state with a spinlock while local interrupts are disabled. Allocation searches
a sorted free list, aligns the payload to the requested `Layout`, and stores a
private header immediately before it. The header records the full region to
return later, including any alignment padding absorbed to avoid leaving a
fragment too small to hold a free-list node. Deallocation reads that header;
the caller must pass a pointer returned by this allocator exactly once, as
required by `GlobalAlloc`'s safety contract.

Free regions are kept in virtual-address order and adjacent regions are merged.
When no region can satisfy an allocation, the allocator maps another frame and
adds it to the free list, then searches again. Allocations are not zeroed. The
maximum request can be smaller than the full capacity because each allocation
also needs header space, alignment padding, and free-list bookkeeping.

The heap manages virtual storage, not frame ownership directly. Its backing
frames remain mapped as the heap grows; freeing an allocation coalesces virtual
space for reuse and does not unmap pages or return their frames to the PMM.
`HeapError` distinguishes address-space exhaustion and PMM/VMM failures during
heap growth.
