//! QEMU PC primary IDE disk. PIO transfers use 512-byte logical sectors.
use crate::io::{inb, inw, outb};
use alloc::vec::Vec;
use core::arch::asm;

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

// Repeated FAT directory lookups read the same metadata sectors.
// Keep recently visited sectors across requests on this device only.
#[derive(Clone)]
struct Line {
    sector: u32,
    data: [u8; SECTOR],
}

pub(crate) struct Disk {
    reads: Vec<Line>,
    drive: u8,
    sectors: u32,
    multiple: u8,
    cached: Option<u32>,
    block: [u8; SECTOR],
    dirty: bool,
}

impl Disk {
    pub(crate) fn probe(slave: bool) -> Result<Self, Error> {
        let drive = if slave { 0x10 } else { 0 };
        unsafe {
            outb(CONTROL, 2); // Poll with the device IRQ disabled.
            outb(DRIVE, 0xa0 | drive);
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
        // IDENTIFY word 59 reports the *currently enabled* block size.
        // Do not change the device's mode. Fall back to plain SECTORS
        // commands unless a full block fits in one DRQ transfer.
        let active = words[59] as u8;
        let multiple =
            if words[59] & 0x100 != 0 && active.is_power_of_two() && active <= words[47] as u8 {
                active.min(16)
            } else {
                1
            };
        let mut reads = Vec::new();
        if reads.try_reserve_exact(64).is_ok() {
            reads.resize(
                64,
                Line {
                    sector: u32::MAX,
                    data: [0; SECTOR],
                },
            );
        }
        Ok(Self {
            reads,
            drive,
            sectors,
            multiple,
            cached: None,
            block: [0; SECTOR],
            dirty: false,
        })
    }

    pub(crate) fn length(&self) -> u64 {
        u64::from(self.sectors) * SECTOR as u64
    }

    fn select(&mut self, offset: u64, overwrite_sector: bool) -> Result<usize, Error> {
        let sector = offset / SECTOR as u64;
        if sector >= u64::from(self.sectors) {
            return Err(Error::Invalid);
        }
        let sector = sector as u32;
        if self.cached != Some(sector) {
            self.commit()?;
            if overwrite_sector {
                // The caller replaces every byte before any read or commit.
                self.cached = Some(sector);
                return Ok(0);
            }
            self.cached = None;
            let index = sector as usize % self.reads.len().max(1);
            if let Some(line) = self.reads.get(index).filter(|line| line.sector == sector) {
                self.block = line.data;
            } else {
                self.fill(sector)?;
            }
            self.cached = Some(sector);
        }
        Ok((offset % SECTOR as u64) as usize)
    }

    fn fill(&mut self, sector: u32) -> Result<(), Error> {
        // FAT may ask for a single sector at a time even when the caller
        // is loading consecutive pages of a large executable.
        let sequential = sector != 0
            && !self.reads.is_empty()
            && self.reads[(sector - 1) as usize % self.reads.len()].sector == sector - 1;
        let count = if sequential {
            u32::from(self.multiple).min(self.sectors - sector) as u8
        } else {
            1
        };
        command(
            self.drive,
            sector,
            count,
            if count > 1 { 0xc4 } else { 0x20 },
        )?;
        for i in 0..count {
            let lba = sector + u32::from(i);
            let index = lba as usize % self.reads.len().max(1);
            let line = self.reads.get_mut(index);
            let data = match line {
                Some(line) => {
                    line.sector = lba;
                    &mut line.data
                }
                None => &mut self.block,
            };
            // SAFETY: the entire request fits the current DRQ block. Each
            // iteration consumes 256 words into one complete sector.
            unsafe {
                asm!(
                    "rep insw",
                    in("dx") BASE,
                    inout("rdi") data.as_mut_ptr() => _,
                    inout("rcx") SECTOR / 2 => _,
                    options(nostack, preserves_flags),
                );
            }
        }
        settle();
        if let Err(error) = wait(0) {
            for line in &mut self.reads {
                line.sector = u32::MAX;
            }
            return Err(error);
        }
        if !self.reads.is_empty() {
            self.block = self.reads[sector as usize % self.reads.len()].data;
        }
        Ok(())
    }

    pub(crate) fn read(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, Error> {
        if offset == self.length() || buffer.is_empty() {
            return Ok(0);
        }
        let start = self.select(offset, false)?;
        let count = buffer.len().min(SECTOR - start);
        buffer[..count].copy_from_slice(&self.block[start..start + count]);
        Ok(count)
    }

    pub(crate) fn write(&mut self, offset: u64, buffer: &[u8]) -> Result<usize, Error> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let whole = offset % SECTOR as u64 == 0 && buffer.len() >= SECTOR;
        if whole && self.multiple > 1 && buffer.len() >= SECTOR * 2 && offset < self.length() {
            let sector = (offset / SECTOR as u64) as u32;
            let count = (buffer.len() / SECTOR)
                .min(self.multiple as usize)
                .min((self.sectors - sector) as usize);
            self.commit()?;
            self.cached = None;
            for i in 0..count {
                let index = (sector as usize + i) % self.reads.len().max(1);
                if let Some(line) = self.reads.get_mut(index) {
                    line.sector = u32::MAX;
                }
            }
            write_sectors(self.drive, sector, &buffer[..count * SECTOR])?;
            return Ok(count * SECTOR);
        }
        let start = self.select(offset, whole)?;
        let count = buffer.len().min(SECTOR - start);
        self.block[start..start + count].copy_from_slice(&buffer[..count]);
        self.dirty = true;
        Ok(count)
    }

    pub(crate) fn commit(&mut self) -> Result<(), Error> {
        if self.dirty {
            write_sectors(
                self.drive,
                self.cached.expect("dirty ATA cache owns a sector"),
                &self.block,
            )?;
            let sector = self.cached.unwrap();
            let index = sector as usize % self.reads.len().max(1);
            if let Some(line) = self.reads.get_mut(index) {
                *line = Line {
                    sector,
                    data: self.block,
                };
            }
            self.dirty = false;
        }
        Ok(())
    }

    pub(crate) fn sync(&mut self) -> Result<(), Error> {
        self.commit()?;
        unsafe { outb(DRIVE, 0xe0 | self.drive) };
        settle();
        wait(0)?;
        unsafe { outb(STATUS, 0xe7) }; // FLUSH CACHE.
        settle();
        wait(0)
    }
}

fn write_sectors(drive: u8, sector: u32, data: &[u8]) -> Result<(), Error> {
    let count = (data.len() / SECTOR) as u8;
    command(drive, sector, count, if count > 1 { 0xc5 } else { 0x30 })?;
    // SAFETY: select and write bound the request to one DRQ block.
    unsafe {
        asm!(
            "rep outsw",
            in("dx") BASE,
            inout("rsi") data.as_ptr() => _,
            inout("rcx") data.len() / 2 => _,
            options(nostack, preserves_flags),
        );
    }
    settle();
    wait(0)
}

fn command(drive: u8, lba: u32, count: u8, opcode: u8) -> Result<(), Error> {
    unsafe { outb(DRIVE, 0xe0 | drive | ((lba >> 24) as u8 & 0x0f)) };
    settle();
    wait(0)?;
    unsafe {
        outb(BASE + 2, count);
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
