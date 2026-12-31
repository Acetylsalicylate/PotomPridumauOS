//! Управление четырёхуровневыми таблицами страниц x86-64.
//! У каждого процесса своя PML4. Ветки ядра общие, а пользовательское
//! окно размером 1 ГиБ принадлежит конкретному процессу.
//! Изменения общих таблиц сериализует VmLock. Таблицы процесса
//! меняет только тот CPU, который выполняет процесс.
use crate::errno::Errno;
use alloc::vec::Vec;
use core::arch::asm;
use core::hint::spin_loop;
use core::ops::BitOr;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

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
const NO_EXECUTE: u64 = 1 << 63;
const HUGE_PAGE: u64 = 1 << 7;
const GLOBAL: u64 = 1 << 8;
// Бит 9 доступен программному обеспечению. По нему деструктор отличает
// страницы SharedPages от тех, которые нужно освобождать вместе с процессом.
const SHARED_USER_FRAME: u64 = 1 << 9;
const DIRECT: u64 = 0xffff_8800_0000_0000;
static KERNEL_ROOT: AtomicU64 = AtomicU64::new(0);
static NX: AtomicBool = AtomicBool::new(false);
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
    Timeout,
}

mod direct;
pub(crate) use direct::{enable_nx, ram_address};

pub fn initialize(
    entries: impl Iterator<Item = &'static crate::multiboot2::MemoryMapEntry> + Clone,
) -> Result<(), VirtualMemoryError> {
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
    // При включённом LA57 регистр CR3 указывает на таблицу пятого уровня.
    // Обход по четырём индексам в таком режиме выбрал бы чужие записи.
    if cr4 & (1 << 12) != 0 {
        return Err(VirtualMemoryError::InvalidPageTable);
    }
    NX.store(enable_nx(), Ordering::Release);
    direct::install(root, entries)?;
    KERNEL_ROOT.store(root, Ordering::Release);
    INITIALIZED.store(true, Ordering::Release);
    Ok(())
}

/// Map a supervisor data page in a preallocated kernel branch.
/// Identity, direct and user ranges are excluded.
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

pub struct MmioRegion {
    virt: u64,
    phys: u64,
    size: u64,
}

impl MmioRegion {
    pub fn new(virt: u64, phys: u64, size: u64) -> Result<Self, VirtualMemoryError> {
        if virt & PAGE_MASK != 0 {
            return Err(VirtualMemoryError::UnalignedVirtualAddress);
        }
        if phys & PAGE_MASK != 0 {
            return Err(VirtualMemoryError::UnalignedPhysicalAddress);
        }
        let end = size.checked_add(PAGE_MASK).ok_or(VirtualMemoryError::InvalidFlags)? & !PAGE_MASK;
        let mut mapped = 0;
        while mapped < end {
            if let Err(err) = map_mmio_page(virt + mapped, phys + mapped) {
                while mapped > 0 {
                    mapped -= PAGE_SIZE as u64;
                    let _ = unmap_page(virt + mapped);
                }
                return Err(err);
            }
            mapped += PAGE_SIZE as u64;
        }
        Ok(Self { virt, phys, size })
    }

    pub fn read32(&self, offset: u64) -> Result<u32, VirtualMemoryError> {
        if offset & 3 != 0 || offset.checked_add(4).is_none_or(|end| end > self.size) {
            return Err(VirtualMemoryError::UnalignedVirtualAddress);
        }
        let addr = self
            .virt
            .checked_add(offset)
            .ok_or(VirtualMemoryError::InvalidFlags)?;
        unsafe { Ok(core::ptr::read_volatile(addr as *const u32)) }
    }

    pub fn write32(&self, offset: u64, value: u32) -> Result<(), VirtualMemoryError> {
        if offset & 3 != 0 || offset.checked_add(4).is_none_or(|end| end > self.size) {
            return Err(VirtualMemoryError::UnalignedVirtualAddress);
        }
        let addr = self
            .virt
            .checked_add(offset)
            .ok_or(VirtualMemoryError::InvalidFlags)?;
        unsafe { core::ptr::write_volatile(addr as *mut u32, value) };
        Ok(())
    }

    pub fn read_masked32(&self, offset: u64, mask: u32) -> Result<u32, VirtualMemoryError> {
        let value = self.read32(offset)?;
        Ok(value & mask)
    }

    pub fn wait32(&self, offset: u64, mask: u32, expected: u32, timeout_ms: u64) -> Result<(), VirtualMemoryError> {
        let start = crate::timer::elapsed_nanos();
        let timeout_ns = timeout_ms.saturating_mul(1_000_000);
        while self.read_masked32(offset, mask)? != expected {
            if crate::timer::elapsed_nanos().saturating_sub(start) >= timeout_ns {
                return Err(VirtualMemoryError::Timeout);
            }
            crate::timer::wait_millis(1);
        }
        Ok(())
    }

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

    // Kernel mappings never grant access to ring 3.
    if flags.0 & USER != 0 {
        return Err(VirtualMemoryError::InvalidFlags);
    }
    let (pdpt, [_, p, d, t]) = kernel_branch(virtual_address)?;
    let leaf = physical_address | flags.0 | nx_flag();
    let pd = read_entry(pdpt, p)?;
    if pd & PRESENT == 0 {
        // Build the missing subtree offline. Publish only after all allocations succeed.
        let directory = allocate_table_frame()?;
        let table = match allocate_table_frame() {
            Ok(table) => table,
            Err(e) => {
                mem::free_frame(directory).expect("unpublished directory");
                return Err(e);
            }
        };
        write_entry(table, t, leaf)?;
        write_entry(directory, d, table | PRESENT | WRITABLE)?;
        write_entry(pdpt, p, directory | PRESENT | WRITABLE)?;
    } else {
        let directory = kernel_child(pd)?;
        let pt = read_entry(directory, d)?;
        if pt & PRESENT == 0 {
            let table = allocate_table_frame()?;
            write_entry(table, t, leaf)?;
            write_entry(directory, d, table | PRESENT | WRITABLE)?;
        } else {
            let table = kernel_child(pt)?;
            if read_entry(table, t)? & PRESENT != 0 {
                return Err(VirtualMemoryError::AlreadyMapped);
            }
            write_entry(table, t, leaf)?;
        }
    }
    invalidate_page(virtual_address);
    Ok(())
}

fn nx_flag() -> u64 {
    if NX.load(Ordering::Acquire) {
        NO_EXECUTE
    } else {
        0
    }
}

fn kernel_child(entry: u64) -> Result<u64, VirtualMemoryError> {
    if entry & PRESENT == 0 {
        return Err(VirtualMemoryError::NotMapped);
    }
    if entry & (HUGE_PAGE | USER | WRITABLE) != WRITABLE {
        return Err(VirtualMemoryError::InvalidPageTable);
    }
    Ok(entry & PAGE_TABLE_ADDRESS_MASK)
}

// Системный вызов может выполняться с CR3 процесса. Изменения общих
// отображений всегда начинаем с постоянного корня ядра.
fn kernel_branch(address: u64) -> Result<(u64, [usize; 4]), VirtualMemoryError> {
    let indexes = page_table_indexes(address);
    if !direct::dynamic_slot(indexes[0]) {
        return Err(VirtualMemoryError::InvalidFlags);
    }
    let root = KERNEL_ROOT.load(Ordering::Acquire);
    Ok((kernel_child(read_entry(root, indexes[0])?)?, indexes))
}

/// Снимает отображение одной страницы ядра. Фрейм данных остаётся
/// у вызывающего кода, который решает, можно ли его освободить.
pub fn unmap_page(virtual_address: u64) -> Result<u64, VirtualMemoryError> {
    let _lock = VmLock::acquire();
    ensure_initialized()?;
    validate_virtual_address(virtual_address)?;
    if virtual_address & PAGE_MASK != 0 {
        return Err(VirtualMemoryError::UnalignedVirtualAddress);
    }
    let (pdpt, [_, p, d, t]) = kernel_branch(virtual_address)?;
    let directory = kernel_child(read_entry(pdpt, p)?)?;
    let table = kernel_child(read_entry(directory, d)?)?;
    let entry = read_entry(table, t)?;
    if entry & PRESENT == 0 {
        return Err(VirtualMemoryError::NotMapped);
    }
    write_entry(table, t, 0)?;
    let empty = |table| (0..ENTRY_COUNT).all(|i| read_entry(table, i) == Ok(0));
    let drop_table = empty(table);
    if drop_table {
        write_entry(directory, d, 0)?;
    }
    let drop_directory = drop_table && empty(directory);
    if drop_directory {
        write_entry(pdpt, p, 0)?;
    }
    invalidate_page(virtual_address);
    // Сначала отсоединяем пустые таблицы, затем ждём сброса трансляций
    // на остальных CPU. Только после подтверждения можно переиспользовать память.
    crate::smp::shootdown(virtual_address);
    if drop_table {
        mem::free_frame(table).expect("kernel leaf table");
    }
    if drop_directory {
        mem::free_frame(directory).expect("kernel directory");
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

// К записям таблиц обращаемся по физическому адресу как по указателю.
// Поэтому сами таблицы должны помещаться в начальное тождественное отображение.
fn allocate_table_frame() -> Result<u64, VirtualMemoryError> {
    let address = mem::allocate_frame_below(IDENTITY_MAP_LIMIT)
        .map_err(VirtualMemoryError::PhysicalMemory)?;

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
    if address == 0
        || address & PAGE_MASK != 0
        || address
            .checked_add(PAGE_SIZE as u64)
            .is_none_or(|end| end > IDENTITY_MAP_LIMIT)
    {
        return Err(VirtualMemoryError::PageTableNotDirectlyMapped);
    }
    Ok(())
}

// Индексы идут от корня к листу: PML4 → PDPT → PD → PT.
// Младшие 12 бит задают смещение внутри страницы размером 4 КиБ.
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
            // Прерывания выключены, поэтому ожидающий CPU сам проверяет запрос.
            // Иначе владелец VmLock мог бы ждать подтверждения от этого же CPU.
            crate::smp::poll_tlb();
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

/// Владеет физическими фреймами буфера. Все отображения буфера
/// нужно снять до уничтожения этого объекта.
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
            pages.frames.push(direct::data_frame()?);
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
pub(crate) use anonymous::{active_on, resolve_user_page, run_direct, with_active_space};

pub(crate) struct UserSpace {
    regions: core::cell::RefCell<Vec<anonymous::Region>>,
    pub(crate) private_pages: core::sync::atomic::AtomicU32,
    tables: [u64; 3],
}

impl UserSpace {
    pub(crate) fn new() -> Result<Self, VirtualMemoryError> {
        let _lock = VmLock::acquire();
        ensure_initialized()?;
        let root = KERNEL_ROOT.load(Ordering::Acquire);
        let indexes = page_table_indexes(USER_BASE);
        if read_entry(root, indexes[0])? & (PRESENT | USER) == PRESENT {
            return Err(VirtualMemoryError::AlreadyMapped);
        }
        let mut space = Self {
            regions: Default::default(),
            tables: [0; 3],
            private_pages: core::sync::atomic::AtomicU32::new(0),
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
        // Keep one process from committing the entire 1 GiB user window.
        const MAX_PRIVATE_PAGES: u32 = (768 << 20) / PAGE_SIZE as u32;
        if self.private_pages.load(Ordering::Relaxed) >= MAX_PRIVATE_PAGES {
            return Err(VirtualMemoryError::PhysicalMemory(
                FrameAllocatorError::OutOfMemory,
            ));
        }
        let frame = direct::data_frame()?;
        let (table, index) = self
            .empty_leaf(address)
            .inspect_err(|_| mem::free_frame(frame).expect("unpublished page"))?;
        unsafe {
            core::ptr::copy_nonoverlapping(
                contents.as_ptr(),
                ram_address(frame) as *mut u8,
                contents.len(),
            )
        };
        let flags = PRESENT
            | USER
            | if writable { WRITABLE } else { 0 }
            | if executable { 0 } else { NO_EXECUTE };
        write_entry(table, index, frame | flags)?;
        self.private_pages.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn empty_leaf(&self, address: u64) -> Result<(u64, usize), VirtualMemoryError> {
        let indexes = page_table_indexes(address);
        let directory = self.tables[2];
        let entry = read_entry(directory, indexes[2])?;
        let table = if entry & PRESENT != 0 {
            if entry & (HUGE_PAGE | USER | WRITABLE) != USER | WRITABLE {
                return Err(VirtualMemoryError::InvalidPageTable);
            }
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

    // Две страницы перед стеком отведены под аргументы и защитный разрыв.
    // Даже последний слот общего буфера не должен заходить в эту область.
    fn shared_range(address: u64, count: usize) -> Result<(), VirtualMemoryError> {
        if !(SHARED_BASE..STACK_START - 2 * PAGE_SIZE as u64).contains(&address)
            || (address - SHARED_BASE) % SHARED_STRIDE as u64 != 0
            || count > SHARED_STRIDE / PAGE_SIZE
            || address + (count * PAGE_SIZE) as u64 > STACK_START - 2 * PAGE_SIZE as u64
        {
            return Err(VirtualMemoryError::InvalidPageTable);
        }
        Ok(())
    }

    pub(crate) fn map_shared(
        &self,
        address: u64,
        pages: &SharedPages,
        writable: bool,
    ) -> Result<(), VirtualMemoryError> {
        Self::shared_range(address, pages.frames.len())?;
        let flags =
            PRESENT | USER | NO_EXECUTE | SHARED_USER_FRAME | if writable { WRITABLE } else { 0 };
        for (index, frame) in pages.frames.iter().enumerate() {
            let page = address + (index * PAGE_SIZE) as u64;
            let result = self
                .empty_leaf(page)
                .and_then(|(table, entry)| write_entry(table, entry, frame | flags));
            if let Err(error) = result {
                self.remove_shared(address, &pages.frames[..index])
                    .expect("rollback of newly mapped shared pages");
                return Err(error);
            }
            if read_cr3() & PAGE_TABLE_ADDRESS_MASK == self.root() {
                invalidate_page(page);
            }
        }
        Ok(())
    }

    pub(crate) fn unmap_shared(
        &self,
        address: u64,
        pages: &SharedPages,
    ) -> Result<(), VirtualMemoryError> {
        self.remove_shared(address, &pages.frames)
    }

    fn remove_shared(&self, address: u64, frames: &[u64]) -> Result<(), VirtualMemoryError> {
        Self::shared_range(address, frames.len())?;
        if frames.is_empty() {
            return Ok(());
        }
        // Each slot fits entirely within a single 2 MiB directory entry.
        let [_, _, d, t] = page_table_indexes(address);
        let entry = read_entry(self.tables[2], d)?;
        if entry & (PRESENT | USER | HUGE_PAGE) != PRESENT | USER {
            return Err(VirtualMemoryError::NotMapped);
        }
        let table = entry & PAGE_TABLE_ADDRESS_MASK;
        let required = PRESENT | USER | SHARED_USER_FRAME;
        // Проверяем весь диапазон до первой записи. При повторном использовании
        // слота одного признака SHARED_USER_FRAME недостаточно для проверки владельца.
        for (i, &frame) in frames.iter().enumerate() {
            if read_entry(table, t + i)? & (PAGE_TABLE_ADDRESS_MASK | required) != frame | required
            {
                return Err(VirtualMemoryError::InvalidPageTable);
            }
        }
        let active = read_cr3() & PAGE_TABLE_ADDRESS_MASK == self.root();
        for i in 0..frames.len() {
            write_entry(table, t + i, 0)?;
            if active {
                let page = address + (i * PAGE_SIZE) as u64;
                invalidate_page(page);
                crate::smp::shootdown_user(page, self);
            }
        }
        if (0..ENTRY_COUNT).all(|i| read_entry(table, i) == Ok(0)) {
            write_entry(self.tables[2], d, 0)?;
            if active {
                invalidate_page(address);
                crate::smp::shootdown_user(address, self);
            }
            mem::free_frame(table).expect("empty shared table");
        }
        Ok(())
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

/// Run before userspace starts, with a disposable inactive root.
pub(crate) fn check_user_mappings() -> Result<(), VirtualMemoryError> {
    let space = UserSpace::new()?;
    let page = PAGE_SIZE as u64;
    let start = space.mmap(0, 3 * page, 3, 0x22);
    assert_eq!(start, Ok(MMAP_BASE));
    assert_eq!(space.munmap(MMAP_BASE + page, page), Ok(()));
    assert_eq!(space.regions.borrow().len(), 2);
    assert_eq!(space.mmap(0, page, 3, 0x22), Ok(MMAP_BASE + page));
    assert_eq!(space.regions.borrow().len(), 1);
    assert_eq!(space.munmap(MMAP_BASE, 3 * page), Ok(()));
    assert!(space.regions.borrow().is_empty());

    // Соседние стеки освобождаются независимо. Проверяем, что пользователь
    // не может снять ни часть стека, ни оба стека одним вызовом munmap.
    let (base, size) = space.reserve_stack(page).expect("worker stack");
    assert_eq!(size, 2 * page);
    let second = space.reserve_stack(page).expect("second worker stack");
    assert_eq!(space.munmap(base + page, page), Err(Errno::EBUSY));
    assert_eq!(space.munmap(base, 2 * size), Err(Errno::EBUSY));
    space.release_stack(base, size);
    assert_eq!(space.regions.borrow().len(), 1);
    space.release_stack(second.0, second.1);
    assert!(space.regions.borrow().is_empty());

    let pages = SharedPages::new(2 * PAGE_SIZE)?;
    let other = SharedPages::new(PAGE_SIZE)?;
    assert!(space.map_shared(SHARED_BASE - 1, &pages, true).is_err());
    space.map_shared(SHARED_BASE, &pages, false)?;
    assert!(space.unmap_shared(SHARED_BASE, &other).is_err());
    space.unmap_shared(SHARED_BASE, &pages)?;
    assert!(space.unmap_shared(SHARED_BASE, &pages).is_err());
    Ok(())
}

/// Check effective permissions on every page of a buffer in the active user image.
pub(crate) fn user_buffer(address: u64, length: u64, write: bool) -> bool {
    user_access(address, length, write, false)
}

// Точка входа должна уже находиться на исполняемой странице. При проверке
// не выделяем отсутствующие страницы стека или анонимной памяти.
pub(crate) fn user_entry(address: u64) -> bool {
    user_access(address, 1, false, true)
}

fn user_access(address: u64, length: u64, write: bool, execute: bool) -> bool {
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
            // Проверка буфера может стать первым обращением к странице. Разрешаем
            // её здесь, пока известен тип доступа будущей операции ядра.
            if !execute && entry & PRESENT == 0 && resolve_user_page(page, write) {
                break;
            }
            if execute && entry & NO_EXECUTE != 0
                || entry & required != required
                || level < 3 && entry & HUGE_PAGE != 0
            {
                return false;
            }
            table = entry & PAGE_TABLE_ADDRESS_MASK;
        }
        page += PAGE_SIZE as u64;
    }
    true
}
