//! Root port status, hotplug, reset and slot release.
use super::{
    CONNECT_CHANGE, CONNECTED, Controller, Error, Operation, PORT_ENABLED, PORT_POWER, Protocol,
    SLOT_NOT_ENABLED, wait,
};
use crate::debug::Level;
use crate::timer;

const PORT_RESET: u32 = 1 << 4;
const RESET_CHANGE: u32 = 1 << 21;
const WARM_RESET_CHANGE: u32 = 1 << 19;
const WARM_RESET: u32 = 1 << 31;
const PORT_CHANGE_BITS: u32 = 0x00fe_0000;
// Preserve the RW fields when changing PORTSC. PED and the change bits are W1C.
const PORT_RW_BITS: u32 = (0xf << 5) | PORT_POWER | (3 << 14) | (7 << 25);

const DISABLE_SLOT: u32 = 10;

impl Controller {
    fn port_offset(&self, index: usize) -> usize {
        self.caps.operational + 0x400 + 16 * index
    }

    pub(super) fn port_status(&self, index: usize) -> u32 {
        self.regs.read(self.port_offset(index))
    }

    pub(super) fn write_port(&self, index: usize, change: u32) {
        let status = self.port_status(index);
        self.regs
            .write(self.port_offset(index), (status & PORT_RW_BITS) | change);
    }

    pub(super) fn reset_port(&self, index: usize, protocol: Protocol) -> Result<u16, Error> {
        if protocol.major == 2 {
            timer::wait_millis(100);
            let status = self.port_status(index);
            if status & CONNECTED == 0 || status & CONNECT_CHANGE != 0 {
                return Err(Error::Disconnected);
            }
            self.reset_and_wait(index, PORT_RESET, RESET_CHANGE)?;
            timer::wait_millis(10);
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
        wait(250, Operation::PortReset, || {
            let status = self.port_status(index);
            status & CONNECTED == 0 || status & change != 0 && status & reset == 0
        })
    }

    pub(in crate::usb) fn poll(&mut self) -> Result<(), Error> {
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
                Err(
                    error @ (Error::Host
                    | Error::SlotCleanup(_)
                    | Error::Timeout(Operation::Command)),
                ) => {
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

    pub(super) fn release_slot(&mut self, slot: u8) -> Result<(), Error> {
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
}
