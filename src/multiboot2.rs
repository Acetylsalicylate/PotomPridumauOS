// --- multiboot2.rs ---

use core::slice;
use core::str;

#[repr(C)]
struct MultibootHeader {
    total_size: u32,
    reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct TagHeader {
    pub typ: u32,
    pub size: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BasicMemInfoTag {
    pub typ: u32,
    pub size: u32,
    pub mem_lower: u32, // Lower memory in KiB, typically up to 640 KiB.
    pub mem_upper: u32, // Memory above 1 MiB, in KiB.
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryMapTag {
    pub typ: u32,
    pub size: u32,
    pub entry_size: u32,
    pub entry_version: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryMapEntry {
    pub base_addr: u64,
    pub length: u64,
    pub typ: u32, // 1 = available RAM, 3 = ACPI reclaimable, 4 = ACPI NVS, 5 = bad RAM.
    pub reserved: u32,
}

pub struct MultibootInfo {
    addr: usize,
    total_size: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MultibootInfoError {
    InvalidAddress,
    InvalidHeader,
    InvalidTags,
}

impl MultibootInfo {
    /// # Safety
    /// `addr` must point to readable memory containing the Multiboot2 information structure.
    pub unsafe fn try_from_addr(addr: usize) -> Result<Self, MultibootInfoError> {
        if addr == 0 || addr & 7 != 0 {
            return Err(MultibootInfoError::InvalidAddress);
        }

        let header = unsafe { &*(addr as *const MultibootHeader) };
        let total_size = header.total_size as usize;
        if header.reserved != 0
            || total_size
                < core::mem::size_of::<MultibootHeader>() + core::mem::size_of::<TagHeader>()
            || total_size & 7 != 0
            || addr.checked_add(total_size).is_none()
        {
            return Err(MultibootInfoError::InvalidHeader);
        }

        let info = Self { addr, total_size };
        if !info.has_valid_tags() {
            return Err(MultibootInfoError::InvalidTags);
        }
        Ok(info)
    }

    pub fn total_size(&self) -> usize {
        self.total_size
    }

    pub fn tags(&self) -> TagIter {
        TagIter {
            current: self.addr + core::mem::size_of::<MultibootHeader>(),
            end: self.addr + self.total_size,
        }
    }

    fn has_valid_tags(&self) -> bool {
        let end = self.addr + self.total_size;
        let mut current = self.addr + core::mem::size_of::<MultibootHeader>();

        while current < end {
            if end - current < core::mem::size_of::<TagHeader>() {
                return false;
            }

            let tag = unsafe { &*(current as *const TagHeader) };
            let size = tag.size as usize;
            if size < core::mem::size_of::<TagHeader>() {
                return false;
            }

            let Some(tag_end) = current.checked_add(size) else {
                return false;
            };
            if tag_end > end {
                return false;
            }

            if tag.typ == 0 {
                return size == core::mem::size_of::<TagHeader>() && tag_end == end;
            }

            let Some(aligned_size) = size.checked_add(7).map(|size| size & !7) else {
                return false;
            };
            let Some(next) = current.checked_add(aligned_size) else {
                return false;
            };
            if next > end {
                return false;
            }
            current = next;
        }

        false
    }
}

pub struct TagIter {
    current: usize,
    end: usize,
}

impl Iterator for TagIter {
    type Item = &'static TagHeader;

    fn next(&mut self) -> Option<Self::Item> {
        if self.end.checked_sub(self.current)? < core::mem::size_of::<TagHeader>() {
            return None;
        }

        let tag = unsafe { &*(self.current as *const TagHeader) };

        // A type 0 tag with size 8 terminates the list.
        if tag.typ == 0 || tag.size < core::mem::size_of::<TagHeader>() as u32 {
            return None;
        }

        // Round the tag size up to the required 8-byte alignment.
        let aligned_size = (tag.size as usize).checked_add(7)? & !7;
        let next = self.current.checked_add(aligned_size)?;
        if next > self.end {
            return None;
        }
        self.current = next;

        Some(tag)
    }
}

/// Read a string from a type 1 (command line) or type 2 (bootloader name) tag.
pub fn tag_as_str(tag: &TagHeader) -> Option<&str> {
    let header_size = core::mem::size_of::<TagHeader>();
    if (tag.size as usize) <= header_size {
        return None;
    }

    let str_ptr = (tag as *const TagHeader as usize + header_size) as *const u8;
    let max_len = (tag.size as usize) - header_size;
    let bytes = unsafe { slice::from_raw_parts(str_ptr, max_len) };

    // Exclude the trailing NUL byte.
    let len = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    str::from_utf8(&bytes[..len]).ok()
}

/// Read a type 4 (basic memory information) tag.
pub fn tag_as_basic_meminfo(tag: &TagHeader) -> Option<&BasicMemInfoTag> {
    if tag.typ == 4 && (tag.size as usize) >= core::mem::size_of::<BasicMemInfoTag>() {
        Some(unsafe { &*(tag as *const TagHeader as *const BasicMemInfoTag) })
    } else {
        None
    }
}

/// Iterate over entries in a type 6 (memory map) tag.
pub fn tag_memory_map_entries(tag: &TagHeader) -> Option<MemoryMapIter> {
    let tag_size = tag.size as usize;
    let header_size = core::mem::size_of::<MemoryMapTag>();
    if tag.typ != 6 || tag_size < header_size {
        return None;
    }

    let mmap = unsafe { &*(tag as *const TagHeader as *const MemoryMapTag) };
    let base = tag as *const TagHeader as usize;
    let entry_size = mmap.entry_size as usize;
    let entries_size = tag_size - header_size;
    if entry_size < core::mem::size_of::<MemoryMapEntry>() || entries_size % entry_size != 0 {
        return None;
    }

    Some(MemoryMapIter {
        current: base.checked_add(header_size)?,
        end: base.checked_add(tag_size)?,
        entry_size,
    })
}

#[derive(Clone)]
pub struct MemoryMapIter {
    current: usize,
    end: usize,
    entry_size: usize,
}

impl Iterator for MemoryMapIter {
    type Item = &'static MemoryMapEntry;

    fn next(&mut self) -> Option<Self::Item> {
        if self.entry_size < core::mem::size_of::<MemoryMapEntry>() {
            return None;
        }
        let next = self.current.checked_add(self.entry_size)?;
        if next > self.end {
            return None;
        }
        let entry = unsafe { &*(self.current as *const MemoryMapEntry) };
        self.current = next;
        Some(entry)
    }
}
