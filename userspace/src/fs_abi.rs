// Filesystem calls use RDI, RSI, RDX and RCX in the argument order below.
// Paths are byte slices without a terminator. Errors are negative in RAX.
// Metadata is the file size in the low 32 bits or DIRECTORY for a directory.
// READ_DIR writes eight metadata bytes followed by the name and returns the
// number of bytes written (zero at end of directory).

// OPEN(path, len, flags), CLOSE(fd), READ(fd, out, len), SEEK(fd, offset, origin)
pub const OPEN: u64 = 6;
pub const CLOSE: u64 = 7;
pub const READ: u64 = 8;
pub const SEEK: u64 = 9;
// STAT(path, len), FSTAT(fd), DUP(fd), READ_DIR(fd, out, capacity)
pub const STAT: u64 = 10;
pub const FSTAT: u64 = 11;
pub const DUP: u64 = 12;
pub const READ_DIR: u64 = 13;
// CANONICALIZE(path, len, out, capacity), GETCWD(out, capacity), CHDIR(path, len)
pub const CANONICALIZE: u64 = 14;
pub const GETCWD: u64 = 15;
pub const CHDIR: u64 = 16;
// WRITE(fd, buffer, len), SYNC(fd), RESIZE(fd, len)
pub const WRITE: u64 = 21;
pub const SYNC: u64 = 22;
pub const RESIZE: u64 = 23;
// MKDIR/UNLINK/RMDIR(path, len), RENAME(old, old_len, new, new_len)
pub const MKDIR: u64 = 24;
pub const UNLINK: u64 = 25;
pub const RMDIR: u64 = 26;
pub const RENAME: u64 = 27;
pub const SYNC_VOLUME: u64 = 28;

pub const OPEN_DIR: u64 = 1;
pub const OPEN_READ: u64 = 1 << 1;
pub const OPEN_WRITE: u64 = 1 << 2;
pub const OPEN_APPEND: u64 = 1 << 3;
pub const OPEN_CREATE: u64 = 1 << 4;
pub const OPEN_TRUNCATE: u64 = 1 << 5;
pub const OPEN_EXCLUSIVE: u64 = 1 << 6;
pub const SEEK_SET: u64 = 0;
pub const SEEK_CUR: u64 = 1;
pub const SEEK_END: u64 = 2;
pub const DIRECTORY: u64 = 1 << 32;
pub const READ_ONLY: u64 = 1 << 33;
pub const MAX_PATH: usize = 4096;
pub const MAX_NAME: usize = 255;
pub const MAX_READ: usize = 4096;

// COPY_TO_DATA(readable package fd, empty writable data fd), leaves positions unchanged.
pub const COPY_TO_DATA: u64 = 47;
