use core::fmt::{self, Write};

use crate::serial::{self, SerialWriter};

#[derive(Clone, Copy)]
pub enum Level {
    Info,
    Warn,
    Error,
    Panic,
    Exception,
}

impl Level {
    const fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
            Self::Panic => "PANIC",
            Self::Exception => "EXCEPTION",
        }
    }
}

pub fn initialize() {
    serial::initialize();
    log(Level::Info, format_args!("serial debug output ready"));
}

pub fn log(level: Level, arguments: fmt::Arguments<'_>) {
    let mut serial = SerialWriter;
    let _ = writeln!(serial, "[{}] {}", level.label(), arguments);
}
