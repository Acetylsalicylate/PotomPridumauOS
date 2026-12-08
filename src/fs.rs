use core::cell::UnsafeCell;
use core::slice;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::{fs_abi as abi, vm};

const BAD_FD: i64 = -9;
const BAD_ADDRESS: i64 = -14;
const NOT_FOUND: i64 = -2;
const NOT_DIR: i64 = -20;
const IS_DIR: i64 = -21;
const INVALID: i64 = -22;
const TOO_MANY_FILES: i64 = -24;
const NAME_TOO_LONG: i64 = -36;
const RANGE: i64 = -34;
const FIRST_FD: u64 = 3;
const ARCHIVE_HEADER: usize = 4;
const ENTRY_HEADER: usize = 12;

unsafe extern "C" {
    static rootfs_start: u8;
    static rootfs_end: u8;
}

fn image() -> &'static [u8] {
    let start = &raw const rootfs_start;
    let length = (&raw const rootfs_end).addr() - start.addr();
    // The image is linked into the kernel's read-only segment.
    unsafe { slice::from_raw_parts(start, length) }
}

struct Entry {
    parent: usize,
    name: &'static [u8],
    data: Option<&'static [u8]>,
    next: usize,
}

impl Entry {
    fn attributes(&self) -> u64 {
        self.data.map_or(abi::DIRECTORY, |data| data.len() as u64)
    }
}

fn entry(offset: usize) -> Option<Entry> {
    if offset == 0 {
        return Some(Entry {
            parent: 0,
            name: b"",
            data: None,
            next: ARCHIVE_HEADER,
        });
    }
    let archive = image();
    let header = archive.get(offset..offset.checked_add(ENTRY_HEADER)?)?;
    let field = |start| u32::from_le_bytes(header[start..start + 4].try_into().unwrap());
    let parent = field(0) as usize;
    let size = field(4);
    let name_start = offset + ENTRY_HEADER;
    let name_end = name_start.checked_add(field(8) as usize)?;
    let name = archive.get(name_start..name_end)?;
    let (data, next) = if size == u32::MAX {
        (None, name_end)
    } else {
        let end = name_end.checked_add(size as usize)?;
        (Some(archive.get(name_end..end)?), end)
    };
    Some(Entry {
        parent,
        name,
        data,
        next,
    })
}

fn child(parent: usize, name: &[u8]) -> Option<usize> {
    let mut offset = ARCHIVE_HEADER;
    while let Some(node) = entry(offset) {
        if node.parent == parent && node.name == name {
            return Some(offset);
        }
        offset = node.next;
    }
    None
}

fn resolve(cwd: usize, path: &[u8]) -> Result<usize, i64> {
    if path.is_empty() {
        return Err(NOT_FOUND);
    }
    if path.contains(&0) {
        return Err(INVALID);
    }
    let mut offset = if path.starts_with(b"/") { 0 } else { cwd };
    for part in path.split(|&byte| byte == b'/') {
        let node = entry(offset).expect("entry offset from boot filesystem");
        if node.data.is_some() {
            return Err(NOT_DIR);
        }
        offset = match part {
            b"" | b"." => offset,
            b".." => node.parent,
            name if name.len() > abi::MAX_NAME => return Err(NAME_TOO_LONG),
            name => child(offset, name).ok_or(NOT_FOUND)?,
        };
    }
    Ok(offset)
}

fn absolute_path(mut offset: usize, output: &mut [u8]) -> Result<usize, i64> {
    let mut start = output.len();
    if offset == 0 {
        start = start.checked_sub(1).ok_or(RANGE)?;
        output[start] = b'/';
    }
    while offset != 0 {
        let node = entry(offset).expect("entry offset from boot filesystem");
        start = start.checked_sub(node.name.len() + 1).ok_or(RANGE)?;
        output[start] = b'/';
        output[start + 1..start + 1 + node.name.len()].copy_from_slice(node.name);
        offset = node.parent;
    }
    let length = output.len() - start;
    output.copy_within(start.., 0);
    Ok(length)
}

struct Handle {
    entry: usize,
    position: u64,
    references: u32,
}

struct Process {
    cwd: usize,
    handles: [Option<Handle>; 32],
}

impl Process {
    const fn new() -> Self {
        Self {
            cwd: 0,
            handles: [const { None }; 32],
        }
    }

    fn open(&mut self, offset: usize, flags: u64) -> Result<u64, i64> {
        let is_dir = entry(offset)
            .expect("entry offset from boot filesystem")
            .data
            .is_none();
        match flags {
            abi::OPEN_DIR if !is_dir => return Err(NOT_DIR),
            0 if is_dir => return Err(IS_DIR),
            abi::OPEN_DIR | 0 => {}
            _ => return Err(INVALID),
        }
        let index = self
            .handles
            .iter()
            .position(Option::is_none)
            .ok_or(TOO_MANY_FILES)?;
        self.handles[index] = Some(Handle {
            entry: offset,
            position: if is_dir { ARCHIVE_HEADER as u64 } else { 0 },
            references: 1,
        });
        Ok(FIRST_FD + index as u64)
    }

    fn slot(&mut self, fd: u64) -> Result<&mut Option<Handle>, i64> {
        let index = fd.checked_sub(FIRST_FD).ok_or(BAD_FD)? as usize;
        self.handles.get_mut(index).ok_or(BAD_FD)
    }

    fn handle(&mut self, fd: u64) -> Result<&mut Handle, i64> {
        self.slot(fd)?.as_mut().ok_or(BAD_FD)
    }
}

struct ProcessStorage {
    busy: AtomicBool,
    process: UnsafeCell<Process>,
}

// The userspace interrupt gate disables IRQs and only the BSP runs userspace.
// The guard also checks that these callers never access the state concurrently.
unsafe impl Sync for ProcessStorage {}

static PROCESS: ProcessStorage = ProcessStorage {
    busy: AtomicBool::new(false),
    process: UnsafeCell::new(Process::new()),
};

fn with_process<T>(f: impl FnOnce(&mut Process) -> T) -> T {
    assert!(!PROCESS.busy.swap(true, Ordering::Acquire));
    let result = f(unsafe { &mut *PROCESS.process.get() });
    PROCESS.busy.store(false, Ordering::Release);
    result
}

pub(crate) fn reset_process() {
    with_process(|process| *process = Process::new());
}

fn with_input<T>(
    address: u64,
    length: u64,
    f: impl FnOnce(&[u8]) -> Result<T, i64>,
) -> Result<T, i64> {
    if length > abi::MAX_PATH as u64 {
        return Err(NAME_TOO_LONG);
    }
    if length == 0 {
        return f(&[]);
    }
    if !vm::user_buffer(address, length, false) {
        return Err(BAD_ADDRESS);
    }
    f(unsafe { slice::from_raw_parts(address as *const u8, length as usize) })
}

fn with_output<T>(
    address: u64,
    length: u64,
    f: impl FnOnce(&mut [u8]) -> Result<T, i64>,
) -> Result<T, i64> {
    if length == 0 {
        return f(&mut []);
    }
    if !vm::user_buffer(address, length, true) {
        return Err(BAD_ADDRESS);
    }
    f(unsafe { slice::from_raw_parts_mut(address as *mut u8, length as usize) })
}

pub(crate) fn syscall(number: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
    with_process(|process| dispatch(process, number, a, b, c, d))
        .map_or_else(|error| error, |value| value as i64)
}

fn dispatch(
    process: &mut Process,
    number: u64,
    a: u64,
    b: u64,
    c: u64,
    d: u64,
) -> Result<u64, i64> {
    match number {
        abi::OPEN | abi::STAT | abi::CHDIR | abi::CANONICALIZE => {
            // Finish the input borrow before writing output, since user buffers can overlap.
            let offset = with_input(a, b, |path| resolve(process.cwd, path))?;
            match number {
                abi::OPEN => process.open(offset, c),
                abi::STAT => Ok(entry(offset).unwrap().attributes()),
                abi::CHDIR => {
                    if entry(offset).unwrap().data.is_some() {
                        return Err(NOT_DIR);
                    }
                    process.cwd = offset;
                    Ok(0)
                }
                _ => with_output(c, d.min(abi::MAX_PATH as u64), |output| {
                    absolute_path(offset, output).map(|length| length as u64)
                }),
            }
        }
        abi::GETCWD => with_output(a, b.min(abi::MAX_PATH as u64), |output| {
            absolute_path(process.cwd, output).map(|length| length as u64)
        }),
        abi::CLOSE => {
            let slot = process.slot(a)?;
            let handle = slot.as_mut().ok_or(BAD_FD)?;
            handle.references -= 1;
            if handle.references == 0 {
                *slot = None;
            }
            Ok(0)
        }
        abi::DUP => {
            let handle = process.handle(a)?;
            handle.references = handle.references.checked_add(1).ok_or(TOO_MANY_FILES)?;
            Ok(a)
        }
        abi::FSTAT => Ok(entry(process.handle(a)?.entry).unwrap().attributes()),
        abi::READ => read(process.handle(a)?, b, c.min(abi::MAX_READ as u64)),
        abi::SEEK => seek(process.handle(a)?, b, c),
        abi::READ_DIR => read_dir(process.handle(a)?, b, c),
        _ => Err(INVALID),
    }
}

fn read(handle: &mut Handle, address: u64, length: u64) -> Result<u64, i64> {
    let data = entry(handle.entry).unwrap().data.ok_or(IS_DIR)?;
    let start = handle.position.min(data.len() as u64) as usize;
    let count = length.min((data.len() - start) as u64);
    with_output(address, count, |output| {
        output.copy_from_slice(&data[start..start + count as usize]);
        Ok(())
    })?;
    handle.position += count;
    Ok(count)
}

fn seek(handle: &mut Handle, offset: u64, origin: u64) -> Result<u64, i64> {
    let data = entry(handle.entry).unwrap().data.ok_or(IS_DIR)?;
    let position = match origin {
        abi::SEEK_SET => Some(offset),
        abi::SEEK_CUR => handle.position.checked_add_signed(offset as i64),
        abi::SEEK_END => (data.len() as u64).checked_add_signed(offset as i64),
        _ => None,
    }
    .filter(|&position| position <= i64::MAX as u64)
    .ok_or(INVALID)?;
    handle.position = position;
    Ok(position)
}

fn read_dir(handle: &mut Handle, address: u64, capacity: u64) -> Result<u64, i64> {
    if entry(handle.entry).unwrap().data.is_some() {
        return Err(NOT_DIR);
    }
    let mut offset = handle.position as usize;
    while let Some(node) = entry(offset) {
        offset = node.next;
        if node.parent != handle.entry {
            continue;
        }
        let length = (8 + node.name.len()) as u64;
        if length > capacity {
            return Err(RANGE);
        }
        with_output(address, length, |output| {
            output[..8].copy_from_slice(&node.attributes().to_le_bytes());
            output[8..].copy_from_slice(node.name);
            Ok(())
        })?;
        handle.position = offset as u64;
        return Ok(length);
    }
    handle.position = offset as u64;
    Ok(0)
}
