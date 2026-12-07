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
        22 => ErrorKind::InvalidInput,
        38 => ErrorKind::Unsupported,
        _ => ErrorKind::Uncategorized,
    }
}

pub fn error_string(code: i32) -> String {
    match code {
        0 => "success".into(),
        14 => "invalid user buffer".into(),
        22 => "invalid argument".into(),
        38 => "unsupported syscall".into(),
        _ => format!("OS error {code}"),
    }
}
