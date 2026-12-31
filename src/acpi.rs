//! Read-only boot-time discovery of ACPI tables shared by SMP and timers.
use crate::multiboot2::{MultibootInfo, TagHeader};
use crate::vm::{self, PageFlags};

pub(crate) fn table(info_addr: usize, signature: &[u8; 4]) -> Option<&'static [u8]> {
    let info = unsafe { MultibootInfo::try_from_addr(info_addr) }.ok()?;
    for tag in info.tags().filter(|tag| matches!(tag.typ, 14 | 15)) {
        let size = (tag.size as usize).checked_sub(size_of::<TagHeader>())?;
        // The Multiboot tag iterator validated the full tag including payload.
        let rsdp = unsafe {
            core::slice::from_raw_parts(core::ptr::from_ref(tag).add(1).cast::<u8>(), size)
        };
        if let Some(table) = from_rsdp(rsdp, signature) {
            return Some(table);
        }
    }
    None
}

fn from_rsdp(rsdp: &[u8], signature: &[u8; 4]) -> Option<&'static [u8]> {
    if rsdp.get(..8)? != b"RSD PTR " || checksum(rsdp.get(..20)?) != 0 {
        return None;
    }
    if rsdp[15] >= 2 {
        let length = u32::from_le_bytes(rsdp.get(20..24)?.try_into().ok()?) as usize;
        if length < 36 || checksum(rsdp.get(..length)?) != 0 {
            return None;
        }
        let xsdt = u64::from_le_bytes(rsdp[24..32].try_into().unwrap());
        if let Some(table) = find(xsdt, true, signature) {
            return Some(table);
        }
    }
    let rsdt = u32::from_le_bytes(rsdp[16..20].try_into().unwrap());
    find(u64::from(rsdt), false, signature)
}

fn validated(address: u64, signature: &[u8; 4]) -> Option<&'static [u8]> {
    let header = physical_slice(address, 36)?;
    let length = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if &header[..4] != signature || !(36..=1 << 20).contains(&length) {
        return None;
    }
    let bytes = physical_slice(address, length)?;
    (checksum(bytes) == 0).then_some(bytes)
}

fn find(address: u64, xsdt: bool, signature: &[u8; 4]) -> Option<&'static [u8]> {
    let root = validated(address, if xsdt { b"XSDT" } else { b"RSDT" })?;
    let width = if xsdt { 8 } else { 4 };
    let mut entries = root[36..].chunks_exact(width);
    if !entries.remainder().is_empty() {
        return None;
    }
    entries.find_map(|entry| {
        let mut address = [0; 8];
        address[..width].copy_from_slice(entry);
        validated(u64::from_le_bytes(address), signature)
    })
}

fn physical_slice(address: u64, size: usize) -> Option<&'static [u8]> {
    let end = address.checked_add(size as u64)?;
    if address == 0 || end > crate::mem::MAX_MANAGED_PHYSICAL_ADDRESS {
        return None;
    }
    // ACPI tables can reside in firmware-reserved memory outside the
    // identity map. Keep their read-only mappings alive for the static slices.
    let start = if end <= 1 << 30 {
        address
    } else {
        // Несколько таблиц прошивки могут занимать одну страницу. Повторно
        // используем отображение, только если физический адрес совпадает.
        const ACPI_BASE: u64 = 0xffff_8001_0000_0000;
        let page_size = vm::PAGE_SIZE as u64;
        for page in (address & !(page_size - 1)..end).step_by(vm::PAGE_SIZE) {
            let va = ACPI_BASE + page;
            match vm::map_page(va, page, PageFlags::KERNEL_READ_ONLY) {
                Ok(()) => {}
                Err(vm::VirtualMemoryError::AlreadyMapped) if vm::translate(va) == Ok(page) => {}
                _ => return None,
            }
        }
        ACPI_BASE + address
    };
    Some(unsafe { core::slice::from_raw_parts(start as *const u8, size) })
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte))
}
