//! xHCI controller lifecycle and shared device state.
use crate::debug::{self, Level};
use crate::mem;
use crate::pci::PciDevice;
use crate::timer;
use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{Ordering, fence};

mod audio;
mod capabilities;
mod control;
mod device;
mod dma;
mod error;
mod event;
mod port;
mod registers;
mod reports;
mod ring;
mod storage;

use capabilities::{Capabilities, Protocol};
use dma::Dma;
pub(super) use error::{Error, Operation};
use registers::{Msix, Registers};
use reports::HidPipe;
use ring::{Producer, Trb};
pub(super) use storage::BulkData;
use storage::StoragePipes;

const PAGE: usize = mem::FRAME_SIZE;
const RUN: u32 = 1;
const RESET: u32 = 1 << 1;
const INTERRUPT_ENABLE: u32 = 1 << 2;
const HALTED: u32 = 1;
const HOST_ERROR: u32 = (1 << 2) | (1 << 12);
const NOT_READY: u32 = 1 << 11;

const CONNECTED: u32 = 1;
const PORT_ENABLED: u32 = 1 << 1;
const PORT_POWER: u32 = 1 << 9;
const CONNECT_CHANGE: u32 = 1 << 17;

const RESET_ENDPOINT: u32 = 14;
const STOP_ENDPOINT: u32 = 15;
const SET_TR_DEQUEUE: u32 = 16;
const TRANSFER_EVENT: u32 = 32;
const SUCCESS: u8 = 1;
const SLOT_NOT_ENABLED: u8 = 11;
const SHORT_PACKET: u8 = 13;

const EVENT_TRBS: usize = PAGE / 16;
const EP0_OFFSET: usize = 2048;

fn deadline(milliseconds: u64) -> u64 {
    timer::ticks() + (milliseconds * u64::from(timer::DEFAULT_FREQUENCY_HZ)).div_ceil(1000) + 1
}

fn delay(milliseconds: u64) {
    let end = deadline(milliseconds);
    while timer::ticks() < end {
        timer::wait_for_io_interrupt();
    }
}

fn wait(
    milliseconds: u64,
    operation: Operation,
    mut ready: impl FnMut() -> bool,
) -> Result<(), Error> {
    let end = deadline(milliseconds);
    loop {
        if ready() {
            return Ok(());
        }
        if timer::ticks() >= end {
            return Err(Error::Timeout(operation));
        }
        timer::wait_for_io_interrupt();
    }
}

struct Device {
    slot: u8,
    memory: Dma,
    ep0: Producer,
    storage: Option<StoragePipes>,
    hid: Vec<HidPipe>,
    audio: Option<audio::Output>,
    retired: bool,
    generation: u64,
}

struct Port {
    protocol: Option<Protocol>,
    device: Option<Device>,
    attempted: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Endpoint {
    pub address: u8,
    pub packet: u16,
    pub burst: u8,
}

impl Endpoint {
    fn dci(self) -> u32 {
        (u32::from(self.address & 0xf) << 1) | u32::from(self.address >> 7)
    }
}

struct Pipe {
    endpoint: Endpoint,
    ring: Dma,
    producer: Producer,
}

impl Pipe {
    fn new(endpoint: Endpoint) -> Result<Self, Error> {
        Ok(Self {
            endpoint,
            ring: Dma::new(0)?,
            producer: Producer::new(),
        })
    }
}

pub(super) struct Controller {
    pci: PciDevice,
    regs: Registers,
    caps: Capabilities,
    msix: Option<Msix>,
    pending_device: Option<Device>,
    event_dequeue_dirty: bool,
    ports_changed: bool,
    failed: bool,
    dcbaa: Dma,
    commands: Dma,
    events: Dma,
    erst: Dma,
    input: Dma,
    buffer: Dma,
    scratch_array: Option<Dma>,
    _scratchpads: Vec<Dma>,
    command_ring: Producer,
    event_index: usize,
    event_cycle: bool,
    next_generation: u64,
    next_tag: u32,
}

impl Controller {
    pub(super) fn new(pci: PciDevice) -> Result<Self, Error> {
        let regs = Registers::new(pci)?;
        let old_command = pci.update_command(0, 2);
        let caps = match Capabilities::read(&regs) {
            Ok(caps) => caps,
            Err(error) => {
                pci.update_command(u16::MAX, old_command);
                return Err(error);
            }
        };

        let op = caps.operational;
        wait(1000, Operation::ControllerReady, || {
            regs.read(op + 4) & NOT_READY == 0
        })?;
        regs.write(op, 0);
        wait(1000, Operation::ControllerHalt, || {
            regs.read(op + 4) & HALTED != 0
        })?;
        pci.update_command(4, 1 << 10);
        regs.write(op, RESET);
        wait(1000, Operation::ControllerReset, || {
            regs.read(op) & RESET == 0 && regs.read(op + 4) & NOT_READY == 0
        })?;
        if regs.read(op + 8) & 1 == 0 {
            return Err(Error::Capabilities);
        }

        let mut scratchpads = Vec::new();
        let scratch_array = if caps.scratchpads == 0 {
            None
        } else {
            let array = Dma::new(u8::from(caps.scratchpads > PAGE / 8))?;
            scratchpads
                .try_reserve_exact(caps.scratchpads)
                .map_err(|_| Error::Allocation)?;
            for index in 0..caps.scratchpads {
                let page = Dma::new(0)?;
                array.write64(index * 8, page.physical());
                scratchpads.push(page);
            }
            Some(array)
        };
        let mut controller = Self {
            pci,
            regs,
            caps,
            msix: None,
            pending_device: None,
            event_dequeue_dirty: false,
            ports_changed: false,
            failed: false,
            dcbaa: Dma::new(0)?,
            commands: Dma::new(0)?,
            events: Dma::new(0)?,
            erst: Dma::new(0)?,
            input: Dma::new(0)?,
            buffer: Dma::new(0)?,
            scratch_array,
            _scratchpads: scratchpads,
            command_ring: Producer::new(),
            event_index: 0,
            event_cycle: true,
            next_generation: 0,
            next_tag: 0,
        };
        controller.msix = Msix::enable(pci);
        match controller.start() {
            Ok(()) => Ok(controller),
            Err(error) => {
                controller.shutdown();
                Err(error)
            }
        }
    }

    fn start(&self) -> Result<(), Error> {
        let op = self.caps.operational;
        let ir = self.caps.interrupter;
        if let Some(array) = &self.scratch_array {
            self.dcbaa.write64(0, array.physical());
        }
        self.erst.write64(0, self.events.physical());
        self.erst.write32(8, EVENT_TRBS as u32);
        fence(Ordering::Release);
        self.pci.update_command(0, 4);
        self.regs.write(op + 0x38, u32::from(self.caps.slots));
        self.regs.write64(op + 0x30, self.dcbaa.physical());
        self.regs.write64(op + 0x18, self.commands.physical() | 1);
        let interrupt_enable = if self.has_msix() { 1 << 1 } else { 0 };
        self.regs.write(ir, 1 | interrupt_enable);
        self.regs.write(ir + 8, 1);
        self.regs.write64(ir + 0x18, self.events.physical());
        self.regs.write64(ir + 0x10, self.erst.physical());
        let interrupt_enable = if self.has_msix() { INTERRUPT_ENABLE } else { 0 };
        self.regs.write(op, RUN | interrupt_enable);
        wait(1000, Operation::ControllerRun, || {
            self.regs.read(op + 4) & HALTED == 0
        })?;
        if self.regs.read(op + 4) & HOST_ERROR != 0 {
            return Err(Error::Host);
        }
        let mut powered_on = false;
        for (index, port) in self.caps.ports.iter().enumerate() {
            if port.protocol.is_some() && self.port_status(index) & PORT_POWER == 0 {
                self.write_port(index, PORT_POWER);
                powered_on = true;
            }
        }
        if powered_on {
            timer::wait_until_ticks(deadline(20));
        }
        self.log(
            Level::Info,
            format_args!(
                "ready, {} root ports ({})",
                self.caps.ports.len(),
                if self.has_msix() { "MSI-X" } else { "polling" }
            ),
        );
        Ok(())
    }

    pub(super) fn needs_service(&self, signaled: bool, polling: bool) -> bool {
        if self.has_msix() {
            signaled || polling || self.ports_changed || self.failed
        } else {
            polling
        }
    }

    fn has_msix(&self) -> bool {
        self.msix.is_some()
    }

    // A syscall can stop hardware, but releasing DMA and page tables must
    // wait until the BSP returns to its kernel address space.
    pub(super) fn quarantine(&mut self) {
        self.failed = true;
        self.regs.write(self.caps.operational, 0);
        drop(self.msix.take());
        self.pci.update_command(4, 1 << 10);
    }

    pub(super) fn shutdown(mut self) {
        for device in self
            .caps
            .ports
            .iter_mut()
            .filter_map(|port| port.device.as_mut())
        {
            device.release_input();
        }
        let op = self.caps.operational;
        self.regs.write(op, 0);
        drop(self.msix.take());
        let halted = wait(1000, Operation::ControllerHalt, || {
            self.regs.read(op + 4) & HALTED != 0
        });
        self.pci.update_command(4, 1 << 10);
        if halted.is_err() {
            // A failed halt may leave DMA in flight. Keep its backing memory.
            self.log(
                Level::Warn,
                format_args!("halt failed, retaining DMA pages"),
            );
            core::mem::forget(self);
        }
    }

    pub(super) fn log(&self, level: Level, message: fmt::Arguments<'_>) {
        debug::log(
            level,
            format_args!(
                "xHCI {:02x}:{:02x}.{}: {}",
                self.pci.bus, self.pci.slot, self.pci.func, message
            ),
        );
    }

    pub(super) fn active_devices(&self) -> usize {
        self.caps
            .ports
            .iter()
            .filter(|port| port.device.as_ref().is_some_and(|dev| !dev.retired))
            .count()
    }

    pub(super) fn identity(&self) -> (u8, u8, u8) {
        (self.pci.bus, self.pci.slot, self.pci.func)
    }
}
