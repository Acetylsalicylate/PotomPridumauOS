//! Endpoint zero setup, data and status stages.
use super::{
    Controller, EP0_OFFSET, Error, Operation, PAGE, SHORT_PACKET, STOP_ENDPOINT, SUCCESS,
    TRANSFER_EVENT, Trb,
};
use core::sync::atomic::{Ordering, fence};

const EP0_TRBS: usize = 128;

pub(super) enum ControlData<'a> {
    In(&'a mut [u8]),
    Out(&'a [u8]),
}

impl Controller {
    pub(super) fn control(
        &mut self,
        index: usize,
        setup: [u8; 8],
        output: &mut [u8],
    ) -> Result<usize, Error> {
        self.control_data(index, setup, ControlData::In(output))
    }

    pub(super) fn control_data(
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
            self.buffer.copy_from(0, bytes);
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
            let event = self.wait_event(500, Operation::ControlTransfer, |event| {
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
            self.buffer.copy_to(&mut output[..received as usize]);
        }
        Ok(received as usize)
    }
}
