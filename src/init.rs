use core::fmt::Write;

use crate::multiboot2::{
    MemoryMapEntry, MultibootInfo, MultibootInfoError, tag_as_basic_meminfo, tag_as_str,
    tag_memory_map_entries,
};
use crate::vga::VgaWriter;

const LEGACY_LOW_MEMORY_END: u64 = 0x9FC00;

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

pub fn multiboot2_info(addr: usize, vga: &mut VgaWriter) -> Result<(), MultibootInfoError> {
    let info = unsafe { MultibootInfo::try_from_addr(addr)? };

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
                if let Some(entries) = tag_memory_map_entries(tag) {
                    write_memory_map(entries, addr, info.total_size(), vga);
                }
            }
            _ => {}
        }
    }

    Ok(())
}

fn write_memory_map(
    entries: impl Iterator<Item = &'static MemoryMapEntry>,
    info_addr: usize,
    info_size: usize,
    vga: &mut VgaWriter,
) {
    let kernel_start = core::ptr::addr_of!(_kernel_start) as u64;
    let kernel_end = core::ptr::addr_of!(_kernel_end) as u64;
    let info_start = info_addr as u64;
    let info_end = info_start.saturating_add(info_size as u64);

    // These ranges must not be handed to a future physical memory allocator.
    let reserved_ranges = [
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
    ];

    let _ = writeln!(vga, "Memory Map:");
    for entry in entries {
        let entry_start = entry.base_addr;
        let entry_end = entry_start.saturating_add(entry.length);
        if entry_start >= entry_end {
            continue;
        }

        // Split each firmware range at reservation boundaries before labeling it.
        let mut boundaries = [0u64; 8];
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
