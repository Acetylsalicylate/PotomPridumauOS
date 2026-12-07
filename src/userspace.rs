use core::arch::{asm, x86_64::__cpuid};
use core::slice;

use crate::debug::{self, Level};
use crate::serial::SerialWriter;
use crate::vm::{self, PAGE_SIZE, USER_BASE, USER_END, UserSpace, VirtualMemoryError};

const PAGE: u64 = PAGE_SIZE as u64;
const STACK_START: u64 = USER_END - 4 * PAGE;
const IMAGE_END: u64 = STACK_START - PAGE; // Leave a guard page below the stack.
const MAX_WRITE: u64 = 4096;
const FAULT_STATUS: i64 = -1;

unsafe extern "C" {
    static builtin_user_start: u8;
    static builtin_user_end: u8;
    static user_elf_start: u8;
    static user_elf_end: u8;
    static std_elf_start: u8;
    static std_elf_end: u8;
    fn user_tss_init();
    fn user_enter(entry: u64, stack: u64, root: u64) -> i64;
    fn user_leave(status: i64) -> !;
}

pub(crate) fn boot_examples() {
    if __cpuid(0x80000000).eax < 0x80000001 || __cpuid(0x80000001).edx & (1 << 20) == 0 {
        debug::log(Level::Warn, format_args!("userspace examples require NX"));
        return;
    }
    unsafe {
        // Enable EFER.NXE on the BSP, the only CPU that runs user programs.
        asm!(
            "rdmsr",
            "or eax, 1 << 11",
            "wrmsr",
            in("ecx") 0xC0000080u32,
            out("eax") _,
            out("edx") _,
            options(nostack),
        );
        user_tss_init();
    }
    let free_frames = crate::mem::free_frame_count().expect("count free frames");
    let builtin =
        unsafe { linked_bytes(&raw const builtin_user_start, &raw const builtin_user_end) };
    let builtin_status = (|| {
        let space = UserSpace::new()?;
        space.map(USER_BASE, builtin, false, true)?;
        run(&space, USER_BASE)
    })();
    report("built-in", builtin_status.map_err(ElfError::from));

    let elf = unsafe { linked_bytes(&raw const user_elf_start, &raw const user_elf_end) };
    run_elf("ELF", elf);

    let std_elf = unsafe { linked_bytes(&raw const std_elf_start, &raw const std_elf_end) };
    run_elf("std ELF", std_elf);
    assert_eq!(
        crate::mem::free_frame_count(),
        Ok(free_frames),
        "userspace frame cleanup"
    );
}

unsafe fn linked_bytes(start: *const u8, end: *const u8) -> &'static [u8] {
    unsafe { slice::from_raw_parts(start, end.addr() - start.addr()) }
}

fn run(space: &UserSpace, entry: u64) -> Result<i64, VirtualMemoryError> {
    for address in (STACK_START..USER_END).step_by(PAGE_SIZE) {
        space.map(address, &[], true, false)?;
    }
    // Match SysV function-entry alignment, with a zero return address.
    Ok(unsafe { user_enter(entry, USER_END - 8, space.root()) })
}

fn run_elf(label: &str, elf: &[u8]) {
    let result =
        load_elf(elf).and_then(|(space, entry)| run(&space, entry).map_err(ElfError::from));
    report(label, result);
}

fn report(label: &str, status: Result<i64, ElfError>) {
    match status {
        Ok(code) => debug::log(
            Level::Info,
            format_args!("{label} userspace exited with status {code}"),
        ),
        Err(error) => debug::log(
            Level::Error,
            format_args!("{label} userspace failed to load: {error}"),
        ),
    }
}

pub(crate) fn abort() -> ! {
    unsafe { user_leave(FAULT_STATUS) }
}

#[repr(C)]
struct SyscallFrame {
    r15_through_rbp: [u64; 9],
    rdi: u64,
    rsi: u64,
    rdx_through_rbx: [u64; 3],
    rax: u64,
}

#[unsafe(no_mangle)]
extern "C" fn user_syscall(frame: &mut SyscallFrame) {
    frame.rax = match frame.rax {
        0 => write(frame.rdi, frame.rsi) as u64,
        1 => unsafe { user_leave(i64::from(frame.rdi as i32)) },
        2 => crate::timer::elapsed_nanos(),
        _ => (-38i64) as u64,
    };
}

fn write(address: u64, length: u64) -> i64 {
    if length > MAX_WRITE {
        return -22;
    }
    if length == 0 {
        return 0;
    }
    if !vm::user_readable(address, length) {
        return -14;
    }
    let bytes = unsafe { slice::from_raw_parts(address as *const u8, length as usize) };
    let mut serial = SerialWriter;
    for &byte in bytes {
        if byte == b'\n' {
            serial.write_byte(b'\r');
        }
        serial.write_byte(byte);
    }
    length as i64
}

enum ElfError {
    InvalidImage,
    UnsupportedImage,
    Memory(VirtualMemoryError),
}

impl From<VirtualMemoryError> for ElfError {
    fn from(error: VirtualMemoryError) -> Self {
        Self::Memory(error)
    }
}

impl core::fmt::Display for ElfError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidImage => formatter.write_str("invalid ELF image"),
            Self::UnsupportedImage => formatter.write_str("unsupported ELF image"),
            Self::Memory(error) => write!(formatter, "{error:?}"),
        }
    }
}

fn field<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N], ElfError> {
    bytes
        .get(offset..offset + N)
        .and_then(|value| value.try_into().ok())
        .ok_or(ElfError::InvalidImage)
}

fn load_elf(bytes: &[u8]) -> Result<(UserSpace, u64), ElfError> {
    if field::<7>(bytes, 0)? != *b"\x7fELF\x02\x01\x01"
        || u16::from_le_bytes(field(bytes, 16)?) != 2
        || u16::from_le_bytes(field(bytes, 18)?) != 62
        || u32::from_le_bytes(field(bytes, 20)?) != 1
        || u16::from_le_bytes(field(bytes, 52)?) != 64
        || u16::from_le_bytes(field(bytes, 54)?) != 56
    {
        return Err(ElfError::UnsupportedImage);
    }
    let entry = u64::from_le_bytes(field(bytes, 24)?);
    let headers = u64::from_le_bytes(field(bytes, 32)?) as usize;
    let count = usize::from(u16::from_le_bytes(field(bytes, 56)?));
    let headers_end = headers
        .checked_add(count * 56)
        .ok_or(ElfError::InvalidImage)?;
    let headers = bytes
        .get(headers..headers_end)
        .ok_or(ElfError::InvalidImage)?;
    let space = UserSpace::new()?;
    let mut valid_entry = false;
    for header in headers.chunks_exact(56) {
        match u32::from_le_bytes(field(header, 0)?) {
            2 | 3 | 7 => return Err(ElfError::UnsupportedImage), // Dynamic linking, interpreter, TLS.
            1 => {}
            _ => continue,
        }
        let flags = u32::from_le_bytes(field(header, 4)?);
        let executable = flags & 1 != 0;
        let writable = flags & 2 != 0;
        let offset = u64::from_le_bytes(field(header, 8)?) as usize;
        let start = u64::from_le_bytes(field(header, 16)?);
        let file_size = u64::from_le_bytes(field(header, 32)?) as usize;
        let memory_size = u64::from_le_bytes(field(header, 40)?);
        let alignment = u64::from_le_bytes(field(header, 48)?);
        if alignment > 1
            && (!alignment.is_power_of_two() || start % alignment != offset as u64 % alignment)
        {
            return Err(ElfError::InvalidImage);
        }
        let end = start
            .checked_add(memory_size)
            .ok_or(ElfError::InvalidImage)?;
        if flags & !7 != 0
            || flags & 4 == 0
            || writable && executable
            || start % PAGE != 0
            || offset % PAGE_SIZE != 0
            || start < USER_BASE
            || end > IMAGE_END
            || file_size as u64 > memory_size
        {
            return Err(ElfError::UnsupportedImage);
        }
        let file_end = offset
            .checked_add(file_size)
            .ok_or(ElfError::InvalidImage)?;
        let contents = bytes.get(offset..file_end).ok_or(ElfError::InvalidImage)?;
        for address in (start..end).step_by(PAGE_SIZE) {
            let relative = (address - start) as usize;
            let page_contents = contents
                .get(relative..contents.len().min(relative + PAGE_SIZE))
                .unwrap_or_default();
            space.map(address, page_contents, writable, executable)?;
        }
        valid_entry |= executable && (start..start + file_size as u64).contains(&entry);
    }
    if !valid_entry {
        return Err(ElfError::InvalidImage);
    }
    Ok((space, entry))
}
