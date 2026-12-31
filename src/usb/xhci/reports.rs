//! HID interrupt transfers and boot reports.
use super::{Controller, Device, Dma, Error, PAGE, Pipe, Registers, SHORT_PACKET, SUCCESS, Trb};
use crate::debug::{self, Level};
use crate::usb::hid;
use core::sync::atomic::{Ordering, fence};

pub(super) struct HidPipe {
    pub(super) layout: hid::Layout,
    pub(super) pipe: Pipe,
    buffer: Dma,
    pending: Option<u64>,
    completed: Option<Trb>,
    report: hid::Report,
}

impl HidPipe {
    pub(super) fn new(layout: hid::Layout) -> Result<Self, Error> {
        Ok(Self {
            pipe: Pipe::new(layout.endpoint)?,
            buffer: Dma::new(0)?,
            pending: None,
            completed: None,
            report: hid::Report::new(layout.kind),
            layout,
        })
    }

    pub(super) fn complete(&mut self, event: Trb) {
        if self.pending == Some(event.parameter) {
            self.pending = None;
            self.completed = Some(event);
        }
    }

    pub(super) fn submit(&mut self, regs: &Registers, doorbells: usize, slot: u8) {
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
    pub(super) fn release_input(&mut self) {
        for hid in &mut self.hid {
            hid.report.release();
        }
    }
}

impl Controller {
    pub(in crate::usb) fn poll_reports(&mut self) -> Result<(), Error> {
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

    pub(super) fn service_hid(&mut self) {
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
                    hid.buffer.copy_to(&mut bytes[..length]);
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
}
