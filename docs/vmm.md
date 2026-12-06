# Virtual Memory Manager (VMM)

The VMM implementation is in [`src/vm.rs`](../src/vm.rs), exposed as the
`vm` module. It operates on the active x86_64 page tables rather than creating
independent address spaces.

## Current model

- `vm::initialize()` verifies that paging and PAE are enabled, then adopts the
  root table in `CR3`.
- The manager walks four-level x86_64 page tables (PML4, PDPT, page directory,
  and page table) and supports 4 KiB mappings.
- Virtual addresses must be canonical. Mapping addresses and physical frame
  addresses must be 4 KiB aligned.
- Physical addresses must be below `mem::MAX_MANAGED_PHYSICAL_ADDRESS` (4 GiB).
- Page-table pages come from the PMM, are zeroed, and must be directly
  accessible in the initial identity map below 1 GiB.
- When a requested 4 KiB operation encounters a 1 GiB or 2 MiB huge-page
  mapping, the manager splits that mapping into lower-level entries.
- A spinlock serializes table updates. The affected page is invalidated on the
  CPU making the change.

The bootloader's initial mappings are shared by all CPUs. The VMM currently
does not create per-process address spaces or broadcast TLB shootdowns to other
CPUs. Avoid concurrently changing a mapping that may be cached or in use on
another CPU.

## Page flags

Combine `PageFlags` using `|`:

```rust
let flags = vm::PageFlags::PRESENT | vm::PageFlags::WRITABLE;
```

Available flags include `PRESENT`, `WRITABLE`, `USER`, `WRITE_THROUGH`,
`CACHE_DISABLE`, and `GLOBAL`. `KERNEL_READ_ONLY` and `KERNEL_READ_WRITE` are
convenience presets. A mapping must include `PRESENT`.

## Mapping API

Map one physical page at an unused virtual address:

```rust
vm::map_page(virtual_address, physical_address, vm::PageFlags::KERNEL_READ_WRITE)?;
```

The physical frame is not allocated or freed by `map_page`; callers must
manage its lifetime with the PMM. Existing mappings return
`VirtualMemoryError::AlreadyMapped`.

Translate a virtual address to a physical address. The offset within the page
is preserved:

```rust
let physical_address = vm::translate(virtual_address)?;
```

Remove a 4 KiB mapping:

```rust
let physical_address = vm::unmap_page(virtual_address)?;
```

`unmap_page` returns the physical address that was mapped. It does **not** free
that data frame. Empty page-table pages created by the VMM are reclaimed and
returned to the PMM when possible.

## Errors and initialization order

`VirtualMemoryError` reports invalid addresses or flags, duplicate or missing
mappings, unsupported page-table layouts, inaccessible page-table pages, and
underlying PMM failures. Call `vm::initialize()` after the PMM has been
initialized. Mapping, unmapping, and translation require successful VMM
initialization.

The boot self-check in `src/init.rs` exercises mapping, duplicate-map
rejection, translation with an offset, unmapping, and frame-count preservation.
