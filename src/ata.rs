//! QEMU PC primary IDE disk. PIO transfers use 512-byte logical sectors.
use crate::io::{inb, inw, outb, outw};

pub(crate) const SECTOR: usize = 512;
const BASE: u16 = 0x1f0;
const CONTROL: u16 = 0x3f6;
const DRIVE: u16 = BASE + 6;
const STATUS: u16 = BASE + 7;
const BUSY: u8 = 0x80;
const DATA_READY: u8 = 0x08;
const FAILED: u8 = 0x21;
const LBA28_LIMIT: u32 = 1 << 28;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Error {
    NoDevice,
    Io,
    Invalid,
}

pub(crate) struct Disk {
    sectors: u32,
    cached: Option<u32>,
    block: [u8; SECTOR],
    dirty: bool,
}

impl Disk {
    pub(crate) fn probe() -> Result<Self, Error> {
        unsafe {
            outb(CONTROL, 2); // Poll with the device IRQ disabled.
            outb(DRIVE, 0xa0);
        }
        settle();
        if matches!(unsafe { inb(STATUS) }, 0 | 0xff) {
            return Err(Error::NoDevice);
        }
        wait(0)?;
        unsafe {
            for register in BASE + 2..=BASE + 5 {
                outb(register, 0);
            }
            outb(STATUS, 0xec); // IDENTIFY DEVICE.
        }
        settle();
        if matches!(unsafe { inb(STATUS) }, 0 | 0xff) {
            return Err(Error::NoDevice);
        }
        wait(DATA_READY)?;
        let mut words = [0; 256];
        for word in &mut words {
            *word = unsafe { inw(BASE) };
        }
        wait(0)?;
        let sectors = (u32::from(words[60]) | (u32::from(words[61]) << 16)).min(LBA28_LIMIT);
        // This driver only programs LBA28 and transfers 256 words per sector.
        let extended_words = words[106] & 0xd000 == 0x5000;
        let logical_words = u32::from(words[117]) | (u32::from(words[118]) << 16);
        if words[49] & (1 << 9) == 0 || sectors == 0 || extended_words && logical_words != 256 {
            return Err(Error::NoDevice);
        }
        Ok(Self {
            sectors,
            cached: None,
            block: [0; SECTOR],
            dirty: false,
        })
    }

    pub(crate) fn length(&self) -> u64 {
        u64::from(self.sectors) * SECTOR as u64
    }

    fn select(&mut self, offset: u64) -> Result<usize, Error> {
        let sector = offset / SECTOR as u64;
        if sector >= u64::from(self.sectors) {
            return Err(Error::Invalid);
        }
        let sector = sector as u32;
        if self.cached != Some(sector) {
            self.commit()?;
            self.cached = None;
            command(sector, 0x20)?;
            for pair in self.block.chunks_exact_mut(2) {
                pair.copy_from_slice(&unsafe { inw(BASE) }.to_le_bytes());
            }
            settle();
            wait(0)?;
            self.cached = Some(sector);
        }
        Ok((offset % SECTOR as u64) as usize)
    }

    pub(crate) fn read(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, Error> {
        if offset == self.length() || buffer.is_empty() {
            return Ok(0);
        }
        let start = self.select(offset)?;
        let count = buffer.len().min(SECTOR - start);
        buffer[..count].copy_from_slice(&self.block[start..start + count]);
        Ok(count)
    }

    pub(crate) fn write(&mut self, offset: u64, buffer: &[u8]) -> Result<usize, Error> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let start = self.select(offset)?;
        let count = buffer.len().min(SECTOR - start);
        self.block[start..start + count].copy_from_slice(&buffer[..count]);
        self.dirty = true;
        Ok(count)
    }

    pub(crate) fn commit(&mut self) -> Result<(), Error> {
        if self.dirty {
            command(self.cached.expect("dirty ATA cache owns a sector"), 0x30)?;
            for pair in self.block.as_chunks::<2>().0 {
                unsafe { outw(BASE, u16::from_le_bytes(*pair)) };
            }
            settle();
            wait(0)?;
            self.dirty = false;
        }
        Ok(())
    }

    pub(crate) fn sync(&mut self) -> Result<(), Error> {
        self.commit()?;
        wait(0)?;
        unsafe { outb(STATUS, 0xe7) }; // FLUSH CACHE.
        settle();
        wait(0)
    }
}

fn command(lba: u32, opcode: u8) -> Result<(), Error> {
    wait(0)?;
    unsafe { outb(DRIVE, 0xe0 | ((lba >> 24) as u8 & 0x0f)) };
    settle();
    unsafe {
        outb(BASE + 2, 1);
        outb(BASE + 3, lba as u8);
        outb(BASE + 4, (lba >> 8) as u8);
        outb(BASE + 5, (lba >> 16) as u8);
        outb(STATUS, opcode);
    }
    settle();
    wait(DATA_READY)
}

fn settle() {
    for _ in 0..4 {
        unsafe { inb(CONTROL) };
    }
}

fn wait(data: u8) -> Result<(), Error> {
    for _ in 0..200_000 {
        let status = unsafe { inb(CONTROL) };
        if status == 0xff {
            return Err(Error::NoDevice);
        }
        if status & BUSY == 0 {
            if status & FAILED != 0 {
                return Err(Error::Io);
            }
            if status & DATA_READY == data {
                return Ok(());
            }
        }
        core::hint::spin_loop();
    }
    Err(Error::Io)
}
