use alloc::vec::Vec;
use core::arch::asm;
use core::hint::spin_loop;
use core::ops::BitOr;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::mem::{self, FrameAllocatorError};

pub const PAGE_SIZE: usize = mem::FRAME_SIZE;

const ENTRY_COUNT: usize = 512;
const IDENTITY_MAP_LIMIT: u64 = 1 << 30;
const PAGE_MASK: u64 = (PAGE_SIZE as u64) - 1;
const PAGE_TABLE_ADDRESS_MASK: u64 = 0x000F_FFFF_FFFF_F000;
const LARGE_PAGE_2M_ADDRESS_MASK: u64 = 0x000F_FFFF_FFE0_0000;
const LARGE_PAGE_1G_ADDRESS_MASK: u64 = 0x000F_FFFF_C000_0000;
const PRESENT: u64 = 1 << 0;
const WRITABLE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
const WRITE_THROUGH: u64 = 1 << 3;
const CACHE_DISABLE: u64 = 1 << 4;
const ACCESSED: u64 = 1 << 5;
const HUGE_PAGE: u64 = 1 << 7;
const GLOBAL: u64 = 1 << 8;
const SHARED_USER_FRAME: u64 = 1 << 9;
const LARGE_PAGE_PAT: u64 = 1 << 12;
const NO_EXECUTE: u64 = 1 << 63;
const PROTECTION_KEY_MASK: u64 = 0xF << 59;
const LEAF_ATTRIBUTE_MASK: u64 = 0x1FFF | NO_EXECUTE | PROTECTION_KEY_MASK;
const DIRECTORY_FLAGS: u64 = PRESENT | WRITABLE | USER | ACCESSED;
const INTERRUPT_FLAG: usize = 1 << 9;

static INITIALIZED: AtomicBool = AtomicBool::new(false);
static LOCKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PageFlags(u64);

impl PageFlags {
    pub const PRESENT: Self = Self(PRESENT);
    pub const WRITABLE: Self = Self(WRITABLE);
    pub const USER: Self = Self(USER);
    pub const WRITE_THROUGH: Self = Self(WRITE_THROUGH);
    pub const CACHE_DISABLE: Self = Self(CACHE_DISABLE);
    pub const GLOBAL: Self = Self(GLOBAL);
    pub const KERNEL_READ_ONLY: Self = Self(PRESENT);
    pub const KERNEL_READ_WRITE: Self = Self(PRESENT | WRITABLE);

    pub const fn bits(self) -> u64 {
        self.0
    }
}

impl BitOr for PageFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VirtualMemoryError {
    AlreadyInitialized,
    NotInitialized,
    PagingDisabled,
    NonCanonicalAddress,
    UnalignedVirtualAddress,
    UnalignedPhysicalAddress,
    PhysicalAddressOutOfRange,
    InvalidFlags,
    InvalidPageTable,
    PageTableNotDirectlyMapped,
    AlreadyMapped,
    NotMapped,
    PhysicalMemory(FrameAllocatorError),
}

#[derive(Clone, Copy)]
enum TableLevel {
    Pml4,
    Pdpt,
    PageDirectory,
}

/// Initialize the manager for the active four-level x86_64 page tables.
pub fn initialize() -> Result<(), VirtualMemoryError> {
    let _lock = VmLock::acquire();
    if INITIALIZED.load(Ordering::Relaxed) {
        return Err(VirtualMemoryError::AlreadyInitialized);
    }

    let cr0: u64;
    let cr4: u64;
    unsafe {
        asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack, preserves_flags));
        asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
    }
    if cr0 & (1 << 31) == 0 || cr4 & (1 << 5) == 0 {
        return Err(VirtualMemoryError::PagingDisabled);
    }

    let root = read_cr3() & PAGE_TABLE_ADDRESS_MASK;
    ensure_directly_mapped_table(root)?;
    INITIALIZED.store(true, Ordering::Release);
    Ok(())
}

/// Map one aligned physical page at an unused canonical virtual address.
pub fn map_page(
    virtual_address: u64,
    physical_address: u64,
    flags: PageFlags,
) -> Result<(), VirtualMemoryError> {
    map_page_below(
        virtual_address,
        physical_address,
        flags,
        mem::MAX_MANAGED_PHYSICAL_ADDRESS,
    )
}

/// Map a PCI MMIO page, including BARs above the frame allocator's RAM range.
pub(crate) fn map_mmio_page(
    virtual_address: u64,
    physical_address: u64,
) -> Result<(), VirtualMemoryError> {
    use core::arch::x86_64::__cpuid;
    let bits = if __cpuid(0x8000_0000).eax >= 0x8000_0008 {
        (__cpuid(0x8000_0008).eax & 0xff).min(52)
    } else {
        36
    };
    map_page_below(
        virtual_address,
        physical_address,
        PageFlags::KERNEL_READ_WRITE | PageFlags::CACHE_DISABLE | PageFlags::WRITE_THROUGH,
        1 << bits,
    )
}

fn map_page_below(
    virtual_address: u64,
    physical_address: u64,
    flags: PageFlags,
    physical_limit: u64,
) -> Result<(), VirtualMemoryError> {
    let _lock = VmLock::acquire();
    ensure_initialized()?;
    validate_virtual_address(virtual_address)?;
    if virtual_address & PAGE_MASK != 0 {
        return Err(VirtualMemoryError::UnalignedVirtualAddress);
    }
    if physical_address & PAGE_MASK != 0 {
        return Err(VirtualMemoryError::UnalignedPhysicalAddress);
    }
    if physical_address >= physical_limit {
        return Err(VirtualMemoryError::PhysicalAddressOutOfRange);
    }
    if flags.0 & PRESENT == 0 {
        return Err(VirtualMemoryError::InvalidFlags);
    }

    match translate_locked(virtual_address) {
        Ok(_) => return Err(VirtualMemoryError::AlreadyMapped),
        Err(VirtualMemoryError::NotMapped) => {}
        Err(error) => return Err(error),
    }

    let indexes = page_table_indexes(virtual_address);
    let root = read_cr3() & PAGE_TABLE_ADDRESS_MASK;
    let pdpt = ensure_table(root, indexes[0], TableLevel::Pml4, true, flags)?
        .ok_or(VirtualMemoryError::InvalidPageTable)?;
    let page_directory = ensure_table(pdpt, indexes[1], TableLevel::Pdpt, true, flags)?
        .ok_or(VirtualMemoryError::InvalidPageTable)?;
    let page_table = ensure_table(
        page_directory,
        indexes[2],
        TableLevel::PageDirectory,
        true,
        flags,
    )?
    .ok_or(VirtualMemoryError::InvalidPageTable)?;

    let entry = read_entry(page_table, indexes[3])?;
    if entry & PRESENT != 0 {
        return Err(VirtualMemoryError::AlreadyMapped);
    }
    write_entry(page_table, indexes[3], physical_address | flags.0)?;
    invalidate_page(virtual_address);
    Ok(())
}

/// Remove a 4 KiB mapping and return its physical page address.
pub fn unmap_page(virtual_address: u64) -> Result<u64, VirtualMemoryError> {
    let _lock = VmLock::acquire();
    ensure_initialized()?;
    validate_virtual_address(virtual_address)?;
    if virtual_address & PAGE_MASK != 0 {
        return Err(VirtualMemoryError::UnalignedVirtualAddress);
    }

    let indexes = page_table_indexes(virtual_address);
    let root = read_cr3() & PAGE_TABLE_ADDRESS_MASK;
    let pdpt = ensure_table(
        root,
        indexes[0],
        TableLevel::Pml4,
        false,
        PageFlags::PRESENT,
    )?
    .ok_or(VirtualMemoryError::NotMapped)?;
    let page_directory = ensure_table(
        pdpt,
        indexes[1],
        TableLevel::Pdpt,
        false,
        PageFlags::PRESENT,
    )?
    .ok_or(VirtualMemoryError::NotMapped)?;
    let page_table = ensure_table(
        page_directory,
        indexes[2],
        TableLevel::PageDirectory,
        false,
        PageFlags::PRESENT,
    )?
    .ok_or(VirtualMemoryError::NotMapped)?;

    let entry = read_entry(page_table, indexes[3])?;
    if entry & PRESENT == 0 {
        return Err(VirtualMemoryError::NotMapped);
    }
    write_entry(page_table, indexes[3], 0)?;
    invalidate_page(virtual_address);
    if release_empty_table(page_directory, indexes[2], page_table)? {
        if release_empty_table(pdpt, indexes[1], page_directory)? {
            release_empty_table(root, indexes[0], pdpt)?;
        }
    }
    Ok(entry & PAGE_TABLE_ADDRESS_MASK)
}

/// Translate a canonical virtual address, including its page offset.
pub fn translate(virtual_address: u64) -> Result<u64, VirtualMemoryError> {
    let _lock = VmLock::acquire();
    ensure_initialized()?;
    validate_virtual_address(virtual_address)?;
    translate_locked(virtual_address)
}

fn translate_locked(virtual_address: u64) -> Result<u64, VirtualMemoryError> {
    let indexes = page_table_indexes(virtual_address);
    let root = read_cr3() & PAGE_TABLE_ADDRESS_MASK;

    let pml4_entry = read_entry(root, indexes[0])?;
    if pml4_entry & PRESENT == 0 {
        return Err(VirtualMemoryError::NotMapped);
    }
    if pml4_entry & HUGE_PAGE != 0 {
        return Err(VirtualMemoryError::InvalidPageTable);
    }

    let pdpt_entry = read_entry(pml4_entry & PAGE_TABLE_ADDRESS_MASK, indexes[1])?;
    if pdpt_entry & PRESENT == 0 {
        return Err(VirtualMemoryError::NotMapped);
    }
    if pdpt_entry & HUGE_PAGE != 0 {
        return Ok((pdpt_entry & LARGE_PAGE_1G_ADDRESS_MASK) | (virtual_address & ((1 << 30) - 1)));
    }

    let directory_entry = read_entry(pdpt_entry & PAGE_TABLE_ADDRESS_MASK, indexes[2])?;
    if directory_entry & PRESENT == 0 {
        return Err(VirtualMemoryError::NotMapped);
    }
    if directory_entry & HUGE_PAGE != 0 {
        return Ok(
            (directory_entry & LARGE_PAGE_2M_ADDRESS_MASK) | (virtual_address & ((1 << 21) - 1))
        );
    }

    let page_entry = read_entry(directory_entry & PAGE_TABLE_ADDRESS_MASK, indexes[3])?;
    if page_entry & PRESENT == 0 {
        return Err(VirtualMemoryError::NotMapped);
    }
    Ok((page_entry & PAGE_TABLE_ADDRESS_MASK) | (virtual_address & PAGE_MASK))
}

fn ensure_table(
    parent: u64,
    index: usize,
    level: TableLevel,
    create_if_missing: bool,
    flags: PageFlags,
) -> Result<Option<u64>, VirtualMemoryError> {
    let mut entry = read_entry(parent, index)?;
    if entry & PRESENT == 0 {
        if !create_if_missing {
            return Ok(None);
        }

        let child = allocate_table_frame()?;
        write_entry(parent, index, child | directory_flags(flags))?;
        return Ok(Some(child));
    }

    if entry & HUGE_PAGE != 0 {
        split_large_page(parent, index, level, entry)?;
        entry = read_entry(parent, index)?;
    }

    let required = directory_flags(flags);
    if entry & required != required {
        entry |= required;
        write_entry(parent, index, entry)?;
    }
    Ok(Some(entry & PAGE_TABLE_ADDRESS_MASK))
}

fn split_large_page(
    parent: u64,
    index: usize,
    level: TableLevel,
    old_entry: u64,
) -> Result<(), VirtualMemoryError> {
    let child_table = match level {
        TableLevel::Pml4 => return Err(VirtualMemoryError::InvalidPageTable),
        TableLevel::Pdpt | TableLevel::PageDirectory => allocate_table_frame()?,
    };
    match level {
        TableLevel::Pdpt => {
            let base = old_entry & LARGE_PAGE_1G_ADDRESS_MASK;
            let flags = old_entry & LEAF_ATTRIBUTE_MASK;
            for entry_index in 0..ENTRY_COUNT {
                let address = base + (entry_index as u64 * (1 << 21));
                write_entry(child_table, entry_index, address | flags)?;
            }
        }
        TableLevel::PageDirectory => {
            let base = old_entry & LARGE_PAGE_2M_ADDRESS_MASK;
            let mut flags = old_entry & LEAF_ATTRIBUTE_MASK;
            let pat = flags & LARGE_PAGE_PAT != 0;
            flags &= !(HUGE_PAGE | LARGE_PAGE_PAT);
            if pat {
                flags |= HUGE_PAGE;
            }
            for entry_index in 0..ENTRY_COUNT {
                let address = base + (entry_index as u64 * PAGE_SIZE as u64);
                write_entry(child_table, entry_index, address | flags)?;
            }
        }
        TableLevel::Pml4 => return Err(VirtualMemoryError::InvalidPageTable),
    }

    write_entry(parent, index, child_table | (old_entry & DIRECTORY_FLAGS))
}

fn release_empty_table(
    parent: u64,
    parent_index: usize,
    table: u64,
) -> Result<bool, VirtualMemoryError> {
    for index in 0..ENTRY_COUNT {
        if read_entry(table, index)? & PRESENT != 0 {
            return Ok(false);
        }
    }
    if !mem::is_frame_allocated(table).map_err(VirtualMemoryError::PhysicalMemory)? {
        return Ok(false);
    }

    write_entry(parent, parent_index, 0)?;
    mem::free_frame(table).map_err(VirtualMemoryError::PhysicalMemory)?;
    Ok(true)
}

fn allocate_table_frame() -> Result<u64, VirtualMemoryError> {
    let address = mem::allocate_frame().map_err(VirtualMemoryError::PhysicalMemory)?;
    if address + PAGE_SIZE as u64 > IDENTITY_MAP_LIMIT {
        mem::free_frame(address).map_err(VirtualMemoryError::PhysicalMemory)?;
        return Err(VirtualMemoryError::PageTableNotDirectlyMapped);
    }

    unsafe {
        core::ptr::write_bytes(address as *mut u8, 0, PAGE_SIZE);
    }
    Ok(address)
}

fn read_entry(table: u64, index: usize) -> Result<u64, VirtualMemoryError> {
    if index >= ENTRY_COUNT {
        return Err(VirtualMemoryError::InvalidPageTable);
    }
    ensure_directly_mapped_table(table)?;
    Ok(unsafe { ((table as *const u64).add(index)).read_volatile() })
}

fn write_entry(table: u64, index: usize, value: u64) -> Result<(), VirtualMemoryError> {
    if index >= ENTRY_COUNT {
        return Err(VirtualMemoryError::InvalidPageTable);
    }
    ensure_directly_mapped_table(table)?;
    unsafe {
        ((table as *mut u64).add(index)).write_volatile(value);
    }
    Ok(())
}

fn ensure_directly_mapped_table(address: u64) -> Result<(), VirtualMemoryError> {
    if address & PAGE_MASK != 0
        || address
            .checked_add(PAGE_SIZE as u64)
            .is_none_or(|end| end > IDENTITY_MAP_LIMIT)
    {
        return Err(VirtualMemoryError::PageTableNotDirectlyMapped);
    }
    Ok(())
}

fn directory_flags(flags: PageFlags) -> u64 {
    PRESENT | (flags.0 & (WRITABLE | USER))
}

fn page_table_indexes(address: u64) -> [usize; 4] {
    [
        ((address >> 39) & 0x1FF) as usize,
        ((address >> 30) & 0x1FF) as usize,
        ((address >> 21) & 0x1FF) as usize,
        ((address >> 12) & 0x1FF) as usize,
    ]
}

fn validate_virtual_address(address: u64) -> Result<(), VirtualMemoryError> {
    let upper = address >> 48;
    let sign_bit = (address >> 47) & 1;
    if (sign_bit == 0 && upper == 0) || (sign_bit == 1 && upper == 0xFFFF) {
        Ok(())
    } else {
        Err(VirtualMemoryError::NonCanonicalAddress)
    }
}

fn ensure_initialized() -> Result<(), VirtualMemoryError> {
    if INITIALIZED.load(Ordering::Acquire) {
        Ok(())
    } else {
        Err(VirtualMemoryError::NotInitialized)
    }
}

fn read_cr3() -> u64 {
    let value: u64;
    unsafe {
        asm!("mov {}, cr3", out(reg) value, options(nomem, nostack, preserves_flags));
    }
    value
}

fn invalidate_page(address: u64) {
    unsafe {
        asm!("invlpg [{}]", in(reg) address, options(nostack, preserves_flags));
    }
}

struct VmLock {
    restore_interrupts: bool,
}

impl VmLock {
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

impl Drop for VmLock {
    fn drop(&mut self) {
        LOCKED.store(false, Ordering::Release);
        if self.restore_interrupts {
            unsafe { asm!("sti", options(nostack)) };
        }
    }
}

/// User programs own a sparse 1 GiB window (one page directory) in an otherwise shared kernel map.
pub(crate) const USER_BASE: u64 = 1 << 39;
pub(crate) const USER_END: u64 = USER_BASE + (1 << 30);
pub(crate) const MMAP_BASE: u64 = USER_BASE + (256 << 20);
pub(crate) const STACK_START: u64 = USER_END - (8 << 20);

pub(crate) const SHARED_BASE: u64 = STACK_START - 4 * 1024 * 1024;
pub(crate) const SHARED_STRIDE: usize = 256 * 1024;

pub(crate) struct SharedPages {
    frames: Vec<u64>,
}

impl SharedPages {
    pub(crate) fn new(bytes: usize) -> Result<Self, VirtualMemoryError> {
        let count = bytes.div_ceil(PAGE_SIZE);
        let mut pages = Self { frames: Vec::new() };
        pages
            .frames
            .try_reserve_exact(count)
            .map_err(|_| VirtualMemoryError::InvalidPageTable)?;
        for _ in 0..count {
            pages.frames.push(allocate_table_frame()?);
        }
        Ok(pages)
    }
}

impl Drop for SharedPages {
    fn drop(&mut self) {
        for &frame in &self.frames {
            mem::free_frame(frame).expect("shared user frame");
        }
    }
}

mod anonymous;
pub(crate) use anonymous::{resolve_user_page, run_direct, with_active_space};

pub(crate) struct UserSpace {
    regions: core::cell::RefCell<Vec<anonymous::Region>>,
    pub(crate) private_pages: core::cell::Cell<u32>,
    tables: [u64; 3],
}

impl UserSpace {
    pub(crate) fn new() -> Result<Self, VirtualMemoryError> {
        let _lock = VmLock::acquire();
        ensure_initialized()?;
        let root = read_cr3() & PAGE_TABLE_ADDRESS_MASK;
        let indexes = page_table_indexes(USER_BASE);
        if read_entry(root, indexes[0])? & (PRESENT | USER) == PRESENT {
            return Err(VirtualMemoryError::AlreadyMapped);
        }
        let mut space = Self {
            regions: Default::default(),
            tables: [0; 3],
            private_pages: core::cell::Cell::new(0),
        };
        for table in &mut space.tables {
            *table = allocate_table_frame()?;
        }
        for index in 0..ENTRY_COUNT {
            // A child gets a fresh user subtree while sharing kernel mappings.
            if index != indexes[0] {
                write_entry(space.root(), index, read_entry(root, index)? & !USER)?;
            }
        }
        for (level, index) in page_table_indexes(USER_BASE)
            .into_iter()
            .take(2)
            .enumerate()
        {
            write_entry(
                space.tables[level],
                index,
                space.tables[level + 1] | PRESENT | WRITABLE | USER,
            )?;
        }
        Ok(space)
    }

    pub(crate) fn root(&self) -> u64 {
        self.tables[0]
    }

    pub(crate) fn map(
        &self,
        address: u64,
        contents: &[u8],
        writable: bool,
        executable: bool,
    ) -> Result<(), VirtualMemoryError> {
        if !(USER_BASE..USER_END).contains(&address) || address & PAGE_MASK != 0 {
            return Err(VirtualMemoryError::InvalidPageTable);
        }
        if contents.len() > PAGE_SIZE || writable && executable {
            return Err(VirtualMemoryError::InvalidFlags);
        }
        let (table, index) = self.empty_leaf(address)?;
        let frame = allocate_table_frame()?;
        unsafe {
            core::ptr::copy_nonoverlapping(contents.as_ptr(), frame as *mut u8, contents.len())
        };
        let flags = PRESENT
            | USER
            | if writable { WRITABLE } else { 0 }
            | if executable { 0 } else { NO_EXECUTE };
        write_entry(table, index, frame | flags)?;
        self.private_pages.set(self.private_pages.get() + 1);
        Ok(())
    }

    fn empty_leaf(&self, address: u64) -> Result<(u64, usize), VirtualMemoryError> {
        let indexes = page_table_indexes(address);
        let directory = self.tables[2];
        let entry = read_entry(directory, indexes[2])?;
        let table = if entry & PRESENT != 0 {
            entry & PAGE_TABLE_ADDRESS_MASK
        } else {
            let table = allocate_table_frame()?;
            write_entry(directory, indexes[2], table | PRESENT | WRITABLE | USER)?;
            table
        };
        let index = indexes[3];
        if read_entry(table, index)? & PRESENT != 0 {
            return Err(VirtualMemoryError::AlreadyMapped);
        }
        Ok((table, index))
    }

    pub(crate) fn map_shared(
        &self,
        address: u64,
        pages: &SharedPages,
        writable: bool,
    ) -> Result<(), VirtualMemoryError> {
        let flags =
            PRESENT | USER | NO_EXECUTE | SHARED_USER_FRAME | if writable { WRITABLE } else { 0 };
        for (index, frame) in pages.frames.iter().enumerate() {
            let page = address + (index * PAGE_SIZE) as u64;
            let result = self
                .empty_leaf(page)
                .and_then(|(table, entry)| write_entry(table, entry, frame | flags));
            if let Err(error) = result {
                self.unmap_shared(address, index);
                return Err(error);
            }
            if read_cr3() & PAGE_TABLE_ADDRESS_MASK == self.root() {
                invalidate_page(page);
            }
        }
        Ok(())
    }

    pub(crate) fn unmap_shared(&self, address: u64, count: usize) {
        let active = read_cr3() & PAGE_TABLE_ADDRESS_MASK == self.root();
        for index in 0..count {
            let page = address + (index * PAGE_SIZE) as u64;
            let indexes = page_table_indexes(page);
            let leaf = read_entry(self.tables[2], indexes[2]).unwrap() & PAGE_TABLE_ADDRESS_MASK;
            debug_assert!(read_entry(leaf, indexes[3]).unwrap() & SHARED_USER_FRAME != 0);
            write_entry(leaf, indexes[3], 0).unwrap();
            if active {
                invalidate_page(page);
            }
        }
    }
}

impl Drop for UserSpace {
    fn drop(&mut self) {
        let directory = self.tables[2];
        if directory != 0 {
            let first = page_table_indexes(USER_BASE)[2];
            let last = page_table_indexes(USER_END - 1)[2];
            for index in first..=last {
                let entry = read_entry(directory, index).expect("private user directory");
                if entry & PRESENT == 0 {
                    continue;
                }
                let leaf = entry & PAGE_TABLE_ADDRESS_MASK;
                for index in 0..ENTRY_COUNT {
                    let entry = read_entry(leaf, index).expect("private leaf table");
                    if entry & (PRESENT | SHARED_USER_FRAME) == PRESENT {
                        mem::free_frame(entry & PAGE_TABLE_ADDRESS_MASK)
                            .expect("private user frame");
                    }
                }
                mem::free_frame(leaf).expect("private user page table");
            }
        }
        for table in self.tables.into_iter().rev().filter(|&table| table != 0) {
            mem::free_frame(table).expect("private page table frame");
        }
    }
}

/// Check effective permissions on every page of a buffer in the active user image.
pub(crate) fn user_buffer(address: u64, length: u64, write: bool) -> bool {
    let required = PRESENT | USER | if write { WRITABLE } else { 0 };
    let Some(end) = address.checked_add(length) else {
        return false;
    };
    if !(USER_BASE..USER_END).contains(&address) || end > USER_END {
        return false;
    }
    if length == 0 {
        return true;
    }
    let mut page = address & !PAGE_MASK;
    while page < end {
        let mut table = read_cr3() & PAGE_TABLE_ADDRESS_MASK;
        for (level, index) in page_table_indexes(page).into_iter().enumerate() {
            let Ok(entry) = read_entry(table, index) else {
                return false;
            };
            if entry & PRESENT == 0 && resolve_user_page(page, write) {
                break;
            }
            if entry & required != required || level < 3 && entry & HUGE_PAGE != 0 {
                return false;
            }
            table = entry & PAGE_TABLE_ADDRESS_MASK;
        }
        page += PAGE_SIZE as u64;
    }
    true
}
