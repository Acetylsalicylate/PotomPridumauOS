pub const RUN: u64 = 29;
pub const IS_TERMINAL: u64 = 30;
pub const MAX_ARGUMENT_BYTES: usize = 4096;
pub const RUN_FAULT: u64 = u32::MAX as u64 + 1;
pub const SPAWN: u64 = 34;
pub const WAIT: u64 = 35;
pub const GETPID: u64 = 36;
pub const GETPPID: u64 = 37;
pub const IPC_SEND: u64 = 38;
pub const IPC_RECEIVE: u64 = 39;
pub const TTY_SPAWN: u64 = 40;
pub const TTY_INPUT: u64 = 41;
pub const TTY_OUTPUT: u64 = 42;
pub const TERMINATE: u64 = 43;
pub const SPAWN_FOREGROUND: u64 = 44;

pub const WAIT_PENDING: u64 = RUN_FAULT + 1;
pub const MAX_MESSAGE_BYTES: usize = 4096;

// Desktop session snapshot and PCI inventory. See userspace/libcxx/include/potom.h.
pub const SNAPSHOT: u64 = 48;
pub const PCI_LIST: u64 = 49;
pub const MMAP: u64 = 50;
pub const MUNMAP: u64 = 51;

// TID обозначает поток внутри процесса. THREAD_SLOT возвращает временный
// индекс для TLS, который нельзя сохранять в качестве идентификатора для join.
pub const THREAD_START: u64 = 64;
pub const THREAD_END: u64 = 65;
pub const THREAD_JOIN: u64 = 66;
pub const THREAD_RELEASE: u64 = 67;
pub const THREAD_ID: u64 = 68;
pub const THREAD_YIELD: u64 = 69;
pub const WAIT_WORD: u64 = 70;
pub const SIGNAL_WORD: u64 = 71;
pub const THREAD_SLOT: u64 = 72;
pub const THREAD_LIMIT: usize = 8;
