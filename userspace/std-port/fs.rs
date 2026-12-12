pub use super::unsupported::FileTimes;
use crate::ffi::OsString;
use crate::fs::TryLockError;
use crate::io::{self, BorrowedCursor, IoSlice, IoSliceMut, SeekFrom};
use crate::path::{Path, PathBuf};
pub use crate::sys::fs::common::{Dir, exists};
use crate::sys::pal::{abi::syscall4, fs_abi as abi};
use crate::sys::time::SystemTime;
use crate::sys::unsupported;

fn call(number: u64, a: u64, b: u64, c: u64, d: u64) -> io::Result<u64> {
    let result = syscall4(number, a, b, c, d) as i64;
    if result < 0 {
        Err(io::Error::from_raw_os_error(-result as i32))
    } else {
        Ok(result as u64)
    }
}

fn path_call(number: u64, path: &Path, argument: u64) -> io::Result<u64> {
    let bytes = path.as_os_str().as_encoded_bytes();
    call(
        number,
        bytes.as_ptr().addr() as u64,
        bytes.len() as u64,
        argument,
        0,
    )
}

fn read_only<T>() -> io::Result<T> {
    Err(io::Error::from_raw_os_error(30))
}

fn invalid_input<T>() -> io::Result<T> {
    Err(io::Error::from_raw_os_error(22))
}

fn os_string(bytes: Vec<u8>) -> OsString {
    // This target's OsString uses arbitrary bytes, as does the boot filesystem.
    unsafe { OsString::from_encoded_bytes_unchecked(bytes) }
}

#[derive(Clone, Copy)]
pub struct FileAttr(u64);

impl FileAttr {
    pub fn size(&self) -> u64 {
        self.0 & u64::from(u32::MAX)
    }
    pub fn perm(&self) -> FilePermissions {
        FilePermissions(self.0 & abi::READ_ONLY != 0)
    }
    pub fn file_type(&self) -> FileType {
        FileType(self.0 & abi::DIRECTORY != 0)
    }
    pub fn modified(&self) -> io::Result<SystemTime> {
        unsupported()
    }
    pub fn accessed(&self) -> io::Result<SystemTime> {
        unsupported()
    }
    pub fn created(&self) -> io::Result<SystemTime> {
        unsupported()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePermissions(bool);

impl FilePermissions {
    pub fn readonly(&self) -> bool {
        self.0
    }
    pub fn set_readonly(&mut self, readonly: bool) {
        self.0 = readonly;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileType(bool);

impl FileType {
    pub fn is_dir(&self) -> bool {
        self.0
    }
    pub fn is_file(&self) -> bool {
        !self.0
    }
    pub fn is_symlink(&self) -> bool {
        false
    }
}

#[derive(Clone, Debug, Default)]
pub struct OpenOptions {
    read: bool,
    write: bool,
    append: bool,
    truncate: bool,
    create: bool,
    create_new: bool,
}

impl OpenOptions {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn read(&mut self, value: bool) {
        self.read = value;
    }
    pub fn write(&mut self, value: bool) {
        self.write = value;
    }
    pub fn append(&mut self, value: bool) {
        self.append = value;
    }
    pub fn truncate(&mut self, value: bool) {
        self.truncate = value;
    }
    pub fn create(&mut self, value: bool) {
        self.create = value;
    }
    pub fn create_new(&mut self, value: bool) {
        self.create_new = value;
    }
}

#[derive(Debug)]
pub struct File(u64);

impl Drop for File {
    fn drop(&mut self) {
        let _ = call(abi::CLOSE, self.0, 0, 0, 0);
    }
}

impl File {
    pub fn open(path: &Path, opts: &OpenOptions) -> io::Result<Self> {
        let writable = opts.write || opts.append;
        if !writable && (!opts.read || opts.truncate || opts.create || opts.create_new)
            || opts.append && opts.truncate && !opts.create_new
        {
            return invalid_input();
        }
        let mut flags = 0;
        for (enabled, flag) in [
            (opts.read, abi::OPEN_READ),
            (opts.write, abi::OPEN_WRITE),
            (opts.append, abi::OPEN_APPEND),
            (opts.create_new, abi::OPEN_EXCLUSIVE),
            (opts.create && !opts.create_new, abi::OPEN_CREATE),
            (opts.truncate && !opts.create_new, abi::OPEN_TRUNCATE),
        ] {
            if enabled {
                flags |= flag;
            }
        }
        path_call(abi::OPEN, path, flags).map(Self)
    }

    pub fn file_attr(&self) -> io::Result<FileAttr> {
        call(abi::FSTAT, self.0, 0, 0, 0).map(FileAttr)
    }
    pub fn fsync(&self) -> io::Result<()> {
        call(abi::SYNC, self.0, 0, 0, 0).map(drop)
    }
    pub fn datasync(&self) -> io::Result<()> {
        self.fsync()
    }
    pub fn lock(&self) -> io::Result<()> {
        unsupported()
    }
    pub fn lock_shared(&self) -> io::Result<()> {
        unsupported()
    }
    pub fn try_lock(&self) -> Result<(), TryLockError> {
        self.lock().map_err(TryLockError::Error)
    }
    pub fn try_lock_shared(&self) -> Result<(), TryLockError> {
        self.lock_shared().map_err(TryLockError::Error)
    }
    pub fn unlock(&self) -> io::Result<()> {
        unsupported()
    }
    pub fn truncate(&self, size: u64) -> io::Result<()> {
        call(abi::RESIZE, self.0, size, 0, 0).map(drop)
    }
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        call(
            abi::READ,
            self.0,
            buf.as_mut_ptr().addr() as u64,
            buf.len().min(abi::MAX_READ) as u64,
            0,
        )
        .map(|count| count as usize)
    }
    pub fn read_vectored(&self, bufs: &mut [IoSliceMut<'_>]) -> io::Result<usize> {
        io::default_read_vectored(|buf| self.read(buf), bufs)
    }
    pub fn is_read_vectored(&self) -> bool {
        false
    }
    pub fn read_buf(&self, cursor: BorrowedCursor<'_, u8>) -> io::Result<()> {
        io::default_read_buf(|buf| self.read(buf), cursor)
    }
    pub fn write(&self, buf: &[u8]) -> io::Result<usize> {
        call(
            abi::WRITE,
            self.0,
            buf.as_ptr().addr() as u64,
            buf.len().min(abi::MAX_READ) as u64,
            0,
        )
        .map(|n| n as usize)
    }
    pub fn write_vectored(&self, bufs: &[IoSlice<'_>]) -> io::Result<usize> {
        io::default_write_vectored(|buf| self.write(buf), bufs)
    }
    pub fn is_write_vectored(&self) -> bool {
        false
    }
    pub fn flush(&self) -> io::Result<()> {
        self.fsync()
    }
    pub fn seek(&self, pos: SeekFrom) -> io::Result<u64> {
        let (offset, origin) = match pos {
            SeekFrom::Start(offset) => (offset, abi::SEEK_SET),
            SeekFrom::Current(offset) => (offset as u64, abi::SEEK_CUR),
            SeekFrom::End(offset) => (offset as u64, abi::SEEK_END),
        };
        call(abi::SEEK, self.0, offset, origin, 0)
    }
    pub fn size(&self) -> Option<io::Result<u64>> {
        Some(self.file_attr().map(|attr| attr.size()))
    }
    pub fn tell(&self) -> io::Result<u64> {
        self.seek(SeekFrom::Current(0))
    }
    pub fn duplicate(&self) -> io::Result<File> {
        call(abi::DUP, self.0, 0, 0, 0).map(File)
    }
    pub fn set_permissions(&self, _perm: FilePermissions) -> io::Result<()> {
        read_only()
    }
    pub fn set_times(&self, _times: FileTimes) -> io::Result<()> {
        read_only()
    }
}

#[derive(Debug)]
pub struct ReadDir {
    path: PathBuf,
    handle: File,
    finished: bool,
}

impl Iterator for ReadDir {
    type Item = io::Result<DirEntry>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        let mut buffer = [0; 8 + abi::MAX_NAME];
        let result = call(
            abi::READ_DIR,
            self.handle.0,
            buffer.as_mut_ptr().addr() as u64,
            buffer.len() as u64,
            0,
        );
        match result {
            Ok(0) => {
                self.finished = true;
                None
            }
            Ok(length) => {
                let attr = FileAttr(u64::from_le_bytes(buffer[..8].try_into().unwrap()));
                let name = os_string(buffer[8..length as usize].to_vec());
                Some(Ok(DirEntry {
                    path: self.path.join(&name),
                    name,
                    attr,
                }))
            }
            Err(error) => {
                self.finished = true;
                Some(Err(error))
            }
        }
    }
}

pub struct DirEntry {
    path: PathBuf,
    name: OsString,
    attr: FileAttr,
}

impl DirEntry {
    pub fn path(&self) -> PathBuf {
        self.path.clone()
    }
    pub fn file_name(&self) -> OsString {
        self.name.clone()
    }
    pub fn metadata(&self) -> io::Result<FileAttr> {
        Ok(self.attr)
    }
    pub fn file_type(&self) -> io::Result<FileType> {
        Ok(self.attr.file_type())
    }
}

pub fn readdir(path: &Path) -> io::Result<ReadDir> {
    let handle = File(path_call(abi::OPEN, path, abi::OPEN_DIR)?);
    Ok(ReadDir {
        path: path.to_path_buf(),
        handle,
        finished: false,
    })
}

pub fn stat(path: &Path) -> io::Result<FileAttr> {
    path_call(abi::STAT, path, 0).map(FileAttr)
}

pub use self::stat as lstat;

pub fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    let bytes = path.as_os_str().as_encoded_bytes();
    let mut output = vec![0; abi::MAX_PATH];
    let length = call(
        abi::CANONICALIZE,
        bytes.as_ptr().addr() as u64,
        bytes.len() as u64,
        output.as_mut_ptr().addr() as u64,
        output.len() as u64,
    )?;
    output.truncate(length as usize);
    Ok(PathBuf::from(os_string(output)))
}

pub fn getcwd() -> io::Result<PathBuf> {
    let mut output = vec![0; abi::MAX_PATH];
    let length = call(
        abi::GETCWD,
        output.as_mut_ptr().addr() as u64,
        output.len() as u64,
        0,
        0,
    )?;
    output.truncate(length as usize);
    Ok(PathBuf::from(os_string(output)))
}

pub fn chdir(path: &Path) -> io::Result<()> {
    path_call(abi::CHDIR, path, 0).map(drop)
}

#[derive(Debug)]
pub struct DirBuilder;

impl DirBuilder {
    pub fn new() -> Self {
        Self
    }
    pub fn mkdir(&self, path: &Path) -> io::Result<()> {
        path_call(abi::MKDIR, path, 0).map(drop)
    }
}

pub fn unlink(path: &Path) -> io::Result<()> {
    path_call(abi::UNLINK, path, 0).map(drop)
}
pub fn rename(old: &Path, new: &Path) -> io::Result<()> {
    let old = old.as_os_str().as_encoded_bytes();
    let new = new.as_os_str().as_encoded_bytes();
    call(
        abi::RENAME,
        old.as_ptr().addr() as u64,
        old.len() as u64,
        new.as_ptr().addr() as u64,
        new.len() as u64,
    )
    .map(drop)
}
pub fn set_perm(_path: &Path, _perm: FilePermissions) -> io::Result<()> {
    read_only()
}
pub use self::set_perm as set_perm_nofollow;

pub fn set_times(_path: &Path, _times: FileTimes) -> io::Result<()> {
    read_only()
}
pub use self::set_times as set_times_nofollow;

pub fn rmdir(path: &Path) -> io::Result<()> {
    path_call(abi::RMDIR, path, 0).map(drop)
}
pub fn remove_dir_all(path: &Path) -> io::Result<()> {
    let absolute = canonicalize(path)?;
    if absolute == Path::new("/data") || !absolute.starts_with("/data") {
        return read_only();
    }
    super::common::remove_dir_all(&absolute)
}

pub fn readlink(path: &Path) -> io::Result<PathBuf> {
    stat(path)?;
    invalid_input()
}
pub fn symlink(_original: &Path, _link: &Path) -> io::Result<()> {
    read_only()
}
pub use self::symlink as link;

pub fn copy(from: &Path, to: &Path) -> io::Result<u64> {
    let source = canonicalize(from)?;
    if canonicalize(to).is_ok_and(|destination| destination == source) {
        return invalid_input();
    }
    if source.starts_with("/packages") {
        let input = File::open(
            &source,
            &OpenOptions {
                read: true,
                ..Default::default()
            },
        )?;
        let output = File::open(
            to,
            &OpenOptions {
                write: true,
                create: true,
                truncate: true,
                ..Default::default()
            },
        )?;
        return call(abi::COPY_TO_DATA, input.0, output.0, 0, 0);
    }
    let mut input = crate::fs::File::open(&source)?;
    let mut output = crate::fs::File::create(to)?;
    io::copy(&mut input, &mut output)
}
