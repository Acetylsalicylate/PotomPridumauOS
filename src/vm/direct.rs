//! Permanent supervisor mappings shared by every CR3.
//! Прямое отображение RAM в верхней половине адресного пространства (HHDM).
//! Для выделенного фрейма виртуальный адрес равен DIRECT + физический адрес.
use super::*;
use crate::multiboot2::MemoryMapEntry;
use core::arch::x86_64::__cpuid;

// Probe, heap, xHCI, MSI-X, framebuffer and local APIC. A new kernel
// region needs its PDPT installed before the first user root is copied.
const SLOTS: [usize; 6] = [256, 288, 320, 322, 324, 511];
pub(super) fn dynamic_slot(index: usize) -> bool {
    SLOTS.contains(&index)
}

/// Бит NXE в EFER настраивается отдельно на каждом логическом процессоре.
/// До его включения процессор считает бит NX в записи страницы зарезервированным.
pub(crate) fn enable_nx() -> bool {
    if __cpuid(0x80000000).eax < 0x80000001 || __cpuid(0x80000001).edx & (1 << 20) == 0 {
        return false;
    }
    unsafe {
        asm!("rdmsr","or eax, 1 << 11","wrmsr",in("ecx") 0xc0000080u32,out("eax") _,out("edx") _,options(nostack));
    }
    true
}

/// Вызывающий код должен передать адрес доступной RAM. Прибавление
/// смещения само по себе не создаёт отображение для пропусков в карте памяти.
pub(crate) fn ram_address(frame: u64) -> u64 {
    debug_assert!(frame < mem::MAX_MANAGED_PHYSICAL_ADDRESS);
    DIRECT + frame
}

pub(super) fn data_frame() -> Result<u64, VirtualMemoryError> {
    let frame = mem::allocate_frame().map_err(VirtualMemoryError::PhysicalMemory)?;
    unsafe {
        core::ptr::write_bytes(ram_address(frame) as *mut u8, 0, PAGE_SIZE);
    }
    Ok(frame)
}

// Boot only. Match the allocator's rounding and reserved-range precedence.
pub(super) fn install(
    root: u64,
    entries: impl Iterator<Item = &'static MemoryMapEntry> + Clone,
) -> Result<(), VirtualMemoryError> {
    let slot = page_table_indexes(DIRECT)[0];
    for i in SLOTS.into_iter().chain([slot]) {
        if read_entry(root, i)? != 0 {
            return Err(VirtualMemoryError::AlreadyMapped);
        }
        write_entry(root, i, allocate_table_frame()? | PRESENT | WRITABLE)?;
    }
    let pdpt = kernel_child(read_entry(root, slot)?)?;
    let flags = PRESENT | WRITABLE | nx_flag();
    for g in 0..(mem::MAX_MANAGED_PHYSICAL_ADDRESS >> 30) {
        let pd = allocate_table_frame()?;
        write_entry(pdpt, g as usize, pd | PRESENT | WRITABLE)?;
        for d in 0..ENTRY_COUNT {
            let base = (g << 30) + ((d as u64) << 21);
            let mut available = [false; ENTRY_COUNT];
            // Сначала включаем целые страницы RAM. Затем исключаем каждую страницу,
            // которую хотя бы частично перекрывает зарезервированный диапазон прошивки.
            for usable in [true, false] {
                for e in entries.clone().filter(|e| (e.typ == 1) == usable) {
                    let start = e.base_addr.max(base);
                    let end = e.base_addr.saturating_add(e.length).min(base + (1 << 21));
                    if start >= end {
                        continue;
                    }
                    let first =
                        ((start - base + if usable { PAGE_MASK } else { 0 }) >> 12) as usize;
                    let last = ((end - base + if usable { 0 } else { PAGE_MASK }) >> 12) as usize;
                    if first < last {
                        available[first..last].fill(usable);
                    }
                }
            }
            // Сплошной участок покрываем одной записью на 2 МиБ. На границах
            // диапазонов нужна отдельная таблица, чтобы оставить пропуски недоступными.
            if available.iter().all(|&v| v) {
                write_entry(pd, d, base | flags | HUGE_PAGE)?;
            } else if available.contains(&true) {
                let table = allocate_table_frame()?;
                for (i, valid) in available.into_iter().enumerate() {
                    if valid {
                        write_entry(table, i, (base + i as u64 * PAGE_SIZE as u64) | flags)?;
                    }
                }
                write_entry(pd, d, table | PRESENT | WRITABLE)?;
            }
        }
    }
    Ok(())
}
