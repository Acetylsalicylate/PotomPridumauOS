//! Mass storage endpoints, bulk transfers and endpoint recovery.
use super::{
    CONNECT_CHANGE, CONNECTED, Controller, Error, Operation, PAGE, PORT_ENABLED, Pipe, Producer,
    RESET_ENDPOINT, SET_TR_DEQUEUE, SHORT_PACKET, STOP_ENDPOINT, SUCCESS, TRANSFER_EVENT, Trb,
};
use core::sync::atomic::{Ordering, fence};

pub(super) struct StoragePipes {
    pub(super) interface: u8,
    pub(super) input: Pipe,
    pub(super) output: Pipe,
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

pub(in crate::usb) enum BulkData<'a> {
    In(&'a mut [u8]),
    Out(&'a [u8]),
}

impl Controller {
    pub(in crate::usb) fn storage_ports(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.caps
            .ports
            .iter()
            .enumerate()
            .filter_map(|(index, port)| {
                let device = port.device.as_ref()?;
                (device.storage.is_some() && !device.retired).then_some((index, device.generation))
            })
    }

    pub(in crate::usb) fn owns_storage(&self, index: usize, generation: u64) -> bool {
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

    pub(in crate::usb) fn tag(&mut self) -> u32 {
        self.next_tag = self.next_tag.wrapping_add(1);
        self.next_tag
    }

    pub(in crate::usb) fn bulk(
        &mut self,
        index: usize,
        data: BulkData<'_>,
    ) -> Result<usize, Error> {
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
            self.buffer.copy_from(0, bytes);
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
        let event = self.wait_event(2000, Operation::BulkTransfer, |event| {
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
            self.buffer.copy_to(&mut bytes[..length]);
        }
        Ok(length)
    }

    pub(in crate::usb) fn clear_bulk_halt(
        &mut self,
        index: usize,
        input: bool,
    ) -> Result<(), Error> {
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

    pub(in crate::usb) fn reset_bulk_ring(
        &mut self,
        index: usize,
        input: bool,
    ) -> Result<(), Error> {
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

    pub(in crate::usb) fn mass_storage_reset(&mut self, index: usize) -> Result<(), Error> {
        let interface = self.caps.ports[index]
            .device
            .as_ref()
            .and_then(|device| device.storage.as_ref())
            .ok_or(Error::Disconnected)?
            .interface;
        self.control(index, [0x21, 0xff, 0, 0, interface, 0, 0, 0], &mut [])?;
        Ok(())
    }

    pub(in crate::usb) fn retire_storage(&mut self, index: usize) -> Result<(), Error> {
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
