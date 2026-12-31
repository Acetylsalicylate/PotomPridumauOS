use crate::errno::Errno;
use crate::{ata, usb};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Error {
    NoDevice,
    Io,
    Invalid,
}

impl From<ata::Error> for Error {
    fn from(value: ata::Error) -> Self {
        match value {
            ata::Error::NoDevice => Self::NoDevice,
            ata::Error::Io => Self::Io,
            ata::Error::Invalid => Self::Invalid,
        }
    }
}

pub(crate) enum Disk {
    Ide(ata::Disk),
    Usb(usb::Disk),
}

impl Disk {
    // Размер логического сектора зависит от носителя. Смещения в read и write
    // задаются в байтах, даже когда USB-накопитель использует крупные сектора.
    pub(crate) fn sector_size(&self) -> usize {
        match self {
            Self::Ide(_) => ata::SECTOR,
            Self::Usb(disk) => disk.sector_size(),
        }
    }

    pub(crate) fn length(&self) -> u64 {
        match self {
            Self::Ide(disk) => disk.length(),
            Self::Usb(disk) => disk.length(),
        }
    }

    pub(crate) fn read(&mut self, offset: u64, bytes: &mut [u8]) -> Result<usize, Error> {
        match self {
            Self::Ide(disk) => Ok(disk.read(offset, bytes)?),
            Self::Usb(disk) => disk.read(offset, bytes),
        }
    }

    pub(crate) fn write(&mut self, offset: u64, bytes: &[u8]) -> Result<usize, Error> {
        match self {
            Self::Ide(disk) => Ok(disk.write(offset, bytes)?),
            Self::Usb(disk) => disk.write(offset, bytes),
        }
    }

    /// Передаёт накопителю изменения из буфера драйвера. Для сброса
    /// внутреннего кеша самого устройства вызывающий код использует sync.
    pub(crate) fn commit(&mut self) -> Result<(), Error> {
        match self {
            Self::Ide(disk) => Ok(disk.commit()?),
            Self::Usb(disk) => disk.commit(),
        }
    }

    pub(crate) fn sync(&mut self) -> Result<(), Error> {
        match self {
            Self::Ide(disk) => Ok(disk.sync()?),
            Self::Usb(disk) => disk.sync(),
        }
    }
}

impl From<Error> for Errno {
    fn from(error: Error) -> Self {
        match error {
            Error::NoDevice => Errno::ENODEV,
            Error::Io => Errno::EIO,
            Error::Invalid => Errno::EINVAL,
        }
    }
}
