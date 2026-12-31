//! Consume the event ring and match synchronous command and transfer completions.
use super::{
    Controller, EVENT_TRBS, Error, HALTED, HOST_ERROR, Operation, PAGE, SUCCESS, TRANSFER_EVENT,
    Trb,
};
use crate::timer;
use crate::usb::INTERRUPTS;
use core::sync::atomic::{Ordering, fence};

const EVENT_INTERRUPT: u32 = 1 << 3;
const EVENT_HANDLER_BUSY: u64 = 1 << 3;
const COMMAND_EVENT: u32 = 33;
const PORT_EVENT: u32 = 34;
const HOST_EVENT: u32 = 37;
const COMMAND_TRBS: usize = PAGE / 16;

impl Controller {
    fn event(&mut self) -> Result<Option<Trb>, Error> {
        if self.regs.read(self.caps.operational + 4) & (HOST_ERROR | HALTED) != 0 {
            return Err(Error::Host);
        }
        let offset = self.event_index * 16;
        let control = self.events.read32(offset + 12);
        // Контроллер публикует событие сменой бита цикла. Остальные поля
        // читаем только после проверки этого бита и барьера Acquire.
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

    pub(super) fn wait_event(
        &mut self,
        timeout: u64,
        operation: Operation,
        mut matches: impl FnMut(Trb) -> bool,
    ) -> Result<Trb, Error> {
        let end = timer::Deadline::after_millis(timeout);
        loop {
            let seen = INTERRUPTS.load(Ordering::Acquire);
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
                if !end.expired() {
                    // Don't sleep through an MSI-X between reading the ring and HLT.
                    // Retry the ring on wake even if this was the last timer IRQ.
                    end.wait_if(|| INTERRUPTS.load(Ordering::Acquire) == seen);
                    continue;
                }
            }
            if end.expired() {
                self.finish_events();
                return Err(Error::Timeout(operation));
            }
        }
    }

    pub(super) fn command(&mut self, kind: u32, parameter: u64, flags: u32) -> Result<u8, Error> {
        let [address] = self.command_ring.submit(
            &self.commands,
            0,
            COMMAND_TRBS,
            [Trb::new(kind, parameter, 0, flags)],
        );
        fence(Ordering::Release);
        self.regs.write(self.caps.doorbells, 0);
        let event = self.wait_event(500, Operation::Command, |event| {
            event.kind() == COMMAND_EVENT && event.parameter == address
        })?;
        if event.completion() != SUCCESS {
            return Err(Error::Command(kind, event.completion()));
        }
        Ok(event.slot())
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
                if let Some(hid) = device
                    .hid
                    .iter_mut()
                    .find(|hid| hid.pipe.endpoint.dci() == dci)
                {
                    hid.complete(event);
                }
            }
        }
    }

    pub(super) fn drain_events(&mut self) -> Result<(), Error> {
        for _ in 0..EVENT_TRBS {
            let Some(event) = self.event()? else { break };
            self.route_event(event);
        }
        self.finish_events();
        Ok(())
    }
}
