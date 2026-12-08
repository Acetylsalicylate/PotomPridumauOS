use crate::io::ErrorKind;

pub fn errno() -> i32 {
    // The syscall ABI returns errors directly and maintains no errno variable.
    0
}

pub fn is_interrupted(_: i32) -> bool {
    false
}

pub fn decode_error_kind(code: i32) -> ErrorKind {
    match code {
        2 => ErrorKind::NotFound,
        11 => ErrorKind::WouldBlock,
        16 => ErrorKind::ResourceBusy,
        19 => ErrorKind::NotFound,
        20 => ErrorKind::NotADirectory,
        21 => ErrorKind::IsADirectory,
        22 => ErrorKind::InvalidInput,
        30 => ErrorKind::ReadOnlyFilesystem,
        36 => ErrorKind::InvalidFilename,
        38 | 95 => ErrorKind::Unsupported,
        _ => ErrorKind::Uncategorized,
    }
}

pub fn error_string(code: i32) -> String {
    match code {
        0 => "success".into(),
        2 => "file or directory not found".into(),
        5 => "device I/O error".into(),
        9 => "bad file descriptor".into(),
        11 => "input would block".into(),
        14 => "invalid user buffer".into(),
        16 => "device busy".into(),
        19 => "device not found".into(),
        20 => "not a directory".into(),
        21 => "is a directory".into(),
        22 => "invalid argument".into(),
        24 => "too many open files".into(),
        30 => "read-only filesystem".into(),
        34 => "buffer too small".into(),
        36 => "path is too long".into(),
        38 => "unsupported syscall".into(),
        95 => "operation not supported by the device".into(),
        _ => format!("OS error {code}"),
    }
}
