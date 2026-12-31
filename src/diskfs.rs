//! FAT32 over a boot-selected block device or partition.
use crate::errno::Errno;
use core::{char, str};

use lamfat::{self, IoBase, Read, Seek, SeekFrom, Write};

use crate::{ata, block, fs_abi as abi, rtc, usb};

type FatError = lamfat::Error<block::Error>;
pub(crate) type Volume = lamfat::FileSystem<Cursor, FatClock>;
type Dir<'a> = lamfat::Dir<'a, Cursor, FatClock, lamfat::LossyOemCpConverter>;
type Entry<'a> = lamfat::DirEntry<'a, Cursor, FatClock, lamfat::LossyOemCpConverter>;
type File<'a> = lamfat::File<'a, Cursor, FatClock, lamfat::LossyOemCpConverter>;

#[derive(Debug)]
pub(crate) struct FatClock;

impl lamfat::TimeProvider for FatClock {
    fn get_current_date(&self) -> lamfat::Date {
        self.get_current_date_time().date
    }

    fn get_current_date_time(&self) -> lamfat::DateTime {
        let (date, time) = match rtc::date_time() {
            Some(now) => (
                lamfat::Date::new(now.year, now.month, now.day),
                lamfat::Time::new(now.hour, now.minute, now.second, 0),
            ),
            None => (lamfat::Date::new(1980, 1, 1), lamfat::Time::new(0, 0, 0, 0)),
        };
        lamfat::DateTime::new(date, time)
    }
}

impl lamfat::IoError for block::Error {
    fn is_interrupted(&self) -> bool {
        false
    }
    fn new_unexpected_eof_error() -> Self {
        Self::Io
    }
    fn new_write_zero_error() -> Self {
        Self::Io
    }
}

impl From<FatError> for Errno {
    fn from(error: FatError) -> Self {
        match error {
            FatError::Io(error) => error.into(),
            FatError::NotFound => Errno::ENOENT,
            FatError::AlreadyExists => Errno::EEXIST,
            FatError::NotEnoughSpace => Errno::ENOSPC,
            FatError::DirectoryIsNotEmpty => Errno::ENOTEMPTY,
            FatError::InvalidFileNameLength => Errno::ENAMETOOLONG,
            FatError::InvalidInput | FatError::UnsupportedFileNameCharacter => Errno::EINVAL,
            _ => Errno::EIO,
        }
    }
}

// The filesystem owns the device. Short-lived files borrow only the volume.
// All accesses, including direct reads, run under the filesystem lock.
pub(crate) struct MountedDisk {
    volume: Volume,
    pub(crate) length: u64,
}

pub(crate) struct Cursor {
    disk: block::Disk,
    start: u64,
    length: u64,
    position: u64,
    generation: u64,
}

impl IoBase for Cursor {
    type Error = block::Error;
}

impl Read for Cursor {
    fn read(&mut self, output: &mut [u8]) -> Result<usize, Self::Error> {
        let available = (self.length - self.position).min(output.len() as u64) as usize;
        let count = self
            .disk
            .read(self.start + self.position, &mut output[..available])?;
        self.position += count as u64;
        Ok(count)
    }
}

impl Write for Cursor {
    fn write(&mut self, bytes: &[u8]) -> Result<usize, Self::Error> {
        self.generation = self.generation.wrapping_add(1);
        let available = (self.length - self.position).min(bytes.len() as u64) as usize;
        let count = self
            .disk
            .write(self.start + self.position, &bytes[..available])?;
        self.position += count as u64;
        Ok(count)
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        self.disk.commit()
    }
}

impl Seek for Cursor {
    fn seek(&mut self, position: SeekFrom) -> Result<u64, Self::Error> {
        self.position = match position {
            SeekFrom::Start(start) => Some(start),
            SeekFrom::End(offset) => self.length.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        }
        .filter(|&position| position <= self.length)
        .ok_or(block::Error::Invalid)?;
        Ok(self.position)
    }
}

fn mount(disk: block::Disk, start: u64, length: u64) -> Result<MountedDisk, FatError> {
    let cursor = Cursor {
        disk,
        start,
        length,
        position: 0,
        generation: 0,
    };
    let volume = Volume::new(cursor, lamfat::FsOptions::new().time_provider(FatClock))?;
    if volume.fat_type() != lamfat::FatType::Fat32 {
        return Err(FatError::InvalidInput);
    }
    Ok(MountedDisk { volume, length })
}

pub(crate) fn probe_ide(packages: bool) -> Result<MountedDisk, Errno> {
    let disk = block::Disk::Ide(ata::Disk::probe(packages).map_err(block::Error::from)?);
    let length = disk.length();
    let mounted = mount(disk, 0, length)?;
    let label = if packages { b"POTOMPKGS" } else { b"POTOMDATA" };
    if mounted.volume.volume_label_as_bytes() != label {
        return Err(Errno::EINVAL);
    }
    Ok(mounted)
}

pub(crate) fn probe_usb() -> Result<MountedDisk, Errno> {
    let mut error = Errno::ENODEV;
    for id in usb::storage_devices()? {
        match find_fat32(id) {
            Ok(disk) => return Ok(disk),
            Err(cause) => error = cause,
        }
    }
    Err(error)
}

fn find_fat32(id: usb::DriveId) -> Result<MountedDisk, Errno> {
    let mut disk = block::Disk::Usb(usb::Disk::open(id)?);
    let sector_size = disk.sector_size() as u64;
    let disk_length = disk.length();
    let mut boot = [0; 512];
    if disk.read(0, &mut boot)? != boot.len() || boot[510..] != [0x55, 0xaa] {
        return Err(Errno::EINVAL);
    }

    // Try the whole medium first, then primary MBR partitions. Only reopen
    // the same device generation if lamfat rejected a plausible boot sector.
    let mut candidates = [(0, disk_length); 5];
    let mut count = 1;
    for entry in boot[446..510].chunks_exact(16) {
        if !matches!(entry[4], 0x0b | 0x0c | 0x83) {
            continue;
        }
        let start = u64::from(u32::from_le_bytes(entry[8..12].try_into().unwrap())) * sector_size;
        let length = u64::from(u32::from_le_bytes(entry[12..16].try_into().unwrap())) * sector_size;
        if start != 0 && length != 0 && start + length <= disk_length {
            candidates[count] = (start, length);
            count += 1;
        }
    }
    for &(start, length) in &candidates[..count] {
        if start != 0 && disk.read(start, &mut boot)? != boot.len() {
            continue;
        }
        if !fat32_boot_sector(&boot, sector_size, length) {
            continue;
        }
        match mount(disk, start, length) {
            Ok(mounted) => return Ok(mounted),
            Err(FatError::Io(error)) => return Err(error.into()),
            Err(_) => disk = block::Disk::Usb(usb::Disk::open(id)?),
        }
    }
    Err(Errno::EINVAL)
}

fn fat32_boot_sector(boot: &[u8; 512], sector_size: u64, length: u64) -> bool {
    let bytes_per_sector = u64::from(u16::from_le_bytes([boot[11], boot[12]]));
    let total_sectors = u64::from(u32::from_le_bytes(boot[32..36].try_into().unwrap()));
    matches!(boot[0], 0xeb | 0xe9)
        && boot[510..] == [0x55, 0xaa]
        && bytes_per_sector == sector_size
        && boot[13].is_power_of_two()
        && boot[17..19] == [0; 2]
        && boot[22..24] == [0; 2]
        && boot[36..40] != [0; 4]
        && total_sectors != 0
        && total_sectors <= length / sector_size
}

// Commit partial sectors even on an operation error. FSInfo and the device
// cache barrier are handled separately by explicit sync and session teardown.
pub(crate) fn access<T>(
    disk: &mut MountedDisk,
    operation: impl FnOnce(&Volume) -> Result<T, Errno>,
) -> Result<T, Errno> {
    let result = operation(&disk.volume);
    let commit = disk.volume.storage_mut().flush();
    let value = result?;
    commit?;
    Ok(value)
}

pub(crate) fn sync(disk: &mut MountedDisk) -> Result<(), Errno> {
    disk.volume.flush()?;
    disk.volume.storage_mut().disk.sync()?;
    Ok(())
}

fn directory<'a>(volume: &'a Volume, path: &str) -> Result<Dir<'a>, Errno> {
    let mut dir = volume.root_dir();
    if !path.is_empty() {
        for name in path.split('/') {
            dir = dir.open_dir(name)?;
        }
    }
    Ok(dir)
}

fn parent<'a, 'p>(volume: &'a Volume, path: &'p str) -> Result<(Dir<'a>, &'p str), Errno> {
    let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
    Ok((directory(volume, parent)?, name))
}

pub(crate) struct Name {
    bytes: [u8; abi::MAX_NAME],
    length: usize,
}
impl Name {
    fn from_chars(chars: impl Iterator<Item = char>) -> Result<Self, Errno> {
        let mut name = Self {
            bytes: [0; abi::MAX_NAME],
            length: 0,
        };
        for character in chars {
            let end = name.length + character.len_utf8();
            character.encode_utf8(
                name.bytes
                    .get_mut(name.length..end)
                    .ok_or(Errno::ENAMETOOLONG)?,
            );
            name.length = end;
        }
        Ok(name)
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    fn matches(&self, other: &str) -> bool {
        str::from_utf8(self.as_bytes())
            .unwrap()
            .chars()
            .flat_map(char::to_uppercase)
            .eq(other.chars().flat_map(char::to_uppercase))
    }
}

fn short_name(entry: &Entry<'_>) -> Result<Name, Errno> {
    Name::from_chars(entry.short_file_name_as_bytes().iter().map(|&byte| {
        if byte.is_ascii() {
            char::from(byte)
        } else {
            char::REPLACEMENT_CHARACTER
        }
    }))
}

fn name(entry: &Entry<'_>) -> Result<Name, Errno> {
    if let Some(units) = entry.long_file_name_as_ucs2_units() {
        return Name::from_chars(
            char::decode_utf16(units.iter().copied())
                .map(|result| result.unwrap_or(char::REPLACEMENT_CHARACTER)),
        );
    }
    short_name(entry)
}

fn attributes(entry: &Entry<'_>) -> u64 {
    let kind = if entry.is_dir() {
        abi::DIRECTORY
    } else {
        entry.len()
    };
    if entry
        .attributes()
        .contains(lamfat::FileAttributes::READ_ONLY)
    {
        kind | abi::READ_ONLY
    } else {
        kind
    }
}

pub(crate) fn lookup(volume: &Volume, parent: &str, part: &str) -> Result<(Name, u64), Errno> {
    for entry in directory(volume, parent)?.iter() {
        let entry = entry?;
        let actual = match name(&entry) {
            Ok(actual) => actual,
            Err(error) if short_name(&entry)?.matches(part) => return Err(error),
            Err(_) => continue,
        };
        if actual.matches(part) || short_name(&entry)?.matches(part) {
            return Ok((actual, attributes(&entry)));
        }
    }
    Err(Errno::ENOENT)
}

pub(crate) fn list(
    volume: &Volume,
    path: &str,
    mut cursor: u64,
) -> Result<Option<(Name, u64, u64)>, Errno> {
    // Count bytes in the FAT directory stream, including deleted slots
    // and long names. Removing a child must not skip its successor.
    let mut entries = directory(volume, path)?.iter();
    while let Some(entry) = entries.next_at(&mut cursor)? {
        if matches!(entry.short_file_name_as_bytes(), b"." | b"..") {
            continue;
        }
        return Ok(Some((name(&entry)?, attributes(&entry), cursor)));
    }
    Ok(None)
}

fn file<'a>(volume: &'a Volume, path: &str) -> Result<File<'a>, Errno> {
    let (dir, name) = parent(volume, path)?;
    dir.open_file(name).map_err(Errno::from)
}

pub(crate) fn prepare(
    volume: &Volume,
    path: &str,
    create: bool,
    truncate: bool,
) -> Result<(), Errno> {
    if create {
        let (dir, name) = parent(volume, path)?;
        let mut file = dir.create_file(name)?;
        file.flush()?;
    } else if truncate {
        let mut file = file(volume, path)?;
        file.truncate()?;
        file.flush()?;
    }
    Ok(())
}

pub(crate) fn size(volume: &Volume, path: &str) -> Result<u64, Errno> {
    let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
    let (_, attributes) = lookup(volume, parent, name)?;
    Ok(attributes & u64::from(u32::MAX))
}

pub(crate) fn with_reader<T>(
    volume: &Volume,
    path: &str,
    f: impl FnOnce(&mut dyn FnMut(usize, &mut [u8]) -> Result<(), Errno>) -> Result<T, Errno>,
) -> Result<T, Errno> {
    let mut file = file(volume, path)?;
    let mut position = 0;
    f(&mut |at, out| {
        if position != at {
            file.seek(SeekFrom::Start(at as u64))?;
        }
        file.read_exact(out)?;
        position = at + out.len();
        Ok(())
    })
}

pub(crate) fn read(
    volume: &Volume,
    path: &str,
    position: u64,
    buffer: &mut [u8],
) -> Result<u64, Errno> {
    if position > u64::from(u32::MAX) {
        return Ok(0);
    }
    let mut file = file(volume, path)?;
    file.seek(SeekFrom::Start(position))?;
    let mut count = 0;
    while count < buffer.len() {
        let part = file.read(&mut buffer[count..])?;
        if part == 0 {
            break;
        }
        count += part;
    }
    Ok(count as u64)
}

fn extend(file: &mut File<'_>, floor: u64, size: u64) -> Result<(), Errno> {
    if size > u64::from(u32::MAX) {
        return Err(Errno::EFBIG);
    }
    if size > floor {
        file.seek(SeekFrom::Start(floor))?;
        let zeros = [0; ata::SECTOR];
        let mut remaining = size - floor;
        while remaining != 0 {
            let count = remaining.min(zeros.len() as u64) as usize;
            file.write_all(&zeros[..count])?;
            remaining -= count as u64;
        }
    }
    Ok(())
}

pub(crate) fn write(
    volume: &Volume,
    path: &str,
    position: u64,
    append: bool,
    bytes: &[u8],
) -> Result<(u64, u64), Errno> {
    let mut file = file(volume, path)?;
    let size = file.seek(SeekFrom::End(0))?;
    let position = if append { size } else { position };
    extend(&mut file, size, position)?;
    file.seek(SeekFrom::Start(position))?;
    let count = file.write(bytes)? as u64;
    file.flush()?;
    if count == 0 && !bytes.is_empty() {
        return Err(Errno::EFBIG);
    }
    Ok((count, position + count))
}

pub(crate) fn resize(volume: &Volume, path: &str, size: u64) -> Result<(), Errno> {
    let mut file = file(volume, path)?;
    let old = file.seek(SeekFrom::End(0))?;
    if size < old {
        file.seek(SeekFrom::Start(size))?;
        file.truncate()?;
    } else {
        extend(&mut file, old, size)?;
    }
    file.flush().map_err(Errno::from)
}

pub(crate) fn mkdir(volume: &Volume, path: &str) -> Result<(), Errno> {
    let (dir, name) = parent(volume, path)?;
    dir.create_dir(name).map(drop).map_err(Errno::from)
}

pub(crate) fn remove(volume: &Volume, path: &str) -> Result<(), Errno> {
    let (dir, name) = parent(volume, path)?;
    dir.remove(name).map_err(Errno::from)
}

pub(crate) fn rename(volume: &Volume, from: &str, to: &str) -> Result<(), Errno> {
    let (source, old) = parent(volume, from)?;
    let (destination, new) = parent(volume, to)?;
    source.rename(old, &destination, new).map_err(Errno::from)
}

// Keep both FAT cursors open for the whole transfer, including large WADs.
pub(crate) fn copy_to_data(
    repo: &Volume,
    source: &str,
    data: &Volume,
    target: &str,
) -> Result<u64, Errno> {
    let mut input = file(repo, source)?;
    let mut output = file(data, target)?;
    if output.seek(SeekFrom::End(0))? != 0 {
        return Err(Errno::EEXIST);
    }
    let mut bytes = [0; 4096];
    let mut copied = 0;
    loop {
        let n = input.read(&mut bytes)?;
        if n == 0 {
            break;
        }
        output.write_all(&bytes[..n])?;
        copied += n as u64;
    }
    output.flush()?;
    Ok(copied)
}

// A WAD may serve thousands of small reads near the end of a long FAT chain.
// Remember a verified contiguous mapping only until the next volume write.
pub(crate) struct ReadMap {
    generation: u64,
    range: Option<(u64, u64)>,
}

pub(crate) fn read_large(
    disk: &mut MountedDisk,
    path: &str,
    position: u64,
    out: &mut [u8],
    cache: &mut Option<ReadMap>,
) -> Result<u64, Errno> {
    let generation = disk.volume.storage_mut().generation;
    if cache
        .as_ref()
        .is_none_or(|map| map.generation != generation)
    {
        let range = access(disk, |volume| {
            let length = size(volume, path)?;
            let mut file = file(volume, path)?;
            let mut start = None;
            let mut total = 0;
            for part in file.extents() {
                let part = part?;
                if part.size == 0 || *start.get_or_insert(part.offset) + total != part.offset {
                    return Ok(None);
                }
                total += u64::from(part.size);
                if total >= length {
                    break;
                }
            }
            Ok(start.filter(|_| total == length).map(|at| (at, length)))
        })?;
        *cache = Some(ReadMap { generation, range });
    }
    let Some((base, length)) = cache.as_ref().and_then(|m| m.range) else {
        return access(disk, |volume| read(volume, path, position, out));
    };
    let disk = disk.volume.storage_mut();
    if base > disk.length || length > disk.length - base {
        return Err(Errno::EIO);
    }
    let n = length.saturating_sub(position).min(out.len() as u64) as usize;
    let mut copied = 0;
    while copied < n {
        let count = disk.disk.read(
            disk.start + base + position + copied as u64,
            &mut out[copied..n],
        )?;
        if count == 0 {
            return Err(Errno::EIO);
        }
        copied += count;
    }
    Ok(copied as u64)
}
