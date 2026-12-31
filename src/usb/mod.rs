use crate::errno::Errno;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::block;
use crate::debug::{self, Level};
use crate::pci;
use crate::timer;

mod hid;
mod msc;
mod xhci;

pub(crate) const IRQ_VECTOR: u8 = 0x51;
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);

#[unsafe(no_mangle)]
extern "C" fn xhci_irq_handler() {
    // All xHCI interrupters use one vector. Their event rings stay owned by
    // the code holding the USB lock, including during synchronous transfers.
    INTERRUPTS.fetch_add(1, Ordering::Release);
    crate::smp::eoi_local();
}

struct Usb {
    controllers: Vec<xhci::Controller>,
    next_poll: timer::Deadline,
    seen_interrupts: u64,
}

pub(crate) fn initialize() {
    let mut usb = Usb {
        controllers: Vec::new(),
        next_poll: timer::Deadline::IMMEDIATE,
        seen_interrupts: INTERRUPTS.load(Ordering::Acquire),
    };
    pci::find_device(|device, interface| {
        if (device.class_code, device.subclass, interface) != (0x0c, 0x03, 0x30) {
            return false;
        }
        if usb.controllers.try_reserve(1).is_err() {
            debug::log(
                Level::Warn,
                format_args!("USB: cannot allocate controller list"),
            );
            return true;
        }
        match xhci::Controller::new(device) {
            Ok(controller) => usb.controllers.push(controller),
            Err(error) => debug::log(
                Level::Warn,
                format_args!(
                    "xHCI {:02x}:{:02x}.{}: {}",
                    device.bus, device.slot, device.func, error
                ),
            ),
        }
        false
    });
    usb.service(true, true);
    with_usb(|state| *state = Some(usb));
}

impl Usb {
    fn poll(&mut self) {
        if self.controllers.is_empty() {
            return;
        }
        let interrupts = INTERRUPTS.load(Ordering::Acquire);
        let signaled = interrupts != self.seen_interrupts;
        self.seen_interrupts = interrupts;
        let polling = self.next_poll.expired();
        if polling {
            self.next_poll = timer::Deadline::after_millis(50);
        }
        if signaled || polling {
            self.service(signaled, polling);
        }
    }

    fn service(&mut self, signaled: bool, polling: bool) {
        let mut index = 0;
        while index < self.controllers.len() {
            let controller = &mut self.controllers[index];
            if !controller.needs_service(signaled, polling) {
                index += 1;
                continue;
            }
            match controller.poll() {
                Ok(()) => index += 1,
                Err(error) => {
                    controller.log(Level::Warn, format_args!("controller stopped: {}", error));
                    self.controllers.swap_remove(index).shutdown();
                }
            }
        }
    }
}

struct UsbState {
    busy: AtomicBool,
    controller_set: UnsafeCell<Option<Usb>>,
}

// STATE.busy protects controllers. MSI-X only increments the IRQ count.
unsafe impl Sync for UsbState {}

static STATE: UsbState = UsbState {
    busy: AtomicBool::new(false),
    controller_set: UnsafeCell::new(None),
};

fn with_usb<T>(operation: impl FnOnce(&mut Option<Usb>) -> T) -> T {
    let _guard = crate::smp::lock(&STATE.busy);
    operation(unsafe { &mut *STATE.controller_set.get() })
}

pub(crate) fn poll() {
    with_usb(|state| {
        if let Some(usb) = state {
            usb.poll();
        }
    });
}

// A directly launched GUI can poll reports from its syscall. Enumeration and
// DMA allocation remain in the kernel address space.
pub(crate) fn poll_input() {
    with_usb(|state| {
        if let Some(usb) = state {
            for controller in &mut usb.controllers {
                if controller.poll_reports().is_err() {
                    controller.quarantine();
                }
            }
        }
    });
}

#[derive(Clone, Copy)]
struct DeviceId {
    pci: (u8, u8, u8),
    port: usize,
    generation: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct DriveId(DeviceId);

pub(crate) fn device_count() -> usize {
    with_usb(|state| {
        state.as_ref().map_or(0, |usb| {
            usb.controllers
                .iter()
                .map(xhci::Controller::active_devices)
                .sum()
        })
    })
}

pub(crate) fn storage_devices() -> Result<Vec<DriveId>, block::Error> {
    with_usb(|state| {
        let usb = state.as_ref().ok_or(block::Error::NoDevice)?;
        let mut disks = Vec::new();
        for controller in &usb.controllers {
            for (port, generation) in controller.storage_ports() {
                disks.try_reserve(1).map_err(|_| block::Error::Io)?;
                disks.push(DriveId(DeviceId {
                    pci: controller.identity(),
                    port,
                    generation,
                }));
            }
        }
        Ok(disks)
    })
}

impl DriveId {
    fn access<T>(
        self,
        operation: impl FnOnce(&mut xhci::Controller, usize) -> Result<T, xhci::Error>,
    ) -> Result<T, block::Error> {
        let Self(id) = self;
        with_usb(|state| {
            let usb = state.as_mut().ok_or(block::Error::NoDevice)?;
            let index = usb
                .controllers
                .iter()
                .position(|controller| {
                    controller.identity() == id.pci
                        && controller.owns_storage(id.port, id.generation)
                })
                .ok_or(block::Error::NoDevice)?;

            let controller = &mut usb.controllers[index];
            match operation(controller, id.port) {
                Ok(result) => Ok(result),
                Err(xhci::Error::Disconnected) => Err(block::Error::NoDevice),
                Err(error) => {
                    let stop = match error {
                        xhci::Error::Host | xhci::Error::Timeout(xhci::Operation::Command) => true,
                        xhci::Error::StorageRecovery => controller.retire_storage(id.port).is_err(),
                        _ => false,
                    };
                    controller.log(
                        Level::Warn,
                        format_args!("USB disk port {}: {}", id.port + 1, error),
                    );
                    if stop {
                        controller.quarantine();
                    }
                    Err(block::Error::Io)
                }
            }
        })
    }
}

pub(crate) struct AudioOutput(DeviceId);

impl AudioOutput {
    pub(crate) fn find() -> Option<Self> {
        with_usb(|state| {
            let mut first = None;
            for controller in &state.as_ref()?.controllers {
                for (port, generation, preferred) in controller.audio_ports() {
                    let output = Self(DeviceId {
                        pci: controller.identity(),
                        port,
                        generation,
                    });
                    if preferred {
                        return Some(output);
                    }
                    if first.is_none() {
                        first = Some(output);
                    }
                }
            }
            first
        })
    }

    fn access<T>(&self, operation: impl FnOnce(&mut xhci::Controller, usize) -> T) -> Option<T> {
        let Self(id) = self;
        with_usb(|state| {
            let controller = state.as_mut()?.controllers.iter_mut().find(|controller| {
                controller.identity() == id.pci && controller.owns_audio(id.port, id.generation)
            })?;
            Some(operation(controller, id.port))
        })
    }

    pub(crate) fn write(&self, rate: u16, bytes: Option<&[u8]>) -> Result<i64, Errno> {
        self.access(|controller, index| controller.audio_write(index, rate, bytes))
            .unwrap_or(Err(Errno::ENODEV))
    }

    pub(crate) fn stop(&self) {
        self.access(xhci::Controller::audio_stop);
    }
}

pub(crate) struct Disk {
    id: DriveId,
    geometry: msc::Geometry,
    cached_block: Option<u32>,
    buffer: Vec<u8>,
    dirty: bool,
}

impl Disk {
    pub(crate) fn open(id: DriveId) -> Result<Self, block::Error> {
        let geometry = id.access(msc::probe)?;
        let mut buffer = Vec::new();
        buffer
            .try_reserve_exact(geometry.bytes_per_block)
            .map_err(|_| block::Error::Io)?;
        buffer.resize(geometry.bytes_per_block, 0);
        Ok(Self {
            id,
            geometry,
            cached_block: None,
            buffer,
            dirty: false,
        })
    }

    pub(crate) fn sector_size(&self) -> usize {
        self.geometry.bytes_per_block
    }

    pub(crate) fn length(&self) -> u64 {
        self.geometry.blocks * self.sector_size() as u64
    }

    fn select(&mut self, offset: u64) -> Result<usize, block::Error> {
        if offset >= self.length() {
            return Err(block::Error::Invalid);
        }
        let size = self.sector_size() as u64;
        let lba = (offset / size) as u32;
        if self.cached_block == Some(lba) {
            self.id.access(|_, _| Ok(()))?;
        } else {
            self.commit()?;
            self.cached_block = None;
            self.id
                .access(|controller, port| msc::read(controller, port, lba, &mut self.buffer))?;
            self.cached_block = Some(lba);
        }
        Ok((offset % size) as usize)
    }

    pub(crate) fn read(&mut self, offset: u64, bytes: &mut [u8]) -> Result<usize, block::Error> {
        if offset == self.length() || bytes.is_empty() {
            return Ok(0);
        }
        let start = self.select(offset)?;
        let count = bytes.len().min(self.buffer.len() - start);
        bytes[..count].copy_from_slice(&self.buffer[start..start + count]);
        Ok(count)
    }

    pub(crate) fn write(&mut self, offset: u64, bytes: &[u8]) -> Result<usize, block::Error> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let start = self.select(offset)?;
        let count = bytes.len().min(self.buffer.len() - start);
        self.buffer[start..start + count].copy_from_slice(&bytes[..count]);
        self.dirty = true;
        Ok(count)
    }

    pub(crate) fn commit(&mut self) -> Result<(), block::Error> {
        if self.dirty {
            let lba = self
                .cached_block
                .expect("USB cache must have a block when dirty");
            let result = self
                .id
                .access(|controller, port| msc::write(controller, port, lba, &self.buffer));
            self.dirty = false;
            if result.is_err() {
                // Reload the media after a failed write so reads do not see
                // uncommitted bytes from the write cache.
                self.cached_block = None;
            }
            result?;
        }
        Ok(())
    }

    pub(crate) fn sync(&mut self) -> Result<(), block::Error> {
        self.commit()?;
        self.id.access(msc::sync)
    }
}
