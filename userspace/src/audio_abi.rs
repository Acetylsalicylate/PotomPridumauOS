// RAX selects an audio call, with the signed result returned in RAX.
pub const START: u64 = 17;
pub const QUEUE: u64 = 18; // RDI = PCM buffer, RSI = byte count.
pub const DRAIN: u64 = 19; // Returns -11 while audio is still queued.
pub const STOP: u64 = 20;

pub const BLOCK_BYTES: usize = 4096;
pub const FRAME_BYTES: usize = 4;
pub const SAMPLE_RATE: u32 = 48_000;
