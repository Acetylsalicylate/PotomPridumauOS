//! PotomPridumauOS process extensions.
#![unstable(feature = "potompridumau_process", issue = "none")]

use crate::ffi::OsStr;
use crate::io;
use crate::path::Path;
use crate::sys::{abi::syscall4, process_abi as abi};

/// Run a boot filesystem ELF and wait for it to finish.
///
/// The child inherits the current directory and the COM1 streams.
/// The result contains the exit code, or `None` if the child faulted.
pub fn run(path: &Path, args: &[impl AsRef<OsStr>]) -> io::Result<Option<i32>> {
    let path = path.as_os_str().as_encoded_bytes();
    let mut arguments = Vec::new();
    for arg in args {
        let bytes = arg.as_ref().as_encoded_bytes();
        if bytes.contains(&0) {
            return Err(io::Error::from_raw_os_error(22));
        }
        if bytes.len() >= abi::MAX_ARGUMENT_BYTES - arguments.len() {
            return Err(io::Error::from_raw_os_error(7));
        }
        arguments.extend_from_slice(bytes);
        arguments.push(0);
    }
    let result = syscall4(
        abi::RUN,
        path.as_ptr().addr() as u64,
        path.len() as u64,
        arguments.as_ptr().addr() as u64,
        arguments.len() as u64,
    ) as i64;
    if result < 0 {
        Err(io::Error::from_raw_os_error(-result as i32))
    } else if result as u64 == abi::RUN_FAULT {
        Ok(None)
    } else {
        Ok(Some(result as i32))
    }
}
