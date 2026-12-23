//! FAT32 over a boot-selected block device or partition.
use core::{char, str};

use lamfat::{self, IoBase, Read, Seek, SeekFrom, Write};

use crate::{ata, block, fs_abi as abi, rtc, usb};

type FatError = lamfat::Error<block::Error>;
pub(crate) type Volume<'a> = lamfat::FileSystem<Cursor<'a>, FatClock>;
type Dir<'a, 'disk> = lamfat::Dir<'a, Cursor<'disk>, FatClock, lamfat::LossyOemCpConverter>;
type Entry<'a, 'disk> = lamfat::DirEntry<'a, Cursor<'disk>, FatClock, lamfat::LossyOemCpConverter>;
type File<'a, 'disk> = lamfat::File<'a, Cursor<'disk>, FatClock, lamfat::LossyOemCpConverter>;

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

fn device_error(error: block::Error) -> i64 {
    match error {
        block::Error::NoDevice => -19,
        block::Error::Io => -5,
        block::Error::Invalid => -22,
    }
}

fn errno(error: FatError) -> i64 {
    match error {
        FatError::Io(error) => device_error(error),
        FatError::NotFound => -2,
        FatError::AlreadyExists => -17,
        FatError::NotEnoughSpace => -28,
        FatError::DirectoryIsNotEmpty => -39,
        FatError::InvalidFileNameLength => -36,
        FatError::InvalidInput | FatError::UnsupportedFileNameCharacter => -22,
        _ => -5,
    }
}

pub(crate) struct MountedDisk {
    generation: u64,
    disk: block::Disk,
    start: u64,
    pub(crate) length: u64,
}

pub(crate) struct Cursor<'a> {
    disk: &'a mut MountedDisk,
    position: u64,
}

impl IoBase for Cursor<'_> {
    type Error = block::Error;
}

impl Read for Cursor<'_> {
    fn read(&mut self, output: &mut [u8]) -> Result<usize, Self::Error> {
        let available = (self.disk.length - self.position).min(output.len() as u64) as usize;
        let count = self
            .disk
            .disk
            .read(self.disk.start + self.position, &mut output[..available])?;
        self.position += count as u64;
        Ok(count)
    }
}

impl Write for Cursor<'_> {
    fn write(&mut self, bytes: &[u8]) -> Result<usize, Self::Error> {
        self.disk.generation = self.disk.generation.wrapping_add(1);
        let available = (self.disk.length - self.position).min(bytes.len() as u64) as usize;
        let count = self
            .disk
            .disk
            .write(self.disk.start + self.position, &bytes[..available])?;
        self.position += count as u64;
        Ok(count)
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        self.disk.disk.commit()
    }
}

impl Seek for Cursor<'_> {
    fn seek(&mut self, position: SeekFrom) -> Result<u64, Self::Error> {
        let length = self.disk.length;
        self.position = match position {
            SeekFrom::Start(start) => Some(start),
            SeekFrom::End(offset) => length.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        }
        .filter(|&position| position <= length)
        .ok_or(block::Error::Invalid)?;
        Ok(self.position)
    }
}

pub(crate) fn probe_ide(packages: bool) -> Result<MountedDisk, i64> {
    let disk = block::Disk::Ide(
        ata::Disk::probe(packages)
            .map_err(block::Error::from)
            .map_err(device_error)?,
    );
    let mut mounted = MountedDisk {
        generation: 0,
        length: disk.length(),
        disk,
        start: 0,
    };
    access(&mut mounted, |volume| {
        if volume.fat_type() != lamfat::FatType::Fat32
            || volume.volume_label_as_bytes() != if packages { b"POTOMPKGS" } else { b"POTOMDATA" }
        {
            return Err(-22);
        }
        Ok(())
    })?;
    Ok(mounted)
}

pub(crate) fn probe_usb() -> Result<MountedDisk, i64> {
    let mut error = -19;
    for id in usb::storage_devices().map_err(device_error)? {
        match usb::Disk::open(id)
            .map(block::Disk::Usb)
            .and_then(find_fat32)
        {
            Ok(disk) => return Ok(disk),
            Err(cause) => error = device_error(cause),
        }
    }
    Err(error)
}

fn find_fat32(disk: block::Disk) -> Result<MountedDisk, block::Error> {
    let sector_size = disk.sector_size() as u64;
    let disk_length = disk.length();
    let mut mounted = MountedDisk {
        generation: 0,
        disk,
        start: 0,
        length: disk_length,
    };
    let mut boot = [0; 512];
    if mounted.disk.read(0, &mut boot)? != boot.len() || boot[510..] != [0x55, 0xaa] {
        return Err(block::Error::Invalid);
    }

    // A direct FAT32 volume has no partition table.
    if fat32_boot_sector(&boot, sector_size, disk_length) && validate_fat32(&mut mounted)? {
        return Ok(mounted);
    }

    // Each MBR entry is in units of the device's logical sector size.
    let mut partition_boot = [0; 512];
    for entry in boot[446..510].chunks_exact(16) {
        // Some tools leave the Linux partition type after formatting to FAT32.
        if !matches!(entry[4], 0x0b | 0x0c | 0x83) {
            continue;
        }
        let start = u64::from(u32::from_le_bytes(entry[8..12].try_into().unwrap())) * sector_size;
        let length = u64::from(u32::from_le_bytes(entry[12..16].try_into().unwrap())) * sector_size;
        if start == 0 || length == 0 || start + length > disk_length {
            continue;
        }
        if mounted.disk.read(start, &mut partition_boot)? == partition_boot.len()
            && fat32_boot_sector(&partition_boot, sector_size, length)
        {
            mounted.start = start;
            mounted.length = length;
            if validate_fat32(&mut mounted)? {
                return Ok(mounted);
            }
        }
    }
    Err(block::Error::Invalid)
}

fn validate_fat32(disk: &mut MountedDisk) -> Result<bool, block::Error> {
    match access(disk, |volume| {
        Ok(volume.fat_type() == lamfat::FatType::Fat32)
    }) {
        Ok(valid) => Ok(valid),
        Err(-19) => Err(block::Error::NoDevice),
        Err(-5) => Err(block::Error::Io),
        Err(_) => Ok(false),
    }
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

// FAT objects borrow a short-lived volume. Flushing its metadata at the syscall
// boundary keeps independently opened descriptors coherent without caching
// directory entries in the descriptor table.
pub(crate) fn access<T>(
    disk: &mut MountedDisk,
    operation: impl FnOnce(&Volume<'_>) -> Result<T, i64>,
) -> Result<T, i64> {
    let volume = Volume::new(
        Cursor { disk, position: 0 },
        lamfat::FsOptions::new().time_provider(FatClock),
    )
    .map_err(errno)?;
    let result = operation(&volume);
    let unmount = volume.unmount().map_err(errno);
    let commit = disk.disk.commit().map_err(device_error);
    result.and_then(|value| {
        unmount?;
        commit?;
        Ok(value)
    })
}

pub(crate) fn sync(disk: &mut MountedDisk) -> Result<(), i64> {
    disk.disk.sync().map_err(device_error)
}

fn directory<'a, 'disk>(volume: &'a Volume<'disk>, path: &str) -> Result<Dir<'a, 'disk>, i64> {
    let mut dir = volume.root_dir();
    if !path.is_empty() {
        for name in path.split('/') {
            dir = dir.open_dir(name).map_err(errno)?;
        }
    }
    Ok(dir)
}

fn parent<'a, 'disk, 'p>(
    volume: &'a Volume<'disk>,
    path: &'p str,
) -> Result<(Dir<'a, 'disk>, &'p str), i64> {
    let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
    Ok((directory(volume, parent)?, name))
}

pub(crate) struct Name {
    bytes: [u8; abi::MAX_NAME],
    length: usize,
}
impl Name {
    fn from_chars(chars: impl Iterator<Item = char>) -> Result<Self, i64> {
        let mut name = Self {
            bytes: [0; abi::MAX_NAME],
            length: 0,
        };
        for character in chars {
            let end = name.length + character.len_utf8();
            character.encode_utf8(name.bytes.get_mut(name.length..end).ok_or(-36i64)?);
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

fn short_name(entry: &Entry<'_, '_>) -> Result<Name, i64> {
    Name::from_chars(entry.short_file_name_as_bytes().iter().map(|&byte| {
        if byte.is_ascii() {
            char::from(byte)
        } else {
            char::REPLACEMENT_CHARACTER
        }
    }))
}

fn name(entry: &Entry<'_, '_>) -> Result<Name, i64> {
    if let Some(units) = entry.long_file_name_as_ucs2_units() {
        return Name::from_chars(
            char::decode_utf16(units.iter().copied())
                .map(|result| result.unwrap_or(char::REPLACEMENT_CHARACTER)),
        );
    }
    short_name(entry)
}

fn attributes(entry: &Entry<'_, '_>) -> u64 {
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

pub(crate) fn lookup(volume: &Volume<'_>, parent: &str, part: &str) -> Result<(Name, u64), i64> {
    for entry in directory(volume, parent)?.iter() {
        let entry = entry.map_err(errno)?;
        let actual = match name(&entry) {
            Ok(actual) => actual,
            Err(error) if short_name(&entry)?.matches(part) => return Err(error),
            Err(_) => continue,
        };
        if actual.matches(part) || short_name(&entry)?.matches(part) {
            return Ok((actual, attributes(&entry)));
        }
    }
    Err(-2)
}

pub(crate) fn list(
    volume: &Volume<'_>,
    path: &str,
    mut cursor: u64,
) -> Result<Option<(Name, u64, u64)>, i64> {
    // Count bytes in the FAT directory stream, including deleted slots
    // and long names. Removing a child must not skip its successor.
    let mut entries = directory(volume, path)?.iter();
    while let Some(entry) = entries.next_at(&mut cursor).map_err(errno)? {
        if matches!(entry.short_file_name_as_bytes(), b"." | b"..") {
            continue;
        }
        return Ok(Some((name(&entry)?, attributes(&entry), cursor)));
    }
    Ok(None)
}

fn file<'a, 'disk>(volume: &'a Volume<'disk>, path: &str) -> Result<File<'a, 'disk>, i64> {
    let (dir, name) = parent(volume, path)?;
    dir.open_file(name).map_err(errno)
}

pub(crate) fn prepare(
    volume: &Volume<'_>,
    path: &str,
    create: bool,
    truncate: bool,
) -> Result<(), i64> {
    if create {
        let (dir, name) = parent(volume, path)?;
        let mut file = dir.create_file(name).map_err(errno)?;
        file.flush().map_err(errno)?;
    } else if truncate {
        let mut file = file(volume, path)?;
        file.truncate().map_err(errno)?;
        file.flush().map_err(errno)?;
    }
    Ok(())
}

pub(crate) fn size(volume: &Volume<'_>, path: &str) -> Result<u64, i64> {
    let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
    let (_, attributes) = lookup(volume, parent, name)?;
    Ok(attributes & u64::from(u32::MAX))
}

pub(crate) fn with_reader<T>(
    volume: &Volume<'_>,
    path: &str,
    f: impl FnOnce(&mut dyn FnMut(usize, &mut [u8]) -> Result<(), i64>) -> Result<T, i64>,
) -> Result<T, i64> {
    let mut file = file(volume, path)?;
    let mut position = 0;
    f(&mut |at, out| {
        if position != at {
            file.seek(SeekFrom::Start(at as u64)).map_err(errno)?;
        }
        file.read_exact(out).map_err(errno)?;
        position = at + out.len();
        Ok(())
    })
}

pub(crate) fn read(
    volume: &Volume<'_>,
    path: &str,
    position: u64,
    buffer: &mut [u8],
) -> Result<u64, i64> {
    if position > u64::from(u32::MAX) {
        return Ok(0);
    }
    let mut file = file(volume, path)?;
    file.seek(SeekFrom::Start(position)).map_err(errno)?;
    let mut count = 0;
    while count < buffer.len() {
        let part = file.read(&mut buffer[count..]).map_err(errno)?;
        if part == 0 {
            break;
        }
        count += part;
    }
    Ok(count as u64)
}

fn extend(file: &mut File<'_, '_>, floor: u64, size: u64) -> Result<(), i64> {
    if size > u64::from(u32::MAX) {
        return Err(-27);
    }
    if size > floor {
        file.seek(SeekFrom::Start(floor)).map_err(errno)?;
        let zeros = [0; ata::SECTOR];
        let mut remaining = size - floor;
        while remaining != 0 {
            let count = remaining.min(zeros.len() as u64) as usize;
            file.write_all(&zeros[..count]).map_err(errno)?;
            remaining -= count as u64;
        }
    }
    Ok(())
}

pub(crate) fn write(
    volume: &Volume<'_>,
    path: &str,
    position: u64,
    append: bool,
    bytes: &[u8],
) -> Result<(u64, u64), i64> {
    let mut file = file(volume, path)?;
    let size = file.seek(SeekFrom::End(0)).map_err(errno)?;
    let position = if append { size } else { position };
    extend(&mut file, size, position)?;
    file.seek(SeekFrom::Start(position)).map_err(errno)?;
    let count = file.write(bytes).map_err(errno)? as u64;
    file.flush().map_err(errno)?;
    if count == 0 && !bytes.is_empty() {
        return Err(-27);
    }
    Ok((count, position + count))
}

pub(crate) fn resize(volume: &Volume<'_>, path: &str, size: u64) -> Result<(), i64> {
    let mut file = file(volume, path)?;
    let old = file.seek(SeekFrom::End(0)).map_err(errno)?;
    if size < old {
        file.seek(SeekFrom::Start(size)).map_err(errno)?;
        file.truncate().map_err(errno)?;
    } else {
        extend(&mut file, old, size)?;
    }
    file.flush().map_err(errno)
}

pub(crate) fn mkdir(volume: &Volume<'_>, path: &str) -> Result<(), i64> {
    let (dir, name) = parent(volume, path)?;
    dir.create_dir(name).map(drop).map_err(errno)
}

pub(crate) fn remove(volume: &Volume<'_>, path: &str) -> Result<(), i64> {
    let (dir, name) = parent(volume, path)?;
    dir.remove(name).map_err(errno)
}

pub(crate) fn rename(volume: &Volume<'_>, from: &str, to: &str) -> Result<(), i64> {
    let (source, old) = parent(volume, from)?;
    let (destination, new) = parent(volume, to)?;
    source.rename(old, &destination, new).map_err(errno)
}

// Keep both FAT cursors open for the whole transfer, including large WADs.
pub(crate) fn copy_to_data(
    repo: &Volume<'_>,
    source: &str,
    data: &Volume<'_>,
    target: &str,
) -> Result<u64, i64> {
    let mut input = file(repo, source)?;
    let mut output = file(data, target)?;
    if output.seek(SeekFrom::End(0)).map_err(errno)? != 0 {
        return Err(-17);
    }
    let mut bytes = [0; 4096];
    let mut copied = 0;
    loop {
        let n = input.read(&mut bytes).map_err(errno)?;
        if n == 0 {
            break;
        }
        output.write_all(&bytes[..n]).map_err(errno)?;
        copied += n as u64;
    }
    output.flush().map_err(errno)?;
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
) -> Result<u64, i64> {
    if cache
        .as_ref()
        .is_none_or(|map| map.generation != disk.generation)
    {
        let range = access(disk, |volume| {
            let length = size(volume, path)?;
            let mut file = file(volume, path)?;
            let mut start = None;
            let mut total = 0;
            for part in file.extents() {
                let part = part.map_err(errno)?;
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
        *cache = Some(ReadMap {
            generation: disk.generation,
            range,
        });
    }
    let Some((base, length)) = cache.as_ref().and_then(|m| m.range) else {
        return access(disk, |volume| read(volume, path, position, out));
    };
    if base > disk.length || length > disk.length - base {
        return Err(-5);
    }
    let n = length.saturating_sub(position).min(out.len() as u64) as usize;
    let mut copied = 0;
    while copied < n {
        let count = disk
            .disk
            .read(
                disk.start + base + position + copied as u64,
                &mut out[copied..n],
            )
            .map_err(device_error)?;
        if count == 0 {
            return Err(-5);
        }
        copied += count;
    }
    Ok(copied as u64)
}
