use alloc::vec::Vec;
use core::fmt;
use core::ptr;
use core::sync::atomic::{Ordering, fence};

use crate::debug::{self, Level};
use crate::mem::{self, FrameBlock};
use crate::pci::{PciDevice, pci_read_u32};
use crate::smp;
use crate::timer;
use crate::vm::{self, PageFlags};

use super::hid;

mod audio;

const PAGE: usize = mem::FRAME_SIZE;
const MMIO_BASE: u64 = 0xffff_a000_0000_0000;
const MSIX_BASE: u64 = 0xffff_a100_0000_0000;
const MMIO_WINDOW: usize = 1024 * 1024;
const DMA_BASE: u64 = 0xffff_b000_0000_0000;
const IDENTITY_LIMIT: u64 = 1 << 30;

const RUN: u32 = 1;
const RESET: u32 = 1 << 1;
const INTERRUPT_ENABLE: u32 = 1 << 2;
const EVENT_INTERRUPT: u32 = 1 << 3;
const EVENT_HANDLER_BUSY: u64 = 1 << 3;
const HALTED: u32 = 1;
const HOST_ERROR: u32 = (1 << 2) | (1 << 12);
const NOT_READY: u32 = 1 << 11;

const CONNECTED: u32 = 1;
const PORT_ENABLED: u32 = 1 << 1;
const PORT_RESET: u32 = 1 << 4;
const PORT_POWER: u32 = 1 << 9;
const CONNECT_CHANGE: u32 = 1 << 17;
const RESET_CHANGE: u32 = 1 << 21;
const WARM_RESET_CHANGE: u32 = 1 << 19;
const WARM_RESET: u32 = 1 << 31;
const PORT_CHANGE_BITS: u32 = 0x00fe_0000;
// Preserve the RW fields when changing PORTSC. PED and the change bits are W1C.
const PORT_RW_BITS: u32 = (0xf << 5) | PORT_POWER | (3 << 14) | (7 << 25);

const ENABLE_SLOT: u32 = 9;
const DISABLE_SLOT: u32 = 10;
const ADDRESS_DEVICE: u32 = 11;
const CONFIGURE_ENDPOINT: u32 = 12;
const EVALUATE_CONTEXT: u32 = 13;
const RESET_ENDPOINT: u32 = 14;
const STOP_ENDPOINT: u32 = 15;
const SET_TR_DEQUEUE: u32 = 16;
const TRANSFER_EVENT: u32 = 32;
const COMMAND_EVENT: u32 = 33;
const PORT_EVENT: u32 = 34;
const HOST_EVENT: u32 = 37;
const SUCCESS: u8 = 1;
const SLOT_NOT_ENABLED: u8 = 11;
const SHORT_PACKET: u8 = 13;

const COMMAND_TRBS: usize = PAGE / 16;
const EVENT_TRBS: usize = PAGE / 16;
const EP0_OFFSET: usize = 2048;
const EP0_TRBS: usize = 128;
const DEVICE_DESCRIPTOR_SIZE: usize = 18;

#[derive(Clone, Copy, Debug)]
pub(super) enum Error {
    Mmio,
    Capabilities,
    Dma,
    Allocation,
    Timeout(&'static str),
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
            Self::Transfer(code) => write!(output, "EP0 transfer returned {}", code),
            other => write!(output, "{:?}", other),
        }
    }
}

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
    name: &'static str,
    mut ready: impl FnMut() -> bool,
) -> Result<(), Error> {
    let end = deadline(milliseconds);
    loop {
        if ready() {
            return Ok(());
        }
        if timer::ticks() >= end {
            return Err(Error::Timeout(name));
        }
        timer::wait_for_io_interrupt();
    }
}

struct Registers {
    address: u64,
    mapped: usize,
    limit: usize,
}

impl Registers {
    fn new(device: PciDevice) -> Result<Self, Error> {
        let (physical, size) = device.memory_bar(0).ok_or(Error::Mmio)?;
        let size = size.min(MMIO_WINDOW as u64) as usize;
        if size < PAGE {
            return Err(Error::Mmio);
        }
        Self::map(Self::location(device, MMIO_BASE), physical, size)
    }

    fn location(device: PciDevice, base: u64) -> u64 {
        let index =
            (u64::from(device.bus) << 8) | (u64::from(device.slot) << 3) | u64::from(device.func);
        base + index * MMIO_WINDOW as u64
    }

    fn map(address: u64, physical: u64, length: usize) -> Result<Self, Error> {
        if physical % PAGE as u64 != 0 {
            return Err(Error::Mmio);
        }
        let mut registers = Self {
            address,
            mapped: 0,
            limit: length,
        };
        while registers.mapped < registers.limit {
            let offset = registers.mapped as u64;
            vm::map_mmio_page(registers.address + offset, physical + offset)
                .map_err(|_| Error::Mmio)?;
            registers.mapped += PAGE;
        }
        Ok(registers)
    }

    fn contains(&self, offset: usize, bytes: usize) -> bool {
        offset <= self.limit && bytes <= self.limit - offset
    }

    fn read(&self, offset: usize) -> u32 {
        unsafe { ptr::read_volatile((self.address as usize + offset) as *const u32) }
    }

    fn write(&self, offset: usize, value: u32) {
        unsafe { ptr::write_volatile((self.address as usize + offset) as *mut u32, value) };
    }

    fn write64(&self, offset: usize, value: u64) {
        self.write(offset, value as u32);
        self.write(offset + 4, (value >> 32) as u32);
    }
}

impl Drop for Registers {
    fn drop(&mut self) {
        for offset in (0..self.mapped).step_by(PAGE) {
            let _ = vm::unmap_page(self.address + offset as u64);
        }
    }
}

const MSIX_ENABLE: u16 = 1 << 15;
const MSIX_FUNCTION_MASK: u16 = 1 << 14;

struct Msix {
    pci: PciDevice,
    capability: u8,
}

impl Msix {
    fn enable(pci: PciDevice) -> Option<Self> {
        let message = smp::local_msi_address()?;
        let capability = pci.capability(0x11)?;
        if capability > 0xf4 {
            return None;
        }
        let read = |offset| pci_read_u32(pci.bus, pci.slot, pci.func, offset);
        let entries = ((read(capability) >> 16) & 0x7ff) as usize + 1;
        let table = read(capability + 4);
        let offset = u64::from(table & !7);
        let (bar, bar_size) = pci.memory_bar((table & 7) as u8)?;
        let end = offset + (entries * 16) as u64;
        if end > bar_size {
            return None;
        }
        let physical = bar.checked_add(offset)?;
        let in_page = (physical % PAGE as u64) as usize;
        let table = Registers::map(
            Registers::location(pci, MSIX_BASE),
            physical - in_page as u64,
            in_page + entries * 16,
        )
        .ok()?;

        pci.update_capability_control(capability, 0, MSIX_FUNCTION_MASK);
        if let Some(msi) = pci.capability(0x05) {
            pci.update_capability_control(msi, 1, 0);
        }
        // Only interrupter zero is used. Mask stale entries left by firmware.
        for entry in 0..entries {
            table.write(in_page + entry * 16 + 12, 1);
        }
        table.write(in_page, message);
        table.write(in_page + 4, 0);
        table.write(in_page + 8, u32::from(super::IRQ_VECTOR));
        table.write(in_page + 12, 0);
        let _ = table.read(in_page + 12); // Flush posted writes before unmasking.
        pci.update_capability_control(capability, MSIX_FUNCTION_MASK, MSIX_ENABLE);
        Some(Self { pci, capability })
    }
}

impl Drop for Msix {
    fn drop(&mut self) {
        self.pci
            .update_capability_control(self.capability, MSIX_ENABLE, MSIX_FUNCTION_MASK);
    }
}

struct Dma {
    block: Option<FrameBlock>,
    address: u64,
    mapped: usize,
}

impl Dma {
    fn new(order: u8) -> Result<Self, Error> {
        let block = mem::allocate_block(order).map_err(|_| Error::Dma)?;
        let physical = block.start_address();
        let size = block.frame_count() * PAGE;
        let mut dma = Self {
            block: Some(block),
            address: physical,
            mapped: 0,
        };
        if physical + size as u64 > IDENTITY_LIMIT {
            dma.address += DMA_BASE;
            while dma.mapped < size {
                let offset = dma.mapped as u64;
                vm::map_page(
                    dma.address + offset,
                    physical + offset,
                    PageFlags::KERNEL_READ_WRITE,
                )
                .map_err(|_| Error::Dma)?;
                dma.mapped += PAGE;
            }
        }
        dma.clear();
        Ok(dma)
    }

    fn physical(&self) -> u64 {
        self.block.as_ref().unwrap().start_address()
    }

    fn clear(&self) {
        for offset in (0..self.block.as_ref().unwrap().frame_count() * PAGE).step_by(8) {
            self.write64(offset, 0);
        }
    }

    fn read32(&self, offset: usize) -> u32 {
        unsafe { ptr::read_volatile((self.address as usize + offset) as *const u32) }
    }

    fn write32(&self, offset: usize, value: u32) {
        unsafe { ptr::write_volatile((self.address as usize + offset) as *mut u32, value) };
    }

    fn write64(&self, offset: usize, value: u64) {
        unsafe { ptr::write_volatile((self.address as usize + offset) as *mut u64, value) };
    }
}

impl Drop for Dma {
    fn drop(&mut self) {
        for offset in (0..self.mapped).step_by(PAGE) {
            let _ = vm::unmap_page(self.address + offset as u64);
        }
        if let Some(block) = self.block.take() {
            let _ = mem::free_block(block);
        }
    }
}

#[derive(Clone, Copy)]
struct Trb {
    parameter: u64,
    status: u32,
    control: u32,
}

impl Trb {
    fn new(kind: u32, parameter: u64, status: u32, flags: u32) -> Self {
        Self {
            parameter,
            status,
            control: (kind << 10) | flags,
        }
    }

    fn kind(self) -> u32 {
        (self.control >> 10) & 0x3f
    }

    fn completion(self) -> u8 {
        (self.status >> 24) as u8
    }

    fn slot(self) -> u8 {
        (self.control >> 24) as u8
    }
}

struct Producer {
    index: usize,
    cycle: bool,
}

impl Producer {
    fn new() -> Self {
        Self {
            index: 0,
            cycle: true,
        }
    }

    // Only one request is in flight per ring. Publish the first TRB last, so
    // the controller never encounters a partially written control transfer.
    fn submit<const N: usize>(
        &mut self,
        dma: &Dma,
        base: usize,
        count: usize,
        trbs: [Trb; N],
    ) -> [u64; N] {
        let start = base + self.index * 16;
        let first_cycle = self.cycle;
        let mut addresses = [0; N];
        for (number, trb) in trbs.into_iter().enumerate() {
            let offset = base + self.index * 16;
            addresses[number] = dma.physical() + offset as u64;
            Self::write(dma, offset, trb, self.cycle ^ (number == 0));
            self.index += 1;
            if self.index == count - 1 {
                let link = Trb::new(6, dma.physical() + base as u64, 0, 1 << 1);
                Self::write(dma, base + self.index * 16, link, self.cycle);
                self.index = 0;
                self.cycle = !self.cycle;
            }
        }
        fence(Ordering::Release);
        dma.write32(start + 12, trbs[0].control | u32::from(first_cycle));
        addresses
    }

    fn write(dma: &Dma, offset: usize, trb: Trb, cycle: bool) {
        dma.write64(offset, trb.parameter);
        dma.write32(offset + 8, trb.status);
        dma.write32(offset + 12, trb.control | u32::from(cycle));
    }
}

#[derive(Clone, Copy)]
struct Protocol {
    major: u8,
    minor: u8,
    slot_type: u32,
    packet_sizes: [u16; 16],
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

struct Capabilities {
    operational: usize,
    interrupter: usize,
    doorbells: usize,
    slots: u8,
    context_size: usize,
    scratchpads: usize,
    ports: Vec<Port>,
}

impl Capabilities {
    fn read(regs: &Registers) -> Result<Self, Error> {
        let version = regs.read(0);
        let operational = (version & 0xff) as usize;
        let params = regs.read(4);
        let slots = params as u8;
        let port_count = (params >> 24) as usize;
        let doorbells = (regs.read(0x14) & !3) as usize;
        let runtime = (regs.read(0x18) & !0x1f) as usize;
        if version >> 16 < 0x0100
            || operational < 0x20
            || operational % 4 != 0
            || slots == 0
            || port_count == 0
            || (params >> 8) & 0x7ff == 0
            || doorbells < 0x20
            || runtime < 0x20
            || !regs.contains(operational, 0x400 + 16 * port_count)
            || !regs.contains(doorbells, 4 * (usize::from(slots) + 1))
            || !regs.contains(runtime, 0x40)
        {
            return Err(Error::Capabilities);
        }
        let hcc = regs.read(0x10);
        let mut ports = Vec::new();
        ports
            .try_reserve_exact(port_count)
            .map_err(|_| Error::Allocation)?;
        ports.resize_with(port_count, || Port {
            protocol: None,
            device: None,
            attempted: false,
        });
        if hcc >> 16 == 0 {
            return Err(Error::Capabilities);
        }
        let mut offset = (hcc >> 16) as usize * 4;
        loop {
            if offset < 0x20 || !regs.contains(offset, 4) {
                return Err(Error::Capabilities);
            }
            let header = regs.read(offset);
            let next = ((header >> 8) & 0xff) as usize * 4;
            match header as u8 {
                1 => {
                    if !regs.contains(offset, 8) {
                        return Err(Error::Capabilities);
                    }
                    // The xHCI firmware ownership semaphore also exists on
                    // current PCI controllers. Stop its SMI sources at handoff.
                    regs.write(offset, header | (1 << 24));
                    wait(1000, "firmware handoff", || {
                        regs.read(offset) & (1 << 16) == 0
                    })?;
                    let control = regs.read(offset + 4);
                    const PRESERVE: u32 = (7 << 1) | (0xff << 5) | (7 << 17);
                    regs.write(offset + 4, (control & PRESERVE) | (7 << 29));
                }
                2 => Self::protocol(regs, offset, header, next, &mut ports)?,
                _ => {}
            }
            if next == 0 {
                break;
            }
            offset += next;
        }
        let scratch = regs.read(8);
        Ok(Self {
            operational,
            interrupter: runtime + 0x20,
            doorbells,
            slots,
            context_size: if hcc & (1 << 2) == 0 { 32 } else { 64 },
            scratchpads: (((scratch >> 27) & 0x1f) | (((scratch >> 21) & 0x1f) << 5)) as usize,
            ports,
        })
    }

    fn protocol(
        regs: &Registers,
        offset: usize,
        header: u32,
        next: usize,
        ports: &mut [Port],
    ) -> Result<(), Error> {
        let major = (header >> 24) as u8;
        if !matches!(major, 2 | 3) {
            return Ok(());
        }
        if !regs.contains(offset, 16) {
            return Err(Error::Capabilities);
        }
        if regs.read(offset + 4) != u32::from_le_bytes(*b"USB ") {
            return Ok(());
        }
        let info = regs.read(offset + 8);
        let start = (info & 0xff) as usize;
        let count = ((info >> 8) & 0xff) as usize;
        let speeds = (info >> 28) as usize;
        let length = 16 + 4 * speeds;
        if count == 0 {
            return Ok(());
        }
        if start == 0
            || start - 1 + count > ports.len()
            || !regs.contains(offset, length)
            || next != 0 && next < length
        {
            return Err(Error::Capabilities);
        }
        let mut protocol = Protocol {
            major,
            minor: (header >> 16) as u8,
            slot_type: regs.read(offset + 12) & 0x1f,
            packet_sizes: [0; 16],
        };
        if speeds == 0 {
            if major == 2 {
                protocol.packet_sizes[1..=3].copy_from_slice(&[8, 8, 64]);
            } else {
                protocol.packet_sizes[4..=7].fill(512);
            }
        }
        for index in 0..speeds {
            let psi = regs.read(offset + 16 + 4 * index);
            let id = (psi & 0xf) as usize;
            if id == 0 {
                continue;
            }
            let rate = u64::from(psi >> 16) * 1000u64.pow((psi >> 4) & 3);
            protocol.packet_sizes[id] = match (major, rate) {
                (2, 1_500_000 | 12_000_000) => 8,
                (2, 480_000_000) => 64,
                (3, _) => 512,
                _ => 0,
            };
        }

        for port in &mut ports[start - 1..start - 1 + count] {
            if port.protocol.replace(protocol).is_some() {
                return Err(Error::Capabilities);
            }
        }
        Ok(())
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
        wait(1000, "controller ready", || {
            regs.read(op + 4) & NOT_READY == 0
        })?;
        regs.write(op, 0);
        wait(1000, "controller halt", || regs.read(op + 4) & HALTED != 0)?;
        pci.update_command(4, 1 << 10);
        regs.write(op, RESET);
        wait(1000, "controller reset", || {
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
        wait(1000, "controller run", || {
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
        let halted = wait(1000, "controller halt", || {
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

    fn event(&mut self) -> Result<Option<Trb>, Error> {
        if self.regs.read(self.caps.operational + 4) & (HOST_ERROR | HALTED) != 0 {
            return Err(Error::Host);
        }
        let offset = self.event_index * 16;
        let control = self.events.read32(offset + 12);
        if control & 1 != u32::from(self.event_cycle) {
            return Ok(None);
        }
        fence(Ordering::Acquire);
        let event = Trb {
            parameter: u64::from(self.events.read32(offset))
                | (u64::from(self.events.read32(offset + 4)) << 32),
            status: self.events.read32(offset + 8),
            control,
        };
        self.event_index += 1;
        if self.event_index == EVENT_TRBS {
            self.event_index = 0;
            self.event_cycle = !self.event_cycle;
        }
        self.event_dequeue_dirty = true;
        if self.event_index % 32 == 0 {
            self.finish_events();
        }
        if event.kind() == HOST_EVENT {
            return Err(Error::Host);
        }
        Ok(Some(event))
    }

    fn finish_events(&mut self) {
        let erdp = self.caps.interrupter + 0x18;
        if self.event_dequeue_dirty || self.regs.read(erdp) & EVENT_HANDLER_BUSY as u32 != 0 {
            self.regs.write(self.caps.operational + 4, EVENT_INTERRUPT);
            fence(Ordering::Release);
            let pointer = self.events.physical() + (self.event_index * 16) as u64;
            self.regs.write64(erdp, pointer | EVENT_HANDLER_BUSY);
            self.event_dequeue_dirty = false;
        }
    }

    fn wait_event(
        &mut self,
        timeout: u64,
        name: &'static str,
        mut matches: impl FnMut(Trb) -> bool,
    ) -> Result<Trb, Error> {
        let end = deadline(timeout);
        loop {
            if let Some(event) = self.event()? {
                // A port event consumed while waiting for a completion may
                // need another scan even if no further MSI-X message arrives.
                self.route_event(event);
                if matches(event) {
                    self.finish_events();
                    return Ok(event);
                }
            } else {
                self.finish_events();
                if timer::ticks() < end {
                    // An MSI-X notification wakes us immediately. PIT also
                    // wakes us for polling controllers and bounds the timeout.
                    timer::wait_for_io_interrupt();
                }
            }
            if timer::ticks() >= end {
                self.finish_events();
                return Err(Error::Timeout(name));
            }
        }
    }

    fn command(&mut self, kind: u32, parameter: u64, flags: u32) -> Result<u8, Error> {
        let [address] = self.command_ring.submit(
            &self.commands,
            0,
            COMMAND_TRBS,
            [Trb::new(kind, parameter, 0, flags)],
        );
        fence(Ordering::Release);
        self.regs.write(self.caps.doorbells, 0);
        let event = self.wait_event(500, "command", |event| {
            event.kind() == COMMAND_EVENT && event.parameter == address
        })?;
        if event.completion() != SUCCESS {
            return Err(Error::Command(kind, event.completion()));
        }
        Ok(event.slot())
    }

    fn port_offset(&self, index: usize) -> usize {
        self.caps.operational + 0x400 + 16 * index
    }

    fn port_status(&self, index: usize) -> u32 {
        self.regs.read(self.port_offset(index))
    }

    fn write_port(&self, index: usize, change: u32) {
        let status = self.port_status(index);
        self.regs
            .write(self.port_offset(index), (status & PORT_RW_BITS) | change);
    }

    fn reset_port(&self, index: usize, protocol: Protocol) -> Result<u16, Error> {
        if protocol.major == 2 {
            delay(100);
            let status = self.port_status(index);
            if status & CONNECTED == 0 || status & CONNECT_CHANGE != 0 {
                return Err(Error::Disconnected);
            }
            self.reset_and_wait(index, PORT_RESET, RESET_CHANGE)?;
            delay(10);
        } else if self.port_status(index) & PORT_ENABLED == 0 {
            self.reset_and_wait(index, WARM_RESET, WARM_RESET_CHANGE)?;
        }

        let status = self.port_status(index);
        if status & (CONNECTED | PORT_ENABLED) != CONNECTED | PORT_ENABLED
            || status & CONNECT_CHANGE != 0
        {
            return Err(Error::Disconnected);
        }
        let packet = protocol.packet_sizes[((status >> 10) & 0xf) as usize];
        if packet == 0 {
            return Err(Error::Speed);
        }
        Ok(packet)
    }

    fn reset_and_wait(&self, index: usize, reset: u32, change: u32) -> Result<(), Error> {
        self.write_port(index, change);
        self.write_port(index, reset);
        wait(250, "port reset", || {
            let status = self.port_status(index);
            status & CONNECTED == 0 || status & change != 0 && status & reset == 0
        })
    }

    pub(super) fn poll(&mut self) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Host);
        }
        self.drain_events()?;
        self.ports_changed = false;
        for index in 0..self.caps.ports.len() {
            let Some(protocol) = self.caps.ports[index].protocol else {
                continue;
            };
            if self.caps.ports[index]
                .device
                .as_ref()
                .is_some_and(|device| device.retired)
            {
                self.caps.ports[index]
                    .device
                    .take()
                    .unwrap()
                    .release_input();
            }
            let status = self.port_status(index);
            let changes = status & PORT_CHANGE_BITS;
            if changes != 0 {
                self.write_port(index, changes);
            }
            if status & CONNECTED == 0 || changes & CONNECT_CHANGE != 0 {
                if self.caps.ports[index].device.is_some() {
                    self.remove_device(index)?;
                    self.log(Level::Info, format_args!("port {} disconnected", index + 1));
                }
                self.caps.ports[index].attempted = false;
            }
            if status & (CONNECTED | PORT_POWER) != CONNECTED | PORT_POWER
                || self.caps.ports[index].attempted
            {
                continue;
            }
            self.caps.ports[index].attempted = true;
            match self.enumerate(index, protocol) {
                Ok(()) => {}
                Err(error @ (Error::Host | Error::SlotCleanup(_) | Error::Timeout("command"))) => {
                    return Err(error);
                }
                Err(error) => {
                    self.remove_device(index)?;
                    self.log(Level::Warn, format_args!("port {}: {}", index + 1, error));
                }
            }
        }
        self.service_hid();
        Ok(())
    }

    fn release_slot(&mut self, slot: u8) -> Result<(), Error> {
        match self.command(DISABLE_SLOT, 0, u32::from(slot) << 24) {
            Ok(_) | Err(Error::Command(DISABLE_SLOT, SLOT_NOT_ENABLED)) => {
                self.dcbaa.write64(usize::from(slot) * 8, 0);
                Ok(())
            }
            Err(Error::Command(_, code)) => Err(Error::SlotCleanup(code)),
            Err(error) => Err(error),
        }
    }

    fn remove_device(&mut self, index: usize) -> Result<(), Error> {
        if let Some(device) = &self.caps.ports[index].device {
            self.release_slot(device.slot)?;
            self.caps.ports[index]
                .device
                .take()
                .unwrap()
                .release_input();
        }
        Ok(())
    }

    fn enumerate(&mut self, index: usize, protocol: Protocol) -> Result<(), Error> {
        let mut packet = self.reset_port(index, protocol)?;
        let speed_id = (self.port_status(index) >> 10) & 0xf;
        let memory = Dma::new(0)?;
        let slot = self.command(ENABLE_SLOT, 0, protocol.slot_type << 16)?;
        if slot == 0 || slot > self.caps.slots {
            return Err(Error::Host);
        }
        let dma_address = memory.physical();
        self.next_generation = self.next_generation.wrapping_add(1);
        self.pending_device = Some(Device {
            slot,
            memory,
            ep0: Producer::new(),
            storage: None,
            hid: Vec::new(),
            audio: None,
            retired: false,
            generation: self.next_generation,
        });
        self.dcbaa.write64(usize::from(slot) * 8, dma_address);

        let context = self.caps.context_size;
        let slot_flags = u32::from(slot) << 24;
        self.input.clear();
        self.input.write32(4, 3); // Add Slot and Endpoint 0.
        self.input.write32(context, (speed_id << 20) | (1 << 27));
        self.input.write32(context + 4, ((index + 1) as u32) << 16);
        self.input.write32(
            2 * context + 4,
            (u32::from(packet) << 16) | (4 << 3) | (3 << 1),
        );
        self.input
            .write64(2 * context + 8, (dma_address + EP0_OFFSET as u64) | 1);
        self.input.write32(2 * context + 16, 8);
        match self.command(ADDRESS_DEVICE, self.input.physical(), slot_flags) {
            Ok(_) => self.caps.ports[index].device = self.pending_device.take(),
            Err(error @ Error::Command(_, code)) => {
                // Enabled slots must be released even if SET_ADDRESS failed.
                // A Slot Not Enabled result means there is no slot to disable.
                if code == SLOT_NOT_ENABLED {
                    self.dcbaa.write64(usize::from(slot) * 8, 0);
                } else {
                    self.release_slot(slot)?;
                }
                self.pending_device = None;
                return Err(error);
            }
            // Keep the DMA context until shutdown if command execution is unknown.
            Err(error) => return Err(error),
        }
        delay(2);

        if protocol.major == 2 && packet == 8 {
            let mut initial = [0; 8];
            if self.get_descriptor(index, 1, &mut initial)? < initial.len() {
                return Err(Error::Descriptor);
            }
            let actual = u16::from(initial[7]);
            if !matches!(actual, 8 | 16 | 32 | 64) {
                return Err(Error::Descriptor);
            }
            if actual != packet {
                packet = actual;
                self.input.clear();
                self.input.write32(4, 2);
                self.input.write32(2 * context + 4, u32::from(packet) << 16);
                self.command(EVALUATE_CONTEXT, self.input.physical(), slot_flags)?;
            }
        }

        // Read up to one common EP0 packet, then validate the descriptor's
        // actual length independently of the transfer's requested length.
        let mut descriptor = [0; 64];
        if self.get_descriptor(index, 1, &mut descriptor)? < DEVICE_DESCRIPTOR_SIZE {
            return Err(Error::Descriptor);
        }
        let version = u16::from_le_bytes([descriptor[2], descriptor[3]]);
        if version < 0x0100 {
            return Err(Error::Descriptor);
        }
        let packet_field = if protocol.major == 3 { 9 } else { packet as u8 };
        if usize::from(descriptor[0]) != DEVICE_DESCRIPTOR_SIZE
            || descriptor[1] != 1
            || descriptor[7] != packet_field
            || descriptor[17] == 0
        {
            return Err(Error::Descriptor);
        }
        let mut configuration = [0; 9];
        if self.get_descriptor(index, 2, &mut configuration)? != configuration.len() {
            return Err(Error::Descriptor);
        }
        let total_length = usize::from(u16::from_le_bytes([configuration[2], configuration[3]]));
        if configuration[0] != 9
            || configuration[1] != 2
            || !(9..=PAGE).contains(&total_length)
            || configuration[5] == 0
        {
            return Err(Error::Descriptor);
        }
        let mut descriptors = Vec::new();
        descriptors
            .try_reserve_exact(total_length)
            .map_err(|_| Error::Allocation)?;
        descriptors.resize(total_length, 0);
        if self.get_descriptor(index, 2, &mut descriptors)? != total_length
            || descriptors[..9] != configuration
        {
            return Err(Error::Descriptor);
        }
        let storage = super::msc::find_interface(&descriptors, protocol.major)?;
        let hid = hid::interfaces(
            &descriptors,
            protocol.major == 2 && protocol.packet_sizes[speed_id as usize] == 8,
            protocol.major == 3,
        )?;
        let vendor = u16::from_le_bytes([descriptor[8], descriptor[9]]);
        let product = u16::from_le_bytes([descriptor[10], descriptor[11]]);
        let audio = if protocol.major == 2 && protocol.packet_sizes[speed_id as usize] == 8 {
            audio::interface(&descriptors, (vendor, product) == (0x17ef, 0x610c))?
        } else {
            None
        };
        self.configure_interfaces(index, configuration[5], storage, hid, audio)?;
        self.log(
            Level::Info,
            format_args!(
                "port {}: USB {}.{:02x} {:04x}:{:04x} (bcdUSB {:04x}, {} interfaces)",
                index + 1,
                protocol.major,
                protocol.minor,
                vendor,
                product,
                version,
                configuration[4]
            ),
        );
        Ok(())
    }

    fn get_descriptor(
        &mut self,
        index: usize,
        kind: u8,
        output: &mut [u8],
    ) -> Result<usize, Error> {
        let size = u16::try_from(output.len()).map_err(|_| Error::Descriptor)?;
        self.control(
            index,
            [0x80, 6, 0, kind, 0, 0, size as u8, (size >> 8) as u8],
            output,
        )
    }

    fn control(&mut self, index: usize, setup: [u8; 8], output: &mut [u8]) -> Result<usize, Error> {
        self.control_data(index, setup, ControlData::In(output))
    }

    fn control_data(
        &mut self,
        index: usize,
        setup: [u8; 8],
        data: ControlData<'_>,
    ) -> Result<usize, Error> {
        let size = match &data {
            ControlData::In(bytes) => bytes.len(),
            ControlData::Out(bytes) => bytes.len(),
        };
        let input = setup[0] & 0x80 != 0;
        if size > PAGE
            || size != usize::from(u16::from_le_bytes([setup[6], setup[7]]))
            || size != 0 && input != matches!(data, ControlData::In(_))
        {
            return Err(Error::Descriptor);
        }
        let size = size as u32;
        let setup = u64::from_le_bytes(setup);
        if let ControlData::Out(bytes) = &data {
            unsafe {
                ptr::copy_nonoverlapping(
                    bytes.as_ptr(),
                    self.buffer.address as *mut u8,
                    bytes.len(),
                );
            }
        }
        let device = self.caps.ports[index]
            .device
            .as_mut()
            .ok_or(Error::Disconnected)?;
        let slot = device.slot;
        let (setup_trb, data_trb, status_trb) = if size == 0 {
            let [setup_trb, status_trb] = device.ep0.submit(
                &device.memory,
                EP0_OFFSET,
                EP0_TRBS,
                [
                    Trb::new(2, setup, 8, 1 << 6),
                    Trb::new(4, 0, 0, (1 << 16) | (1 << 5)),
                ],
            );
            (setup_trb, None, status_trb)
        } else {
            let [setup_trb, data_trb, status_trb] = device.ep0.submit(
                &device.memory,
                EP0_OFFSET,
                EP0_TRBS,
                [
                    Trb::new(2, setup, 8, ((2 + u32::from(input)) << 16) | (1 << 6)),
                    Trb::new(
                        3,
                        self.buffer.physical(),
                        size,
                        (u32::from(input) << 16) | (1 << 2),
                    ),
                    Trb::new(4, 0, 0, (u32::from(!input) << 16) | (1 << 5)),
                ],
            );
            (setup_trb, Some(data_trb), status_trb)
        };
        fence(Ordering::Release);
        self.regs
            .write(self.caps.doorbells + 4 * usize::from(slot), 1);
        let mut received = size;
        loop {
            let event = self.wait_event(500, "control transfer", |event| {
                event.kind() == TRANSFER_EVENT
                    && event.slot() == slot
                    && (event.control >> 16) & 0x1f == 1
                    && (event.parameter == setup_trb
                        || event.parameter == status_trb
                        || data_trb == Some(event.parameter))
            });
            let event = match event {
                Err(error @ Error::Timeout(_)) => {
                    match self.command(STOP_ENDPOINT, 0, (u32::from(slot) << 24) | (1 << 16)) {
                        Ok(_) | Err(Error::Command(..)) => return Err(error),
                        Err(error) => return Err(error),
                    }
                }
                other => other?,
            };
            match (event.completion(), event.parameter) {
                (SHORT_PACKET, address) if data_trb == Some(address) => {
                    received = size
                        .checked_sub(event.status & 0x00ff_ffff)
                        .ok_or(Error::Host)?;
                }
                (SUCCESS, address) if address == status_trb => break,
                (code, _) => return Err(Error::Transfer(code)),
            }
        }
        if received != 0
            && let ControlData::In(output) = data
        {
            unsafe {
                ptr::copy_nonoverlapping(
                    self.buffer.address as *const u8,
                    output.as_mut_ptr(),
                    received as usize,
                )
            };
        }
        Ok(received as usize)
    }
}

enum ControlData<'a> {
    In(&'a mut [u8]),
    Out(&'a [u8]),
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

struct HidPipe {
    layout: hid::Layout,
    pipe: Pipe,
    buffer: Dma,
    pending: Option<u64>,
    completed: Option<Trb>,
    report: hid::Report,
}

impl HidPipe {
    fn new(layout: hid::Layout) -> Result<Self, Error> {
        Ok(Self {
            pipe: Pipe::new(layout.endpoint)?,
            buffer: Dma::new(0)?,
            pending: None,
            completed: None,
            report: hid::Report::new(layout.kind),
            layout,
        })
    }

    fn submit(&mut self, regs: &Registers, doorbells: usize, slot: u8) {
        let [address] = self.pipe.producer.submit(
            &self.pipe.ring,
            0,
            PAGE / 16,
            [Trb::new(
                1,
                self.buffer.physical(),
                u32::from(self.pipe.endpoint.packet),
                (1 << 5) | (1 << 2),
            )],
        );
        self.pending = Some(address);
        fence(Ordering::Release);
        regs.write(doorbells + 4 * usize::from(slot), self.pipe.endpoint.dci());
    }
}

impl Device {
    fn release_input(&mut self) {
        for hid in &mut self.hid {
            hid.report.release();
        }
    }
}

struct StoragePipes {
    interface: u8,
    input: Pipe,
    output: Pipe,
}

impl StoragePipes {
    fn pipe(&mut self, input: bool) -> &mut Pipe {
        if input {
            &mut self.input
        } else {
            &mut self.output
        }
    }
}

pub(super) enum BulkData<'a> {
    In(&'a mut [u8]),
    Out(&'a [u8]),
}

impl Controller {
    fn configure_interfaces(
        &mut self,
        index: usize,
        configuration: u8,
        storage: Option<super::msc::Layout>,
        hid: Vec<hid::Layout>,
        audio: Option<audio::Layout>,
    ) -> Result<(), Error> {
        if storage.is_none() && hid.is_empty() && audio.is_none() {
            return Ok(());
        }
        let device = self.caps.ports[index]
            .device
            .as_mut()
            .ok_or(Error::Disconnected)?;
        let slot = device.slot;
        if let Some(layout) = storage {
            device.storage = Some(StoragePipes {
                interface: layout.interface,
                input: Pipe::new(layout.input)?,
                output: Pipe::new(layout.output)?,
            });
        }
        device
            .hid
            .try_reserve_exact(hid.len())
            .map_err(|_| Error::Allocation)?;
        for layout in hid {
            device.hid.push(HidPipe::new(layout)?);
        }

        device.audio = audio.map(audio::Output::new).transpose()?;
        let context = self.caps.context_size;
        self.input.clear();
        let mut add = 1u32;
        let mut configure = |pipe: &Pipe, ep_type: u32, interval: u8, payload: u16| {
            let dci = pipe.endpoint.dci();
            if add & (1 << dci) != 0 {
                return Err(Error::Descriptor);
            }
            add |= 1 << dci;
            let offset = (dci as usize + 1) * context;
            self.input.write32(offset, u32::from(interval) << 16);
            self.input.write32(
                offset + 4,
                (u32::from(pipe.endpoint.packet) << 16)
                    | (u32::from(pipe.endpoint.burst) << 8)
                    | (ep_type << 3)
                    | if ep_type == 1 { 0 } else { 3 << 1 },
            );
            self.input.write64(offset + 8, pipe.ring.physical() | 1);
            self.input.write32(
                offset + 16,
                (u32::from(payload) << 16) | u32::from(pipe.endpoint.packet),
            );
            Ok(())
        };
        if let Some(pipes) = &device.storage {
            configure(&pipes.input, 6, 0, 0)?;
            configure(&pipes.output, 2, 0, 0)?;
        }
        for hid in &device.hid {
            configure(&hid.pipe, 7, hid.layout.interval, hid.pipe.endpoint.packet)?;
        }
        if let Some(output) = &device.audio {
            configure(&output.pipe, 1, 3, output.pipe.endpoint.packet)?;
        }
        self.input.write32(4, add);
        for offset in [4, 8] {
            self.input
                .write32(context + offset, device.memory.read32(offset));
        }
        let last_dci = 31 - add.leading_zeros();
        self.input.write32(
            context,
            (device.memory.read32(0) & 0x07ff_ffff) | (last_dci << 27),
        );
        // The device owns all rings before DMA can begin, including on timeout.
        self.command(
            CONFIGURE_ENDPOINT,
            self.input.physical(),
            u32::from(slot) << 24,
        )?;
        self.control(index, [0, 9, configuration, 0, 0, 0, 0, 0], &mut [])?;
        if let Some(audio) = audio {
            self.control(
                index,
                [1, 11, audio.alternate, 0, audio.interface, 0, 0, 0],
                &mut [],
            )?;
            if audio.set_rate {
                self.control_data(
                    index,
                    [0x22, 1, 0, 1, audio.endpoint.address, 0, 3, 0],
                    ControlData::Out(&audio::RATE_BYTES),
                )?;
            }
            self.log(
                Level::Info,
                format_args!("port {}: USB Audio 48 kHz stereo", index + 1),
            );
        }
        let count = self.caps.ports[index].device.as_ref().unwrap().hid.len();
        for hid_index in 0..count {
            let interface = self.caps.ports[index].device.as_ref().unwrap().hid[hid_index]
                .layout
                .interface;
            // SET_PROTOCOL(BOOT) gives keyboards and mice fixed report layouts.
            match self.control(index, [0x21, 0x0b, 0, 0, interface, 0, 0, 0], &mut []) {
                Ok(_) => {}
                Err(Error::Transfer(6)) => {
                    let flags = (u32::from(slot) << 24) | (1 << 16);
                    self.command(RESET_ENDPOINT, 0, flags)?;
                    let device = self.caps.ports[index].device.as_ref().unwrap();
                    let dequeue = (device.memory.physical()
                        + EP0_OFFSET as u64
                        + device.ep0.index as u64 * 16)
                        | u64::from(device.ep0.cycle);
                    self.command(SET_TR_DEQUEUE, dequeue, flags)?;
                    self.log(
                        Level::Warn,
                        format_args!(
                            "port {}: HID interface {} rejected boot protocol",
                            index + 1,
                            interface
                        ),
                    );
                    continue;
                }
                Err(error) => return Err(error),
            }
            let pipe = &mut self.caps.ports[index].device.as_mut().unwrap().hid[hid_index];
            pipe.submit(&self.regs, self.caps.doorbells, slot);
            self.log(
                Level::Info,
                format_args!("port {}: HID boot interface {}", index + 1, interface),
            );
        }
        Ok(())
    }

    fn route_event(&mut self, event: Trb) {
        if event.kind() == PORT_EVENT {
            self.ports_changed = true;
        } else if event.kind() == TRANSFER_EVENT {
            let device = self
                .caps
                .ports
                .iter_mut()
                .filter_map(|port| port.device.as_mut())
                .find(|device| device.slot == event.slot());
            if let Some(device) = device {
                let dci = (event.control >> 16) & 0x1f;
                if let Some(audio) = device
                    .audio
                    .as_mut()
                    .filter(|audio| audio.pipe.endpoint.dci() == dci)
                {
                    audio.complete(event);
                }
                if let Some(hid) = device.hid.iter_mut().find(|hid| {
                    hid.pipe.endpoint.dci() == dci && hid.pending == Some(event.parameter)
                }) {
                    hid.pending = None;
                    hid.completed = Some(event);
                }
            }
        }
    }

    fn drain_events(&mut self) -> Result<(), Error> {
        for _ in 0..EVENT_TRBS {
            let Some(event) = self.event()? else { break };
            self.route_event(event);
        }
        self.finish_events();
        Ok(())
    }

    pub(super) fn poll_reports(&mut self) -> Result<(), Error> {
        if self.failed
            || !self.caps.ports.iter().any(|port| {
                port.device
                    .as_ref()
                    .is_some_and(|device| !device.hid.is_empty())
            })
        {
            return Ok(());
        }
        self.drain_events()?;
        self.service_hid();
        Ok(())
    }

    fn service_hid(&mut self) {
        for port in &mut self.caps.ports {
            let Some(device) = port.device.as_mut().filter(|device| !device.retired) else {
                continue;
            };
            for hid in &mut device.hid {
                let Some(event) = hid.completed.take() else {
                    continue;
                };
                let requested = usize::from(hid.pipe.endpoint.packet);
                let residual = (event.status & 0x00ff_ffff) as usize;
                if matches!(event.completion(), SUCCESS | SHORT_PACKET) && residual <= requested {
                    let length = (requested - residual).min(8);
                    let mut bytes = [0; 8];
                    unsafe {
                        ptr::copy_nonoverlapping(
                            hid.buffer.address as *const u8,
                            bytes.as_mut_ptr(),
                            length,
                        );
                    }
                    hid.report.update(&bytes[..length]);
                    hid.submit(&self.regs, self.caps.doorbells, device.slot);
                } else {
                    hid.report.release();
                    debug::log(
                        Level::Warn,
                        format_args!(
                            "USB HID interface {}: transfer completion {}",
                            hid.layout.interface,
                            event.completion()
                        ),
                    );
                }
            }
        }
    }

    pub(super) fn active_devices(&self) -> usize {
        self.caps
            .ports
            .iter()
            .filter(|port| port.device.as_ref().is_some_and(|dev| !dev.retired))
            .count()
    }

    pub(super) fn storage_ports(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.caps
            .ports
            .iter()
            .enumerate()
            .filter_map(|(index, port)| {
                let device = port.device.as_ref()?;
                (device.storage.is_some() && !device.retired).then_some((index, device.generation))
            })
    }

    pub(super) fn owns_storage(&self, index: usize, generation: u64) -> bool {
        !self.failed
            && self
                .caps
                .ports
                .get(index)
                .and_then(|port| port.device.as_ref())
                .is_some_and(|device| {
                    device.generation == generation && device.storage.is_some() && !device.retired
                })
            && self.port_status(index) & (CONNECTED | PORT_ENABLED | CONNECT_CHANGE)
                == CONNECTED | PORT_ENABLED
    }

    pub(super) fn identity(&self) -> (u8, u8, u8) {
        (self.pci.bus, self.pci.slot, self.pci.func)
    }

    pub(super) fn tag(&mut self) -> u32 {
        self.next_tag = self.next_tag.wrapping_add(1);
        self.next_tag
    }

    pub(super) fn bulk(&mut self, index: usize, data: BulkData<'_>) -> Result<usize, Error> {
        if self.port_status(index) & (CONNECTED | PORT_ENABLED | CONNECT_CHANGE)
            != CONNECTED | PORT_ENABLED
        {
            return Err(Error::Disconnected);
        }
        let length = match &data {
            BulkData::In(bytes) => bytes.len(),
            BulkData::Out(bytes) => bytes.len(),
        };
        if length == 0 || length > PAGE {
            return Err(Error::Storage);
        }
        let input = matches!(data, BulkData::In(_));
        let device = self.caps.ports[index]
            .device
            .as_mut()
            .ok_or(Error::Disconnected)?;
        let pipe = device.storage.as_mut().ok_or(Error::Storage)?.pipe(input);
        let dci = pipe.endpoint.dci();
        let slot = device.slot;
        if let BulkData::Out(bytes) = &data {
            unsafe {
                ptr::copy_nonoverlapping(bytes.as_ptr(), self.buffer.address as *mut u8, length)
            };
        }
        let [address] = pipe.producer.submit(
            &pipe.ring,
            0,
            PAGE / 16,
            [Trb::new(1, self.buffer.physical(), length as u32, 1 << 5)],
        );
        fence(Ordering::Release);
        self.regs
            .write(self.caps.doorbells + 4 * usize::from(slot), dci);
        let event = self.wait_event(2000, "bulk transfer", |event| {
            event.kind() == TRANSFER_EVENT
                && event.slot() == slot
                && (event.control >> 16) & 0x1f == dci
                && event.parameter == address
        })?;
        if !matches!(event.completion(), SUCCESS | SHORT_PACKET) {
            return Err(Error::Transfer(event.completion()));
        }
        let length = length
            .checked_sub((event.status & 0x00ff_ffff) as usize)
            .ok_or(Error::Host)?;
        if let BulkData::In(bytes) = data {
            unsafe {
                ptr::copy_nonoverlapping(
                    self.buffer.address as *const u8,
                    bytes.as_mut_ptr(),
                    length,
                )
            };
        }
        Ok(length)
    }

    pub(super) fn clear_bulk_halt(&mut self, index: usize, input: bool) -> Result<(), Error> {
        let device = self.caps.ports[index]
            .device
            .as_mut()
            .ok_or(Error::Disconnected)?;
        let endpoint = device
            .storage
            .as_mut()
            .ok_or(Error::Storage)?
            .pipe(input)
            .endpoint;
        self.control(index, [2, 1, 0, 0, endpoint.address, 0, 0, 0], &mut [])?;
        Ok(())
    }

    pub(super) fn reset_bulk_ring(&mut self, index: usize, input: bool) -> Result<(), Error> {
        const RUNNING: u32 = 1;
        const HALTED: u32 = 2;
        const STOPPED: u32 = 3;
        const ERROR: u32 = 4;
        let device = self.caps.ports[index]
            .device
            .as_mut()
            .ok_or(Error::Disconnected)?;
        let pipe = device.storage.as_mut().ok_or(Error::Storage)?.pipe(input);
        let dci = pipe.endpoint.dci();
        let flags = (u32::from(device.slot) << 24) | (dci << 16);
        fence(Ordering::Acquire);
        let state = device.memory.read32(dci as usize * self.caps.context_size) & 7;
        match state {
            RUNNING => {
                self.command(STOP_ENDPOINT, 0, flags)?;
            }
            HALTED => {
                self.command(RESET_ENDPOINT, 0, flags)?;
            }
            ERROR | STOPPED => {}
            _ => return Err(Error::Storage),
        }
        let device = self.caps.ports[index]
            .device
            .as_mut()
            .ok_or(Error::Disconnected)?;
        let pipe = device.storage.as_mut().ok_or(Error::Storage)?.pipe(input);
        pipe.ring.clear();
        pipe.producer = Producer::new();
        let dequeue = pipe.ring.physical() | 1;
        self.command(SET_TR_DEQUEUE, dequeue, flags)?;
        Ok(())
    }

    pub(super) fn mass_storage_reset(&mut self, index: usize) -> Result<(), Error> {
        let interface = self.caps.ports[index]
            .device
            .as_ref()
            .and_then(|device| device.storage.as_ref())
            .ok_or(Error::Disconnected)?
            .interface;
        self.control(index, [0x21, 0xff, 0, 0, interface, 0, 0, 0], &mut [])?;
        Ok(())
    }

    pub(super) fn retire_storage(&mut self, index: usize) -> Result<(), Error> {
        let device = self.caps.ports[index]
            .device
            .as_ref()
            .ok_or(Error::Disconnected)?;
        self.release_slot(device.slot)?;
        // Keep the allocation until the kernel can reap it outside userspace.
        self.caps.ports[index].device.as_mut().unwrap().retired = true;
        self.ports_changed = true;
        Ok(())
    }
}
