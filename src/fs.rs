use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};
use core::{slice, str};

use crate::{diskfs, fs_abi as abi, vm};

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
        self.data.map_or(abi::DIRECTORY, |data| data.len() as u64) | abi::READ_ONLY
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

#[derive(Clone, PartialEq, Eq)]
struct FatPath {
    bytes: [u8; abi::MAX_PATH],
    length: usize,
}

impl FatPath {
    const fn root() -> Self {
        Self {
            bytes: [0; abi::MAX_PATH],
            length: 0,
        }
    }

    fn as_str(&self) -> &str {
        str::from_utf8(&self.bytes[..self.length]).expect("validated FAT path")
    }

    fn parent(&self) -> &str {
        self.as_str()
            .rsplit_once('/')
            .map_or("", |(parent, _)| parent)
    }

    fn pop(&mut self) {
        let length = self.parent().len();
        self.bytes[length..self.length].fill(0);
        self.length = length;
    }

    fn push(&mut self, name: &str) -> Result<(), i64> {
        let slash = usize::from(self.length != 0);
        let end = self.length + slash + name.len();
        if end > abi::MAX_PATH - b"/data/".len() {
            return Err(NAME_TOO_LONG);
        }
        if slash != 0 {
            self.bytes[self.length] = b'/';
        }
        self.bytes[self.length + slash..end].copy_from_slice(name.as_bytes());
        self.length = end;
        Ok(())
    }
}

#[derive(Clone)]
enum Location {
    Boot(usize),
    Fat(FatPath),
}

impl Location {
    fn absolute(&self, output: &mut [u8]) -> Result<usize, i64> {
        match self {
            Self::Boot(offset) => absolute_path(*offset, output),
            Self::Fat(path) => {
                let prefix: &[u8] = if path.length == 0 {
                    b"/data"
                } else {
                    b"/data/"
                };
                let length = prefix.len() + path.length;
                let target = output.get_mut(..length).ok_or(RANGE)?;
                target[..prefix.len()].copy_from_slice(prefix);
                target[prefix.len()..].copy_from_slice(path.as_str().as_bytes());
                Ok(length)
            }
        }
    }
}

fn is_dir(attributes: u64) -> bool {
    attributes & abi::DIRECTORY != 0
}

fn resolve(
    volume: Option<&diskfs::Volume<'_>>,
    cwd: &Location,
    path: &[u8],
    allow_missing: bool,
) -> Result<(Location, Option<u64>), i64> {
    if path.is_empty() {
        return Err(NOT_FOUND);
    }
    if path.contains(&0) {
        return Err(INVALID);
    }
    let mut location = if path.starts_with(b"/") {
        Location::Boot(0)
    } else {
        cwd.clone()
    };
    let mut attr = match &location {
        Location::Boot(offset) => entry(*offset).unwrap().attributes(),
        Location::Fat(_) => abi::DIRECTORY,
    };
    let mut parts = path.split(|&byte| byte == b'/');
    while let Some(part) = parts.next() {
        if !is_dir(attr) {
            return Err(NOT_DIR);
        }
        if matches!(part, b"" | b".") {
            continue;
        }
        if part.len() > abi::MAX_NAME {
            return Err(NAME_TOO_LONG);
        }
        match &mut location {
            Location::Boot(offset) if *offset == 0 && part == b"data" && volume.is_some() => {
                location = Location::Fat(FatPath::root());
                attr = abi::DIRECTORY;
            }
            Location::Boot(offset) => {
                *offset = match part {
                    b".." => entry(*offset).unwrap().parent,
                    part => match child(*offset, part) {
                        Some(child) => child,
                        None if allow_missing && parts.clone().all(|p| p.is_empty()) => {
                            return Err(-30);
                        }
                        None => return Err(NOT_FOUND),
                    },
                };
                attr = entry(*offset).unwrap().attributes();
            }
            Location::Fat(path) if part == b".." => {
                if path.length == 0 {
                    location = Location::Boot(0);
                    attr = abi::DIRECTORY | abi::READ_ONLY;
                } else {
                    path.pop();
                    attr = abi::DIRECTORY;
                }
            }
            Location::Fat(path) => {
                let part = str::from_utf8(part).map_err(|_| INVALID)?;
                let volume = volume.ok_or(-19i64)?;
                match diskfs::lookup(volume, path.as_str(), part) {
                    Ok((name, found)) => {
                        path.push(str::from_utf8(name.as_bytes()).unwrap())?;
                        attr = found;
                    }
                    Err(NOT_FOUND)
                        if allow_missing && parts.clone().all(|part| part.is_empty()) =>
                    {
                        path.push(part)?;
                        return Ok((location, None));
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok((location, Some(attr)))
}

struct Handle {
    location: Location,
    position: u64,
    attributes: u64,
    flags: u64,
    mount_listed: bool,
    references: u32,
}

struct Process {
    cwd: Location,
    handles: [Option<Handle>; 32],
}

impl Process {
    const fn new() -> Self {
        Self {
            cwd: Location::Boot(0),
            handles: [const { None }; 32],
        }
    }

    fn index(fd: u64) -> Result<usize, i64> {
        let index = fd.checked_sub(FIRST_FD).ok_or(BAD_FD)? as usize;
        if index >= 32 {
            return Err(BAD_FD);
        }
        Ok(index)
    }
}

struct ProcessStorage {
    busy: AtomicBool,
    state: UnsafeCell<Filesystem>,
}

const FIRST_TASK_SLOT: usize = 3;

struct Filesystem {
    disk: Option<diskfs::MountedDisk>,
    processes: [Process; FIRST_TASK_SLOT + crate::user_tasks::MAX_TASKS],
    active: usize,
}

// The userspace interrupt gate disables IRQs and only the BSP runs userspace.
// The guard also checks that these callers never access the state concurrently.
unsafe impl Sync for ProcessStorage {}

static PROCESS: ProcessStorage = ProcessStorage {
    busy: AtomicBool::new(false),
    state: UnsafeCell::new(Filesystem {
        disk: None,
        processes: [const { Process::new() }; FIRST_TASK_SLOT + crate::user_tasks::MAX_TASKS],
        active: 0,
    }),
};

fn with_fs<T>(f: impl FnOnce(&mut Filesystem) -> T) -> T {
    assert!(!PROCESS.busy.swap(true, Ordering::Acquire));
    let result = f(unsafe { &mut *PROCESS.state.get() });
    PROCESS.busy.store(false, Ordering::Release);
    result
}

pub(crate) fn reset_process() {
    with_fs(|fs| {
        reset(&mut fs.processes[fs.active]);
        fs.active = fs.active.saturating_sub(1);
    });
}

fn reset(process: &mut Process) {
    process.cwd = Location::Boot(0);
    for handle in &mut process.handles {
        *handle = None;
    }
}

pub(crate) fn prepare_task(slot: usize) {
    with_fs(|fs| {
        fs.processes[FIRST_TASK_SLOT + slot].cwd = fs.processes[fs.active].cwd.clone();
    });
}

pub(crate) fn select_task(slot: usize) {
    with_fs(|fs| fs.active = FIRST_TASK_SLOT + slot);
}

pub(crate) fn reset_task(slot: usize) {
    with_fs(|fs| {
        let index = FIRST_TASK_SLOT + slot;
        reset(&mut fs.processes[index]);
        if fs.active == index {
            fs.active = 0;
        }
    });
}

pub(crate) fn child_active() -> bool {
    with_fs(|fs| fs.active != 0 && fs.active < FIRST_TASK_SLOT)
}

pub(crate) fn is_terminal(fd: u64) -> i64 {
    if fd < FIRST_FD {
        return 1;
    }
    with_fs(|fs| {
        let process = &fs.processes[fs.active];
        match Process::index(fd) {
            Ok(index) if process.handles[index].is_some() => 0,
            _ => BAD_FD,
        }
    })
}

pub(crate) fn can_run_child() -> bool {
    with_fs(|fs| fs.active + 1 < FIRST_TASK_SLOT)
}

pub(crate) fn begin_child() {
    with_fs(|fs| {
        assert!(fs.active + 1 < FIRST_TASK_SLOT);
        fs.processes[fs.active + 1].cwd = fs.processes[fs.active].cwd.clone();
        fs.active += 1;
    });
}

// Keep the filesystem locked until the loader has copied all PT_LOAD pages.
// No disk-backed buffer or file handle survives the callback.
pub(crate) fn with_executable<T>(
    path: &[u8],
    load: impl FnOnce(usize, &mut dyn FnMut(usize, &mut [u8]) -> Result<(), i64>) -> Result<T, i64>,
) -> Result<T, i64> {
    with_fs(|fs| {
        with_volume(fs.disk.as_mut(), |volume| {
            let (location, attr) = resolve(volume, &fs.processes[fs.active].cwd, path, false)?;
            let attr = attr.ok_or(NOT_FOUND)?;
            if is_dir(attr) {
                return Err(IS_DIR);
            }
            match location {
                Location::Boot(offset) => {
                    let data = entry(offset).unwrap().data.ok_or(IS_DIR)?;
                    load(data.len(), &mut |at, out| {
                        out.copy_from_slice(
                            data.get(at..)
                                .and_then(|s| s.get(..out.len()))
                                .ok_or(-8i64)?,
                        );
                        Ok(())
                    })
                }
                Location::Fat(path) => {
                    let volume = volume.ok_or(-19i64)?;
                    diskfs::with_reader(volume, path.as_str(), |read| {
                        load(attr as u32 as usize, read)
                    })
                }
            }
        })
    })
}

pub(crate) fn with_input<T>(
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

pub(crate) fn with_output<T>(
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
    with_fs(|fs| {
        let (before, remainder) = fs.processes.split_at_mut(fs.active);
        let (process, after) = remainder.split_first_mut().unwrap();
        dispatch(process, (before, after), &mut fs.disk, number, a, b, c, d)
    })
    .map_or_else(|error| error, |value| value as i64)
}

pub(crate) fn mount_data(from_usb: bool) -> Result<(), i64> {
    with_fs(|fs| {
        fs.disk = Some(if from_usb {
            diskfs::probe_usb()?
        } else {
            diskfs::probe_ide()?
        });
        Ok(())
    })
}

fn with_volume<T>(
    disk: Option<&mut diskfs::MountedDisk>,
    operation: impl FnOnce(Option<&diskfs::Volume<'_>>) -> Result<T, i64>,
) -> Result<T, i64> {
    match disk {
        Some(disk) => diskfs::access(disk, |volume| operation(Some(volume))),
        None => operation(None),
    }
}

fn dispatch(
    process: &mut Process,
    other_processes: (&[Process], &[Process]),
    disk: &mut Option<diskfs::MountedDisk>,
    number: u64,
    a: u64,
    b: u64,
    c: u64,
    d: u64,
) -> Result<u64, i64> {
    let Process { cwd, handles } = process;
    match number {
        abi::GETCWD => with_output(a, b.min(abi::MAX_PATH as u64), |output| {
            cwd.absolute(output).map(|length| length as u64)
        }),
        abi::SYNC_VOLUME => diskfs::sync(disk.as_mut().ok_or(-19i64)?).map(|()| 0),
        abi::OPEN => {
            let index = handles
                .iter()
                .position(Option::is_none)
                .ok_or(TOO_MANY_FILES)?;
            let handle = with_volume(disk.as_mut(), |volume| {
                let (location, attr) = with_input(a, b, |path| {
                    let create = c & (abi::OPEN_CREATE | abi::OPEN_EXCLUSIVE) != 0;
                    resolve(volume, cwd, path, create && !path.ends_with(b"/"))
                })?;
                open(volume, location, attr, c)
            })?;
            handles[index] = Some(handle);
            Ok(FIRST_FD + index as u64)
        }
        abi::CHDIR => {
            let target = with_volume(disk.as_mut(), |volume| {
                let (location, attr) = with_input(a, b, |path| resolve(volume, cwd, path, false))?;
                if !is_dir(attr.ok_or(NOT_FOUND)?) {
                    return Err(NOT_DIR);
                }
                Ok(location)
            })?;
            *cwd = target;
            Ok(0)
        }
        abi::STAT | abi::CANONICALIZE | abi::MKDIR | abi::UNLINK | abi::RMDIR | abi::RENAME => {
            with_volume(disk.as_mut(), |volume| {
                let (location, attr) = with_input(a, b, |path| {
                    resolve(volume, cwd, path, number == abi::MKDIR)
                })?;
                match number {
                    abi::STAT => attr.ok_or(NOT_FOUND),
                    abi::CANONICALIZE => with_output(c, d.min(abi::MAX_PATH as u64), |output| {
                        location.absolute(output).map(|length| length as u64)
                    }),
                    abi::MKDIR => {
                        let (volume, path) = writable_path(volume, &location)?;
                        if attr.is_some() {
                            return Err(-17);
                        }
                        diskfs::mkdir(volume, path.as_str()).map(|()| 0)
                    }
                    abi::UNLINK | abi::RMDIR => {
                        let (volume, path) = writable_path(volume, &location)?;
                        let attr = attr.ok_or(NOT_FOUND)?;
                        if number == abi::RMDIR && !is_dir(attr) {
                            return Err(NOT_DIR);
                        }
                        if number == abi::UNLINK && is_dir(attr) {
                            return Err(IS_DIR);
                        }
                        can_mutate(cwd, handles, other_processes, path, attr)?;
                        diskfs::remove(volume, path.as_str()).map(|()| 0)
                    }
                    _ => {
                        let (disk_volume, from) = writable_path(volume, &location)?;
                        let attr = attr.ok_or(NOT_FOUND)?;
                        let (target, exists) =
                            with_input(c, d, |path| resolve(volume, cwd, path, true))?;
                        let Location::Fat(ref to) = target else {
                            return Err(-18);
                        };
                        if from == to {
                            return Ok(0);
                        }
                        if exists.is_some() {
                            return Err(-17);
                        }
                        if is_dir(attr) && inside(to, from) {
                            return Err(INVALID);
                        }
                        can_mutate(cwd, handles, other_processes, from, attr)?;
                        diskfs::rename(disk_volume, from.as_str(), to.as_str()).map(|()| 0)
                    }
                }
            })
        }
        abi::CLOSE => {
            let slot = &mut handles[Process::index(a)?];
            let handle = slot.as_mut().ok_or(BAD_FD)?;
            handle.references -= 1;
            if handle.references == 0 {
                *slot = None;
            }
            Ok(0)
        }
        _ => {
            let handle = handles[Process::index(a)?].as_mut().ok_or(BAD_FD)?;
            match number {
                abi::DUP => {
                    handle.references = handle.references.checked_add(1).ok_or(TOO_MANY_FILES)?;
                    Ok(a)
                }
                abi::SYNC => {
                    if matches!(handle.location, Location::Fat(_)) {
                        diskfs::sync(disk.as_mut().ok_or(-19i64)?)?;
                    }
                    Ok(0)
                }
                abi::FSTAT | abi::READ | abi::SEEK | abi::READ_DIR | abi::WRITE | abi::RESIZE => {
                    if matches!(handle.location, Location::Fat(_)) {
                        diskfs::access(disk.as_mut().ok_or(-19i64)?, |volume| {
                            disk_handle(volume, handle, number, b, c)
                        })
                    } else {
                        boot_handle(handle, disk.is_some(), number, b, c)
                    }
                }
                _ => Err(INVALID),
            }
        }
    }
}

fn writable_path<'a, 'disk, 'path>(
    volume: Option<&'a diskfs::Volume<'disk>>,
    location: &'path Location,
) -> Result<(&'a diskfs::Volume<'disk>, &'path FatPath), i64> {
    match location {
        Location::Fat(path) if path.length != 0 => Ok((volume.ok_or(-19i64)?, path)),
        Location::Fat(_) => Err(-16),
        Location::Boot(_) => Err(-30),
    }
}

fn inside(candidate: &FatPath, path: &FatPath) -> bool {
    let candidate = candidate.as_str();
    let path = path.as_str();
    candidate == path
        || candidate
            .strip_prefix(path)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn can_mutate(
    cwd: &Location,
    handles: &[Option<Handle>],
    other_processes: (&[Process], &[Process]),
    path: &FatPath,
    attr: u64,
) -> Result<(), i64> {
    if attr & abi::READ_ONLY != 0 {
        return Err(-13);
    }
    let in_use = |cwd: &Location, handles: &[Option<Handle>]| {
        matches!(cwd, Location::Fat(current) if inside(current, path))
            || handles
                .iter()
                .flatten()
                .any(|handle| matches!(&handle.location, Location::Fat(open) if inside(open, path)))
    };
    if in_use(cwd, handles)
        || other_processes
            .0
            .iter()
            .chain(other_processes.1)
            .any(|process| in_use(&process.cwd, &process.handles))
    {
        return Err(-16);
    }
    Ok(())
}

fn open(
    volume: Option<&diskfs::Volume<'_>>,
    location: Location,
    attr: Option<u64>,
    flags: u64,
) -> Result<Handle, i64> {
    let flags = if flags == 0 { abi::OPEN_READ } else { flags };
    let write = flags & (abi::OPEN_WRITE | abi::OPEN_APPEND) != 0;
    if flags
        & !(abi::OPEN_DIR
            | abi::OPEN_READ
            | abi::OPEN_WRITE
            | abi::OPEN_APPEND
            | abi::OPEN_CREATE
            | abi::OPEN_TRUNCATE
            | abi::OPEN_EXCLUSIVE)
        != 0
        || flags != abi::OPEN_DIR
            && (flags & abi::OPEN_DIR != 0 || !write && flags != abi::OPEN_READ)
    {
        return Err(INVALID);
    }
    if flags & abi::OPEN_EXCLUSIVE != 0 && attr.is_some() {
        return Err(-17);
    }
    let create = attr.is_none() && flags & (abi::OPEN_CREATE | abi::OPEN_EXCLUSIVE) != 0;
    let attr = if create { 0 } else { attr.ok_or(NOT_FOUND)? };
    if is_dir(attr) && flags != abi::OPEN_DIR {
        return Err(IS_DIR);
    }
    if !is_dir(attr) && flags == abi::OPEN_DIR {
        return Err(NOT_DIR);
    }
    if write {
        let (volume, path) = writable_path(volume, &location)?;
        if attr & abi::READ_ONLY != 0 {
            return Err(-13);
        }
        diskfs::prepare(
            volume,
            path.as_str(),
            create,
            flags & abi::OPEN_TRUNCATE != 0,
        )?;
    }
    let position = if matches!(location, Location::Boot(_)) && is_dir(attr) {
        ARCHIVE_HEADER as u64
    } else {
        0
    };
    Ok(Handle {
        location,
        position,
        attributes: attr,
        flags,
        mount_listed: false,
        references: 1,
    })
}

fn seek_position(position: u64, size: u64, offset: u64, origin: u64) -> Result<u64, i64> {
    match origin {
        abi::SEEK_SET => Some(offset),
        abi::SEEK_CUR => position.checked_add_signed(offset as i64),
        abi::SEEK_END => size.checked_add_signed(offset as i64),
        _ => None,
    }
    .filter(|&position| position <= i64::MAX as u64)
    .ok_or(INVALID)
}

fn dir_record(name: &[u8], attributes: u64, address: u64, capacity: u64) -> Result<u64, i64> {
    let length = (8 + name.len()) as u64;
    if length > capacity {
        return Err(RANGE);
    }
    with_output(address, length, |output| {
        output[..8].copy_from_slice(&attributes.to_le_bytes());
        output[8..].copy_from_slice(name);
        Ok(length)
    })
}

fn boot_handle(
    handle: &mut Handle,
    mounted: bool,
    number: u64,
    b: u64,
    c: u64,
) -> Result<u64, i64> {
    let Location::Boot(offset) = handle.location else {
        unreachable!()
    };
    let node = entry(offset).unwrap();
    match number {
        abi::FSTAT => Ok(node.attributes()),
        abi::READ => {
            let data = node.data.ok_or(IS_DIR)?;
            let start = handle.position.min(data.len() as u64) as usize;
            let count = c.min(abi::MAX_READ as u64).min((data.len() - start) as u64);
            with_output(b, count, |output| {
                output.copy_from_slice(&data[start..start + count as usize]);
                handle.position += count;
                Ok(count)
            })
        }
        abi::SEEK => {
            let length = node.data.ok_or(IS_DIR)?.len() as u64;
            handle.position = seek_position(handle.position, length, b, c)?;
            Ok(handle.position)
        }
        abi::READ_DIR => {
            if node.data.is_some() {
                return Err(NOT_DIR);
            }
            if offset == 0 && mounted && !handle.mount_listed {
                let length = dir_record(b"data", abi::DIRECTORY, b, c)?;
                handle.mount_listed = true;
                return Ok(length);
            }
            let mut cursor = handle.position as usize;
            while let Some(child) = entry(cursor) {
                cursor = child.next;
                if child.parent != offset || mounted && offset == 0 && child.name == b"data" {
                    continue;
                }
                let length = dir_record(child.name, child.attributes(), b, c)?;
                handle.position = cursor as u64;
                return Ok(length);
            }
            handle.position = cursor as u64;
            Ok(0)
        }
        abi::WRITE | abi::RESIZE => Err(-30),
        _ => Err(INVALID),
    }
}

fn disk_handle(
    volume: &diskfs::Volume<'_>,
    handle: &mut Handle,
    number: u64,
    b: u64,
    c: u64,
) -> Result<u64, i64> {
    let Location::Fat(path) = &handle.location else {
        unreachable!()
    };
    let path = path.as_str();
    let directory = is_dir(handle.attributes);
    if number == abi::READ_DIR {
        if !directory {
            return Err(NOT_DIR);
        }
        if let Some((name, attr)) = diskfs::list(volume, path, handle.position)? {
            let length = dir_record(name.as_bytes(), attr, b, c)?;
            handle.position += 1;
            return Ok(length);
        }
        return Ok(0);
    }
    if directory {
        return if number == abi::FSTAT {
            Ok(handle.attributes)
        } else {
            Err(IS_DIR)
        };
    }
    let writable = handle.flags & (abi::OPEN_WRITE | abi::OPEN_APPEND) != 0;
    match number {
        abi::FSTAT => Ok(diskfs::size(volume, path)? | (handle.attributes & abi::READ_ONLY)),
        abi::SEEK => {
            let size = if c == abi::SEEK_END {
                diskfs::size(volume, path)?
            } else {
                0
            };
            handle.position = seek_position(handle.position, size, b, c)?;
            Ok(handle.position)
        }
        abi::READ if handle.flags & abi::OPEN_READ != 0 => {
            with_output(b, c.min(abi::MAX_READ as u64), |buffer| {
                let count = diskfs::read(volume, path, handle.position, buffer)?;
                handle.position += count;
                Ok(count)
            })
        }
        abi::WRITE if writable => {
            if c == 0 {
                return Ok(0);
            }
            with_input(b, c.min(abi::MAX_READ as u64), |bytes| {
                let append = handle.flags & abi::OPEN_APPEND != 0;
                let (count, next) = diskfs::write(volume, path, handle.position, append, bytes)?;
                handle.position = next;
                Ok(count)
            })
        }
        abi::RESIZE if writable => diskfs::resize(volume, path, b).map(|()| 0),
        _ => Err(BAD_FD),
    }
}
