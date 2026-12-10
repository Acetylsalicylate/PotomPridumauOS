//! PotomPridumauOS process extensions.
#![unstable(feature = "potompridumau_process", issue = "none")]

use crate::ffi::OsStr;
use crate::io;
use crate::path::Path;
use crate::sys::{abi::syscall4, process_abi as abi};

pub mod gui;

fn call(number: u64, a: u64, b: u64, c: u64, d: u64) -> io::Result<u64> {
    let result = syscall4(number, a, b, c, d) as i64;
    if result < 0 {
        Err(io::Error::from_raw_os_error(-result as i32))
    } else {
        Ok(result as u64)
    }
}

/// Run a boot filesystem ELF and wait for it to finish.
///
/// The child inherits the current directory and the terminal streams.
/// The result contains the exit code, or `None` if the child faulted.
pub fn run(path: &Path, args: &[impl AsRef<OsStr>]) -> io::Result<Option<i32>> {
    if pid().is_ok() {
        return Ok(match wait(spawn(path, args)?)? {
            ExitStatus::Exited(code) => Some(code),
            ExitStatus::Faulted => None,
        });
    }
    let status = launch(abi::RUN, path, args)?;
    Ok((status != abi::RUN_FAULT).then_some(status as i32))
}

/// Start a separate ELF in the current desktop session.
pub fn spawn(path: &Path, args: &[impl AsRef<OsStr>]) -> io::Result<u32> {
    launch(abi::SPAWN, path, args).map(|pid| pid as u32)
}

/// Start a child that owns the display and raw input until it exits.
pub fn spawn_foreground(path: &Path, args: &[impl AsRef<OsStr>]) -> io::Result<u32> {
    launch(abi::SPAWN_FOREGROUND, path, args).map(|pid| pid as u32)
}

fn launch(number: u64, path: &Path, args: &[impl AsRef<OsStr>]) -> io::Result<u64> {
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
    call(
        number,
        path.as_ptr().addr() as u64,
        path.len() as u64,
        arguments.as_ptr().addr() as u64,
        arguments.len() as u64,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitStatus {
    Exited(i32),
    Faulted,
}

/// Return the process ID of the calling desktop task.
pub fn pid() -> io::Result<u32> {
    call(abi::GETPID, 0, 0, 0, 0).map(|pid| pid as u32)
}

/// Return the parent process ID, if there is a live parent.
pub fn parent_pid() -> io::Result<Option<u32>> {
    let pid = call(abi::GETPPID, 0, 0, 0, 0)?;
    Ok((pid != 0).then_some(pid as u32))
}

/// Reap a child if it has exited.
pub fn try_wait(pid: u32) -> io::Result<Option<ExitStatus>> {
    wait_for(pid, false)
}

/// Terminate a child process. The caller can still wait for its exit status.
pub fn terminate(pid: u32) -> io::Result<()> {
    call(abi::TERMINATE, u64::from(pid), 0, 0, 0).map(drop)
}

/// The desktop's graphical terminal connection.
pub mod terminal {
    use super::{OsStr, Path, abi, call, io, launch};

    pub fn spawn(path: &Path, args: &[impl AsRef<OsStr>]) -> io::Result<u32> {
        launch(abi::TTY_SPAWN, path, args).map(|pid| pid as u32)
    }

    pub fn input(bytes: &[u8]) -> io::Result<usize> {
        call(
            abi::TTY_INPUT,
            bytes.as_ptr().addr() as u64,
            bytes.len().min(4096) as u64,
            0,
            0,
        )
        .map(|count| count as usize)
    }

    pub fn output(bytes: &mut [u8]) -> io::Result<usize> {
        call(
            abi::TTY_OUTPUT,
            bytes.as_mut_ptr().addr() as u64,
            bytes.len().min(4096) as u64,
            0,
            0,
        )
        .map(|count| count as usize)
    }
}

/// Block until a child has exited, then reap it.
pub fn wait(pid: u32) -> io::Result<ExitStatus> {
    loop {
        if let Some(status) = wait_for(pid, true)? {
            return Ok(status);
        }
    }
}

fn wait_for(pid: u32, blocking: bool) -> io::Result<Option<ExitStatus>> {
    Ok(
        match call(abi::WAIT, u64::from(pid), u64::from(blocking), 0, 0)? {
            abi::WAIT_PENDING => None,
            abi::RUN_FAULT => Some(ExitStatus::Faulted),
            code => Some(ExitStatus::Exited(code as i32)),
        },
    )
}

/// Datagram IPC among processes in the desktop session.
pub mod ipc {
    use super::{abi, call, io};

    pub const MAX_MESSAGE_BYTES: usize = abi::MAX_MESSAGE_BYTES;

    /// Queue a message for a process. A full mailbox returns WouldBlock.
    pub fn send(pid: u32, bytes: &[u8]) -> io::Result<()> {
        call(
            abi::IPC_SEND,
            u64::from(pid),
            bytes.as_ptr().addr() as u64,
            bytes.len() as u64,
            0,
        )?;
        Ok(())
    }

    /// Read a queued message and return its sender and byte count.
    pub fn try_receive(buffer: &mut [u8]) -> io::Result<Option<(u32, usize)>> {
        receive_into(buffer, false)
    }

    /// Block until a message is available, then return its sender and byte count.
    pub fn receive(buffer: &mut [u8]) -> io::Result<(u32, usize)> {
        loop {
            if let Some(message) = receive_into(buffer, true)? {
                return Ok(message);
            }
        }
    }

    fn receive_into(buffer: &mut [u8], blocking: bool) -> io::Result<Option<(u32, usize)>> {
        let mut sender = 0u32;
        let length = call(
            abi::IPC_RECEIVE,
            buffer.as_mut_ptr().addr() as u64,
            buffer.len().min(MAX_MESSAGE_BYTES) as u64,
            (&raw mut sender).addr() as u64,
            u64::from(blocking),
        )?;
        Ok((length != 0).then_some((sender, length as usize)))
    }
}
