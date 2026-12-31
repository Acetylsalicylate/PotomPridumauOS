//! Typed operations keep recovery independent of diagnostic wording.
use core::fmt;

#[derive(Clone, Copy, Debug)]
pub(in crate::usb) enum Operation {
    FirmwareHandoff,
    ControllerReady,
    ControllerHalt,
    ControllerReset,
    ControllerRun,
    PortReset,
    Command,
    ControlTransfer,
    BulkTransfer,
}

impl fmt::Display for Operation {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(match self {
            Self::FirmwareHandoff => "firmware handoff",
            Self::ControllerReady => "controller ready",
            Self::ControllerHalt => "controller halt",
            Self::ControllerReset => "controller reset",
            Self::ControllerRun => "controller run",
            Self::PortReset => "port reset",
            Self::Command => "command",
            Self::ControlTransfer => "control transfer",
            Self::BulkTransfer => "bulk transfer",
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub(in crate::usb) enum Error {
    Mmio,
    Capabilities,
    Dma,
    Allocation,
    Timeout(Operation),
    Host,
    Command(u32, u8),
    SlotCleanup(u8),
    Transfer(u8),
    Disconnected,
    Storage,
    Scsi,
    StorageRecovery,
    Speed,
    Descriptor,
}

impl fmt::Display for Error {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout(operation) => write!(output, "{} timed out", operation),
            Self::Command(kind, code) => write!(output, "command {} returned {}", kind, code),
            Self::SlotCleanup(code) => write!(output, "disabling a slot returned {}", code),
            Self::Transfer(code) => write!(output, "transfer returned {}", code),
            other => write!(output, "{:?}", other),
        }
    }
}
