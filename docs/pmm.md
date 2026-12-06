# Physical Memory Manager (PMM)

The PMM is the kernel's physical frame allocator. Its implementation is in
[`src/mem.rs`](../src/mem.rs), and its public module is `mem`.

## Design and limits

- The allocation unit is a 4 KiB frame (`mem::FRAME_SIZE`).
- Physical addresses below 4 GiB are tracked. RAM above this limit is not
  available through this allocator.
- Free memory is represented by buddy bitmaps at every power-of-two block
  order. Allocation splits larger free blocks; freeing coalesces available
  buddies.
- Only complete frames in Multiboot2 memory-map entries marked as available
  are added. Other firmware ranges and explicit reserved ranges take
  precedence over available ranges.
- Allocated memory is **not zeroed**.
- Allocator operations use a spinlock and disable local interrupts while
  holding it. This protects the shared allocator state across CPUs and avoids
  interrupt re-entry on the current CPU.

The allocator tracks a 4 GiB physical address range, but this does not mean all
of that range is usable RAM. Availability comes from the bootloader memory map.

## Initialization

The boot initialization path in `src/init.rs` parses the Multiboot2 memory map,
reserves low memory, the kernel image, and the Multiboot information structure,
then calls `mem::init_physical_allocator`.

```rust
let free_frames =
    mem::init_physical_allocator(memory_map_entries, &reserved_regions)?;
```

Initialization can fail if it is repeated, if the map contains no usable
frames after reservations, or if the input otherwise cannot produce free
memory. The allocator is not ready before initialization.

## Allocating and freeing

Allocate one frame:

```rust
let physical_address = mem::allocate_frame()?;
// Use the frame only after it has a valid virtual mapping.
mem::free_frame(physical_address)?;
```

Allocate a physically contiguous block of `2^order` frames:

```rust
let block = mem::allocate_block(2)?; // Four contiguous frames: 16 KiB.
let start = block.start_address();
let frame_count = block.frame_count();
mem::free_block(block)?;
```

`FrameBlock` stores its start address and order; use its accessors rather than
constructing one. Free a block with the matching allocation API and original
block value. Invalid order, alignment, address, or allocation state is reported
as a `FrameAllocatorError`.

Other useful APIs:

- `mem::free_frame_count()` reports the current number of free 4 KiB frames.
- `mem::is_frame_allocated(address)` checks whether an aligned address is an
  allocated order-0 frame.

The check above is specifically for single-frame allocations; it does not
identify the interior frames of a larger allocated block.

## Relationship to VMM and heap

The PMM returns physical addresses; it does not map them into a caller's
virtual address space. The VMM allocates PMM frames for page-table pages and
provides virtual mappings. The kernel heap has its own allocator and obtains
backing memory through the memory subsystem.

## Errors

`FrameAllocatorError` distinguishes initialization errors, exhaustion,
invalid orders, unaligned or out-of-range addresses, block alignment errors,
and attempts to free an unallocated block. Propagate or handle these errors;
do not treat a failed allocation as a valid address.
