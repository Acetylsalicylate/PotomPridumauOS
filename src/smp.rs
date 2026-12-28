use core::arch::asm;
use core::arch::x86_64::__cpuid;
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use crate::io::{inb, outb};
use crate::scheduler::{self, MAX_CPUS};
use crate::vm::{self, PageFlags};

// Mask local IRQs before taking a subsystem lock. Service invalidations even
// when a remote CPU is waiting for us while holding another subsystem lock.
pub(crate) struct Guard<'a>(&'a AtomicBool, u64);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
        if self.1 & (1 << 9) != 0 {
            unsafe { asm!("sti", options(nostack)) };
        }
    }
}

pub(crate) fn lock(flag: &AtomicBool) -> Guard<'_> {
    let flags: u64;
    unsafe { asm!("pushfq; pop {}; cli", out(reg) flags) };
    while flag
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        poll_tlb();
        core::hint::spin_loop();
    }
    Guard(flag, flags)
}

const APIC_VIRTUAL_BASE: u64 = 0xFFFF_FFFF_FEE0_0000;
const APIC_ID_REGISTER: usize = 0x020;
const APIC_EOI: usize = 0x0B0;
const APIC_SPURIOUS: usize = 0x0F0;
const APIC_ICR_LOW: usize = 0x300;
const APIC_ICR_HIGH: usize = 0x310;
const APIC_LVT_TIMER: usize = 0x320;
const APIC_LVT_LINT0: usize = 0x350;
const APIC_LVT_LINT1: usize = 0x360;
const APIC_ENABLE: u64 = 1 << 11;
const X2APIC_ENABLE: u64 = 1 << 10;
// Destination 0xff is broadcast in physical xAPIC mode.
const MAX_APIC_ID: u32 = u8::MAX as u32 - 1;
const AP_STACK_WORDS: usize = 16384;
const TRAMPOLINE_ADDRESS: usize = 0x8000;
const TRAMPOLINE_PAGE_SIZE: usize = 4096;
const STARTUP_VECTOR: u32 = (TRAMPOLINE_ADDRESS >> 12) as u32;
const SCHEDULE_VECTOR: u32 = 64;
const DELIVERY_TIMEOUT: usize = 10_000_000;
const AP_START_TIMEOUT: usize = 100_000_000;

static APIC_BASE: AtomicUsize = AtomicUsize::new(0);
static APIC_PHYSICAL_BASE: AtomicU64 = AtomicU64::new(0);
static APIC_COUNT: AtomicUsize = AtomicUsize::new(0);
static APIC_IDS: [AtomicU32; MAX_CPUS] = [const { AtomicU32::new(u32::MAX) }; MAX_CPUS];
static AP_ONLINE: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];
// Reserve both stacks before sending INIT. APs remain online until shutdown.
static IRQ_TOP: [AtomicUsize; MAX_CPUS] = [const { AtomicUsize::new(0) }; MAX_CPUS];

unsafe extern "C" {
    static ap_trampoline_start: u8;
    static ap_trampoline_end: u8;
    static mut ap_trampoline_cr3: u32;
    static mut ap_trampoline_stack: u64;
    static mut ap_trampoline_entry: u64;
    static mut ap_trampoline_apic_id: u32;
}

fn send_startup_ipi(apic_id: u32) -> bool {
    if apic_id > MAX_APIC_ID {
        return false;
    }
    lapic_write(APIC_ICR_HIGH, apic_id << 24);
    lapic_write(APIC_ICR_LOW, STARTUP_VECTOR | 0x0000_0600);
    wait_for_delivery()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SmpError {
    AcpiUnavailable,
    InvalidAcpi,
    ApicUnavailable,
    ApicMapping,
    InvalidTrampoline,
    ApStartupFailed,
}

struct ProcessorList {
    ids: [u32; MAX_CPUS],
    count: usize,
    local_apic_address: u64,
}

/// Discover local APIC processors, initialize the BSP, and start available APs.
pub fn initialize(multiboot_info_addr: usize) -> Result<usize, SmpError> {
    if __cpuid(1).edx & (1 << 9) == 0 {
        return Err(SmpError::ApicUnavailable);
    }

    let processors = find_processors(multiboot_info_addr)?;
    if processors.count == 0 || processors.local_apic_address == 0 {
        return Err(SmpError::InvalidAcpi);
    }
    if processors.ids[..processors.count].contains(&u32::MAX) {
        return Err(SmpError::InvalidAcpi);
    }

    let apic_page = processors.local_apic_address & !0xFFF;
    vm::map_page(
        APIC_VIRTUAL_BASE,
        apic_page,
        PageFlags::PRESENT | PageFlags::WRITABLE | PageFlags::CACHE_DISABLE,
    )
    .map_err(|_| SmpError::ApicMapping)?;
    APIC_BASE.store(APIC_VIRTUAL_BASE as usize, Ordering::Release);
    APIC_PHYSICAL_BASE.store(apic_page, Ordering::Release);

    enable_local_apic(apic_page);
    let bsp_apic_id = local_apic_id();
    let bsp_index = processors.ids[..processors.count]
        .iter()
        .position(|&id| id == bsp_apic_id)
        .ok_or(SmpError::InvalidAcpi)?;

    APIC_IDS[0].store(bsp_apic_id, Ordering::Release);
    AP_ONLINE[0].store(true, Ordering::Release);
    APIC_COUNT.store(1, Ordering::Release);
    scheduler::register_cpu(0).map_err(|_| SmpError::InvalidAcpi)?;
    initialize_local_apic(true);

    let mut logical_index = 1;
    for physical_index in 0..processors.count {
        if physical_index == bsp_index {
            continue;
        }
        let apic_id = processors.ids[physical_index];
        if apic_id > MAX_APIC_ID || logical_index >= MAX_CPUS {
            continue;
        }
        if !start_processor(logical_index, apic_id)? {
            return Err(SmpError::ApStartupFailed);
        }
        logical_index += 1;
    }
    Ok(APIC_COUNT.load(Ordering::Acquire))
}

/// Number of processors that completed AP initialization.
pub fn online_count() -> usize {
    APIC_COUNT.load(Ordering::Acquire)
}

/// Send this timer tick to each online AP so all processors get a scheduling point.
pub fn broadcast_schedule_ipi() {
    if APIC_BASE.load(Ordering::Acquire) == 0 {
        return;
    }
    for cpu in 1..online_count() {
        if AP_ONLINE[cpu].load(Ordering::Acquire) {
            let apic_id = APIC_IDS[cpu].load(Ordering::Acquire);
            let _ = send_ipi(apic_id, SCHEDULE_VECTOR);
        }
    }
}

pub fn current_cpu_index() -> Option<usize> {
    if APIC_BASE.load(Ordering::Acquire) == 0 {
        return None;
    }
    let id = local_apic_id();
    (0..MAX_CPUS).find(|&index| APIC_IDS[index].load(Ordering::Acquire) == id)
}

/// Physical-destination MSI address for the current xAPIC.
pub(crate) fn local_msi_address() -> Option<u32> {
    if APIC_BASE.load(Ordering::Acquire) == 0 {
        return None;
    }
    Some(0xfee0_0000 | (local_apic_id() << 12))
}

pub fn eoi_local() {
    if APIC_BASE.load(Ordering::Acquire) != 0 {
        lapic_write(APIC_EOI, 0);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ap_main(apic_id: u32) -> ! {
    if !crate::fpu::init_secondary() {
        ap_halt();
    }
    vm::enable_nx();
    enable_local_apic(APIC_PHYSICAL_BASE.load(Ordering::Acquire));
    unsafe { crate::idt::load() };
    initialize_local_apic(false);
    if local_apic_id() != apic_id {
        ap_halt();
    }
    let Some(cpu) = current_cpu_index() else {
        ap_halt();
    };
    if scheduler::register_cpu(cpu).is_err() {
        ap_halt();
    }
    unsafe { crate::userspace::user_tss_init(cpu, IRQ_TOP[cpu].load(Ordering::Acquire)) };
    AP_ONLINE[cpu].store(true, Ordering::Release);
    APIC_COUNT.fetch_add(1, Ordering::AcqRel);
    loop {
        crate::user_tasks::dispatch(cpu);
        unsafe { asm!("sti; hlt; cli", options(nostack)) }
    }
}

fn ap_halt() -> ! {
    loop {
        unsafe { asm!("cli; hlt", options(nomem, nostack)) }
    }
}

fn enable_local_apic(address: u64) {
    let mut value = read_msr(0x1B);
    value &= !(0x0000_000F_FFFF_F000 | X2APIC_ENABLE);
    value |= address & 0x0000_000F_FFFF_F000;
    value |= APIC_ENABLE;
    write_msr(0x1B, value);
}

fn initialize_local_apic(is_bsp: bool) {
    lapic_write(APIC_SPURIOUS, (1 << 8) | 0xFF);
    lapic_write(APIC_LVT_TIMER, 1 << 16);
    lapic_write(APIC_LVT_LINT0, if is_bsp { 7 << 8 } else { 1 << 16 });
    lapic_write(APIC_LVT_LINT1, 1 << 16);
    lapic_write(0x080, 0);
}

fn local_apic_id() -> u32 {
    lapic_read(APIC_ID_REGISTER) >> 24
}

fn lapic_read(offset: usize) -> u32 {
    let base = APIC_BASE.load(Ordering::Acquire);
    unsafe { ptr::read_volatile((base + offset) as *const u32) }
}

fn lapic_write(offset: usize, value: u32) {
    let base = APIC_BASE.load(Ordering::Acquire);
    unsafe { ptr::write_volatile((base + offset) as *mut u32, value) };
}

// VmLock serializes requests. Zero is never a dynamic kernel address.
static INVALIDATE: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

// Этот путь вызывается и из обработчика IPI, и при ожидании VmLock.
// Здесь нельзя захватывать VmLock или выделять память.
pub(crate) fn poll_tlb() {
    if online_count() < 2 {
        return;
    }
    if let Some(cpu) = current_cpu_index() {
        let page = INVALIDATE[cpu].load(Ordering::Acquire);
        if page != 0 {
            unsafe {
                asm!("invlpg [{}]",in(reg) page,options(nostack,preserves_flags));
            }
            // Ноль служит подтверждением. Публикуем его только после INVLPG,
            // поскольку отправитель сразу после подтверждения может освободить фрейм.
            INVALIDATE[cpu].store(0, Ordering::Release);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn tlb_handler_inner() {
    poll_tlb();
    eoi_local();
}

/// Вызывается под VmLock. Пока все CPU не подтвердят сброс, следующий
/// запрос не может перезаписать адрес в ячейке текущего запроса.
pub(crate) fn shootdown(page: u64) {
    invalidate(page, None)
}
pub(crate) fn shootdown_user(page: u64, space: &vm::UserSpace) {
    invalidate(page, Some(space))
}
fn invalidate(page: u64, space: Option<&vm::UserSpace>) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    let _guard = lock(&BUSY);
    if online_count() < 2 {
        return;
    }
    let here = current_cpu_index().expect("online processor");
    for cpu in 0..online_count() {
        if cpu == here || !AP_ONLINE[cpu].load(Ordering::Acquire) {
            continue;
        }
        if space.is_some_and(|s| !vm::active_on(cpu, s)) {
            continue;
        }
        INVALIDATE[cpu].store(page, Ordering::Release);
        assert!(
            send_ipi(APIC_IDS[cpu].load(Ordering::Acquire), 65),
            "TLB IPI delivery"
        );
        for _ in 0..AP_START_TIMEOUT {
            if INVALIDATE[cpu].load(Ordering::Acquire) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        assert_eq!(
            INVALIDATE[cpu].load(Ordering::Acquire),
            0,
            "TLB IPI timeout"
        );
    }
}

fn send_ipi(apic_id: u32, vector: u32) -> bool {
    if apic_id > MAX_APIC_ID {
        return false;
    }
    lapic_write(APIC_ICR_HIGH, apic_id << 24);
    lapic_write(APIC_ICR_LOW, vector | (1 << 14));
    wait_for_delivery()
}

fn start_processor(cpu: usize, apic_id: u32) -> Result<bool, SmpError> {
    copy_trampoline()?;
    let cr3 = u32::try_from(read_cr3()).map_err(|_| SmpError::InvalidTrampoline)?;
    let mut stacks = alloc::vec::Vec::<u64>::new();
    stacks
        .try_reserve_exact(2 * AP_STACK_WORDS + 2)
        .map_err(|_| SmpError::ApStartupFailed)?;
    let base = stacks.as_mut_ptr() as usize;
    core::mem::forget(stacks);
    let stack = (base + AP_STACK_WORDS * 8) & !15;
    IRQ_TOP[cpu].store(stack + AP_STACK_WORDS * 8, Ordering::Release);
    unsafe {
        patch_trampoline(&raw mut ap_trampoline_cr3, cr3);
        patch_trampoline(&raw mut ap_trampoline_stack, stack as u64);
        patch_trampoline(
            &raw mut ap_trampoline_entry,
            ap_main as *const () as usize as u64,
        );
        patch_trampoline(&raw mut ap_trampoline_apic_id, apic_id);
    }

    APIC_IDS[cpu].store(apic_id, Ordering::Release);
    lapic_write(APIC_ICR_HIGH, apic_id << 24);
    lapic_write(APIC_ICR_LOW, 0x0000_C500);
    if !wait_for_delivery() {
        return Ok(false);
    }
    delay();
    lapic_write(APIC_ICR_LOW, 0x0000_8500);
    if !wait_for_delivery() {
        return Ok(false);
    }
    delay();
    if !send_startup_ipi(apic_id) {
        return Ok(false);
    }
    delay();
    if !AP_ONLINE[cpu].load(Ordering::Acquire) && !send_startup_ipi(apic_id) {
        return Ok(false);
    }

    for _ in 0..AP_START_TIMEOUT {
        if AP_ONLINE[cpu].load(Ordering::Acquire) {
            return Ok(true);
        }
        core::hint::spin_loop();
    }
    Ok(false)
}

fn copy_trampoline() -> Result<(), SmpError> {
    let start = core::ptr::addr_of!(ap_trampoline_start) as usize;
    let end = core::ptr::addr_of!(ap_trampoline_end) as usize;
    let size = end.checked_sub(start).ok_or(SmpError::InvalidTrampoline)?;
    if size == 0 || size > TRAMPOLINE_PAGE_SIZE {
        return Err(SmpError::InvalidTrampoline);
    }
    unsafe {
        ptr::copy_nonoverlapping(start as *const u8, TRAMPOLINE_ADDRESS as *mut u8, size);
    }
    Ok(())
}

unsafe fn patch_trampoline<T: Copy>(symbol: *mut T, value: T) {
    let start = core::ptr::addr_of!(ap_trampoline_start) as usize;
    let offset = symbol as usize - start;
    let destination = (TRAMPOLINE_ADDRESS + offset) as *mut T;
    unsafe { ptr::write_volatile(destination, value) };
}

fn wait_for_delivery() -> bool {
    for _ in 0..DELIVERY_TIMEOUT {
        if lapic_read(APIC_ICR_LOW) & (1 << 12) == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn delay() {
    let mut initial = pit_counter();
    if initial == 0 {
        initial = pit_counter();
    }
    let mut observed_decrease = false;
    for _ in 0..1_000_000 {
        let current = pit_counter();
        if current < initial {
            observed_decrease = true;
        } else if observed_decrease && current >= initial {
            return;
        }
        core::hint::spin_loop();
    }
}

fn pit_counter() -> u16 {
    unsafe {
        outb(0x43, 0);
        let low = inb(0x40);
        let high = inb(0x40);
        u16::from_le_bytes([low, high])
    }
}

fn read_cr3() -> u64 {
    let value: u64;
    unsafe { asm!("mov {}, cr3", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

fn read_msr(msr: u32) -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") low,
            out("edx") high,
            options(nomem, nostack, preserves_flags)
        );
    }
    (u64::from(high) << 32) | u64::from(low)
}

fn write_msr(msr: u32, value: u64) {
    unsafe {
        asm!(
            "wrmsr",
            in("ecx") msr,
            in("eax") value as u32,
            in("edx") (value >> 32) as u32,
            options(nomem, nostack, preserves_flags)
        );
    }
}

fn find_processors(info_addr: usize) -> Result<ProcessorList, SmpError> {
    let info = unsafe {
        crate::multiboot2::MultibootInfo::try_from_addr(info_addr)
            .map_err(|_| SmpError::InvalidAcpi)?
    };
    for tag in info.tags() {
        if tag.typ == 14 || tag.typ == 15 {
            let payload = tag as *const crate::multiboot2::TagHeader as *const u8;
            let payload_size =
                tag.size as usize - core::mem::size_of::<crate::multiboot2::TagHeader>();
            if let Some(processors) = unsafe { parse_rsdp(payload.add(8), payload_size) } {
                return Ok(processors);
            }
        }
    }
    Err(SmpError::AcpiUnavailable)
}

unsafe fn parse_rsdp(rsdp: *const u8, size: usize) -> Option<ProcessorList> {
    if size < 20 || unsafe { core::slice::from_raw_parts(rsdp, 8) } != b"RSD PTR " {
        return None;
    }
    if checksum(unsafe { core::slice::from_raw_parts(rsdp, 20) }) != 0 {
        return None;
    }
    let revision = unsafe { rsdp.add(15).read() };
    let (root_address, xsdt) = if revision >= 2 {
        if size < 36 {
            return None;
        }
        let length = unsafe { read_u32(rsdp.add(20)) } as usize;
        if length < 36
            || length > size
            || checksum(unsafe { core::slice::from_raw_parts(rsdp, length) }) != 0
        {
            return None;
        }
        let xsdt_address = unsafe { read_u64(rsdp.add(24)) };
        if xsdt_address != 0 {
            (xsdt_address, true)
        } else {
            (u64::from(unsafe { read_u32(rsdp.add(16)) }), false)
        }
    } else {
        (u64::from(unsafe { read_u32(rsdp.add(16)) }), false)
    };
    let rsdt_address = u64::from(unsafe { read_u32(rsdp.add(16)) });
    let madt = find_madt(root_address, xsdt).or_else(|| {
        if xsdt {
            find_madt(rsdt_address, false)
        } else {
            None
        }
    })?;
    parse_madt(madt)
}

fn find_madt(root_address: u64, xsdt: bool) -> Option<usize> {
    let root = physical_slice(root_address, 36)?;
    let root_length = read_u32(root.as_ptr().wrapping_add(4)) as usize;
    let entry_size = if xsdt { 8 } else { 4 };
    if root_length < 36 || root_length > 1 << 20 || (root_length - 36) % entry_size != 0 {
        return None;
    }
    let root = physical_slice(root_address, root_length)?;
    let expected_signature = if xsdt { b"XSDT" } else { b"RSDT" };
    if &root[..4] != expected_signature || checksum(root) != 0 {
        return None;
    }
    for offset in (36..root_length).step_by(entry_size) {
        let address = if xsdt {
            read_u64(root.as_ptr().wrapping_add(offset))
        } else {
            u64::from(read_u32(root.as_ptr().wrapping_add(offset)))
        };
        let Some(header) = physical_slice(address, 8) else {
            continue;
        };
        if unsafe { core::slice::from_raw_parts(header.as_ptr(), 4) } == b"APIC" {
            return Some(address as usize);
        }
    }
    None
}

fn parse_madt(address: usize) -> Option<ProcessorList> {
    let header = physical_slice(address as u64, 44)?;
    let length = read_u32(header.as_ptr().wrapping_add(4)) as usize;
    if length < 44 || length > 1 << 20 {
        return None;
    }
    let table = physical_slice(address as u64, length)?;
    if &table[..4] != b"APIC" || checksum(table) != 0 {
        return None;
    }
    let mut processors = ProcessorList {
        ids: [u32::MAX; MAX_CPUS],
        count: 0,
        local_apic_address: u64::from(read_u32(table.as_ptr().wrapping_add(36))),
    };
    let mut offset = 44;
    while offset < length {
        if length - offset < 2 {
            return None;
        }
        let entry = unsafe { table.as_ptr().add(offset) };
        let typ = unsafe { entry.read() };
        let entry_length = unsafe { entry.add(1).read() } as usize;
        if entry_length < 2 || offset + entry_length > length {
            return None;
        }
        let processor = match typ {
            0 if entry_length >= 8 => {
                let flags = read_u32(unsafe { entry.add(4) });
                if flags & 3 != 0 {
                    Some(u32::from(unsafe { entry.add(3).read() }))
                } else {
                    None
                }
            }
            9 if entry_length >= 16 => {
                let flags = read_u32(unsafe { entry.add(8) });
                if flags & 3 != 0 {
                    Some(read_u32(unsafe { entry.add(4) }))
                } else {
                    None
                }
            }
            5 if entry_length >= 12 => {
                processors.local_apic_address = read_u64(unsafe { entry.add(4) });
                None
            }
            _ => None,
        };
        if let Some(id) = processor {
            if id <= MAX_APIC_ID && !processors.ids[..processors.count].contains(&id) {
                if processors.count == MAX_CPUS {
                    break;
                }
                processors.ids[processors.count] = id;
                processors.count += 1;
            }
        }
        offset += entry_length;
    }
    Some(processors)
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

fn read_u32(address: *const u8) -> u32 {
    unsafe { ptr::read_unaligned(address as *const u32) }
}

fn read_u64(address: *const u8) -> u64 {
    unsafe { ptr::read_unaligned(address as *const u64) }
}
