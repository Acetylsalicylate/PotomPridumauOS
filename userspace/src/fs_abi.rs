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

pub const OPEN_DIR: u64 = 1;
pub const SEEK_SET: u64 = 0;
pub const SEEK_CUR: u64 = 1;
pub const SEEK_END: u64 = 2;
pub const DIRECTORY: u64 = 1 << 32;
pub const MAX_PATH: usize = 4096;
pub const MAX_NAME: usize = 255;
pub const MAX_READ: usize = 4096;
