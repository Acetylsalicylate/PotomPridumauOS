use alloc::alloc::{alloc, dealloc};
use core::alloc::Layout;
use core::fmt::Write;

use crate::framebuffer;
use crate::heap::{self, HeapError};
use crate::mem::{self, FrameAllocatorError, PhysicalMemoryRegion};
use crate::multiboot2::{
    MemoryMapEntry, MultibootInfo, MultibootInfoError, tag_as_basic_meminfo, tag_as_str,
    tag_memory_map_entries,
};
use crate::vga::VgaWriter;
use crate::vm::{self, VirtualMemoryError};

const LEGACY_LOW_MEMORY_END: u64 = 0x100000;

unsafe extern "C" {
    static _kernel_start: u8;
    static _kernel_end: u8;
}

#[derive(Clone, Copy)]
struct MemoryRange {
    start: u64,
    end: u64,
    label: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InitError {
    InvalidMultibootInfo(MultibootInfoError),
    MissingMemoryMap,
    InvalidMemoryMap,
    PhysicalMemory(FrameAllocatorError),
    VirtualMemory(VirtualMemoryError),
    Heap(HeapError),
    AllocatorSelfCheckFailed,
    VirtualMemorySelfCheckFailed,
    HeapSelfCheckFailed,
}

pub fn multiboot2_info(
    addr: usize,
    vga: &mut VgaWriter,
) -> Result<Option<framebuffer::Mode>, InitError> {
    let info =
        unsafe { MultibootInfo::try_from_addr(addr) }.map_err(InitError::InvalidMultibootInfo)?;
    let display = info.tags().find_map(framebuffer::Mode::from_tag);
    let reserved_ranges = reserved_memory_ranges(addr, info.total_size(), display);
    let physical_regions = reserved_ranges.map(|range| PhysicalMemoryRegion {
        start: range.start,
        end: range.end,
    });
    let mut allocator_initialized = false;

    for tag in info.tags() {
        match tag.typ {
            1 => {
                if let Some(cmd) = tag_as_str(tag) {
                    let _ = writeln!(vga, "Cmdline: {}", cmd);
                }
            }
            2 => {
                if let Some(name) = tag_as_str(tag) {
                    let _ = writeln!(vga, "Bootloader: {}", name);
                }
            }
            4 => {
                if let Some(mem) = tag_as_basic_meminfo(tag) {
                    let _ = writeln!(
                        vga,
                        "Memory: lower={} KiB, upper={} KiB",
                        mem.mem_lower, mem.mem_upper
                    );
                }
            }
            6 => {
                let entries = tag_memory_map_entries(tag).ok_or(InitError::InvalidMemoryMap)?;
                if !allocator_initialized {
                    let allocator_entries =
                        tag_memory_map_entries(tag).ok_or(InitError::InvalidMemoryMap)?;
                    let initial_free_frames =
                        mem::init_physical_allocator(allocator_entries.clone(), &physical_regions)
                            .map_err(InitError::PhysicalMemory)?;
                    check_physical_allocator(initial_free_frames)?;
                    let free_frames = mem::free_frame_count().map_err(InitError::PhysicalMemory)?;
                    vm::initialize(allocator_entries).map_err(InitError::VirtualMemory)?;

                    let vm_free_frames =
                        mem::free_frame_count().map_err(InitError::PhysicalMemory)?;
                    let probe_frame = mem::allocate_frame().map_err(InitError::PhysicalMemory)?;
                    let probe_virtual_address = 0xFFFF_8000_0000_0000;
                    vm::map_page(
                        probe_virtual_address,
                        probe_frame,
                        vm::PageFlags::KERNEL_READ_WRITE,
                    )
                    .map_err(InitError::VirtualMemory)?;
                    let translated =
                        vm::translate(probe_virtual_address).map_err(InitError::VirtualMemory)?;
                    if vm::map_page(
                        probe_virtual_address,
                        probe_frame,
                        vm::PageFlags::KERNEL_READ_WRITE,
                    ) != Err(VirtualMemoryError::AlreadyMapped)
                        || vm::translate(probe_virtual_address + 0xABC) != Ok(probe_frame + 0xABC)
                    {
                        return Err(InitError::VirtualMemorySelfCheckFailed);
                    }
                    let unmapped =
                        vm::unmap_page(probe_virtual_address).map_err(InitError::VirtualMemory)?;
                    mem::free_frame(probe_frame).map_err(InitError::PhysicalMemory)?;
                    if vm::translate(vm::ram_address(probe_frame)) != Ok(probe_frame)
                        || vm::unmap_page(0x100000) != Err(VirtualMemoryError::InvalidFlags)
                        || vm::unmap_page(vm::ram_address(probe_frame))
                            != Err(VirtualMemoryError::InvalidFlags)
                        || translated != probe_frame
                        || unmapped != probe_frame
                        || vm::translate(probe_virtual_address)
                            != Err(VirtualMemoryError::NotMapped)
                        || vm::unmap_page(probe_virtual_address)
                            != Err(VirtualMemoryError::NotMapped)
                        || mem::free_frame_count().map_err(InitError::PhysicalMemory)?
                            != vm_free_frames
                    {
                        return Err(InitError::VirtualMemorySelfCheckFailed);
                    }

                    heap::initialize().map_err(InitError::Heap)?;
                    check_heap_allocator()?;
                    vm::check_user_mappings().map_err(InitError::VirtualMemory)?;

                    let _ = writeln!(
                        vga,
                        "Physical frame allocator: {} free frames ({} KiB each)",
                        free_frames,
                        mem::FRAME_SIZE / 1024
                    );
                    let _ = writeln!(vga, "Virtual memory manager: 4-level paging active");
                    let _ = writeln!(
                        vga,
                        "Heap allocator: initialized ({} MiB virtual capacity)",
                        heap::HEAP_CAPACITY / (1024 * 1024)
                    );
                    let _ = writeln!(vga, "Memory self-tests: passed");
                    allocator_initialized = true;
                }
                write_memory_map(entries, &reserved_ranges, vga);
            }
            _ => {}
        }
    }

    if !allocator_initialized {
        return Err(InitError::MissingMemoryMap);
    }

    Ok(display)
}

fn check_physical_allocator(expected_free_frames: usize) -> Result<(), InitError> {
    let frame = mem::allocate_frame().map_err(InitError::PhysicalMemory)?;
    if !mem::is_frame_allocated(frame).map_err(InitError::PhysicalMemory)?
        || mem::free_frame(frame + 1) != Err(FrameAllocatorError::UnalignedAddress)
    {
        return Err(InitError::AllocatorSelfCheckFailed);
    }

    mem::free_frame(frame).map_err(InitError::PhysicalMemory)?;
    if mem::is_frame_allocated(frame).map_err(InitError::PhysicalMemory)?
        || mem::free_frame(frame) != Err(FrameAllocatorError::FrameNotAllocated)
        || mem::allocate_block(u8::MAX) != Err(FrameAllocatorError::InvalidOrder)
    {
        return Err(InitError::AllocatorSelfCheckFailed);
    }

    let mut frames = [0u64; 32];
    for frame in &mut frames {
        *frame = mem::allocate_frame().map_err(InitError::PhysicalMemory)?;
    }
    let mut buddy_start = None;
    for first in 0..frames.len() {
        for second in first + 1..frames.len() {
            let first_index = frames[first] / mem::FRAME_SIZE as u64;
            let second_index = frames[second] / mem::FRAME_SIZE as u64;
            if first_index ^ 1 == second_index {
                let start = frames[first].min(frames[second]);
                buddy_start = Some(buddy_start.map_or(start, |current: u64| current.min(start)));
            }
        }
    }
    for frame in frames {
        mem::free_frame(frame).map_err(InitError::PhysicalMemory)?;
    }

    let expected_start = buddy_start.ok_or(InitError::AllocatorSelfCheckFailed)?;
    if !mem::block_is_free_or_coalesced(expected_start, 1).map_err(InitError::PhysicalMemory)? {
        return Err(InitError::AllocatorSelfCheckFailed);
    }
    let merged = mem::allocate_block(1).map_err(InitError::PhysicalMemory)?;
    mem::free_block(merged).map_err(InitError::PhysicalMemory)?;

    let block = mem::allocate_block(2).map_err(InitError::PhysicalMemory)?;
    if block.frame_count() != 4 || block.start_address() % (mem::FRAME_SIZE as u64 * 4) != 0 {
        return Err(InitError::AllocatorSelfCheckFailed);
    }
    mem::free_block(block).map_err(InitError::PhysicalMemory)?;

    if mem::free_frame_count().map_err(InitError::PhysicalMemory)? != expected_free_frames {
        return Err(InitError::AllocatorSelfCheckFailed);
    }
    Ok(())
}

fn check_heap_allocator() -> Result<(), InitError> {
    let layout = Layout::from_size_align(5000, 4096).map_err(|_| InitError::HeapSelfCheckFailed)?;
    let allocation = unsafe { alloc(layout) };
    if allocation.is_null() {
        return Err(InitError::HeapSelfCheckFailed);
    }

    let aligned = (allocation as usize) % layout.align() == 0;
    unsafe { allocation.write_bytes(0xA5, layout.size()) };
    let contents_valid =
        (0..layout.size()).all(|index| unsafe { allocation.add(index).read_volatile() == 0xA5 });
    unsafe { dealloc(allocation, layout) };
    if !aligned || !contents_valid {
        return Err(InitError::HeapSelfCheckFailed);
    }

    let small_layout =
        Layout::from_size_align(64, 16).map_err(|_| InitError::HeapSelfCheckFailed)?;
    let allocation = unsafe { alloc(small_layout) };
    if allocation.is_null() {
        return Err(InitError::HeapSelfCheckFailed);
    }
    unsafe { dealloc(allocation, small_layout) };
    Ok(())
}

fn reserved_memory_ranges(
    info_addr: usize,
    info_size: usize,
    display: Option<framebuffer::Mode>,
) -> [MemoryRange; 4] {
    let kernel_start = core::ptr::addr_of!(_kernel_start) as u64;
    let kernel_end = core::ptr::addr_of!(_kernel_end) as u64;
    let info_start = info_addr as u64;
    let info_end = info_start.saturating_add(info_size as u64);
    let (display_start, display_end) = display.map_or((0, 0), |mode| {
        (mode.physical, mode.physical + mode.byte_len())
    });

    [
        MemoryRange {
            start: 0,
            end: LEGACY_LOW_MEMORY_END,
            label: "Reserved (legacy low memory)",
        },
        MemoryRange {
            start: kernel_start,
            end: kernel_end,
            label: "Used (kernel image)",
        },
        MemoryRange {
            start: info_start,
            end: info_end,
            label: "Used (Multiboot2 information)",
        },
        MemoryRange {
            start: display_start,
            end: display_end,
            label: "Used (framebuffer)",
        },
    ]
}

fn write_memory_map(
    entries: impl Iterator<Item = &'static MemoryMapEntry>,
    reserved_ranges: &[MemoryRange],
    vga: &mut VgaWriter,
) {
    let _ = writeln!(vga, "Memory Map:");
    for entry in entries {
        let entry_start = entry.base_addr;
        let entry_end = entry_start.saturating_add(entry.length);
        if entry_start >= entry_end {
            continue;
        }

        // Split each firmware range at reservation boundaries before labeling it.
        let mut boundaries = [0u64; 2 + 2 * 4];
        let mut boundary_count = 2;
        boundaries[0] = entry_start;
        boundaries[1] = entry_end;
        for range in reserved_ranges {
            if range.start > entry_start && range.start < entry_end {
                boundaries[boundary_count] = range.start;
                boundary_count += 1;
            }
            if range.end > entry_start && range.end < entry_end {
                boundaries[boundary_count] = range.end;
                boundary_count += 1;
            }
        }
        boundaries[..boundary_count].sort_unstable();

        let mut unique_count = 1;
        for index in 1..boundary_count {
            if boundaries[index] != boundaries[unique_count - 1] {
                boundaries[unique_count] = boundaries[index];
                unique_count += 1;
            }
        }

        for segment in boundaries[..unique_count].windows(2) {
            let start = segment[0];
            let end = segment[1];
            let label = reserved_ranges
                .iter()
                .find(|range| range.start <= start && end <= range.end)
                .map(|range| range.label)
                .unwrap_or_else(|| memory_type_label(entry.typ));

            let _ = writeln!(
                vga,
                "  0x{:08X} - 0x{:08X} ({} KiB) [{}]",
                start,
                end,
                (end - start) / 1024,
                label
            );
        }
    }
}

fn memory_type_label(memory_type: u32) -> &'static str {
    match memory_type {
        1 => "Available",
        2 => "Reserved",
        3 => "ACPI Reclaimable",
        4 => "ACPI NVS",
        5 => "Bad RAM",
        _ => "Other",
    }
}
