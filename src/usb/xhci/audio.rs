//! USB Audio Class 1 playback on a full-speed isochronous OUT endpoint.
use super::*;
use crate::errno::Errno;

const SAMPLE_RATE: u32 = 48_000;
pub(super) const RATE_BYTES: [u8; 3] = [0x80, 0xbb, 0];
const PACKET_BYTES: usize = 48 * crate::audio_abi::FRAME_BYTES;
const PACKET_STRIDE: usize = 256;
const RING_TRBS: usize = PAGE / 16;
const PACKET_SLOTS: usize = RING_TRBS - 1;
const MAX_QUEUED: usize = 192;
const MISSED_SERVICE: u8 = 23;
const RING_UNDERRUN: u8 = 14;

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub interface: u8,
    pub alternate: u8,
    pub endpoint: Endpoint,
    pub preferred: bool,
    pub set_rate: bool,
}

pub(super) fn interface(config: &[u8], preferred: bool) -> Result<Option<Layout>, Error> {
    let mut uac1 = false;
    let mut control = false;
    let mut stream = None;
    let mut pcm = false;
    let mut format = false;
    let mut bytes = config;
    while let Some(&size) = bytes.first() {
        let size = usize::from(size);
        if size < 2 || size > bytes.len() {
            return Err(Error::Descriptor);
        }
        let (descriptor, rest) = bytes.split_at(size);
        bytes = rest;
        match descriptor {
            [_, 4, number, alternate, endpoints, 1, subclass, 0, _, ..] => {
                control = *subclass == 1 && *alternate == 0;
                stream = (*subclass == 2 && *alternate != 0 && *endpoints == 1)
                    .then_some((*number, *alternate));
                pcm = false;
                format = false;
            }
            [_, 4, ..] => {
                control = false;
                stream = None;
            }
            [_, 0x24, 1, 0, 1, ..] if control => uac1 = true,
            [_, 0x24, 1, _, _, 1, 0, ..] if stream.is_some() => pcm = true,
            [_, 0x24, 2, 1, 2, 2, 16, 1, 0x80, 0xbb, 0, ..] if stream.is_some() => {
                format = true;
            }
            [_, 5, address @ 1..=15, attributes, low, high, 1, _, 0, ..]
                if uac1 && pcm && format && matches!(*attributes, 0x09 | 0x0d) =>
            {
                let packet = u16::from_le_bytes([*low, *high]);
                if (PACKET_BYTES as u16..=1023).contains(&packet)
                    && let Some((interface, alternate)) = stream
                {
                    let set_rate = matches!(bytes, [7..=255, 0x25, 1, attrs, ..] if attrs & 1 != 0);
                    return Ok(Some(Layout {
                        interface,
                        alternate,
                        endpoint: Endpoint {
                            address: *address,
                            packet,
                            burst: 0,
                        },
                        preferred,
                        set_rate,
                    }));
                }
            }
            _ => {}
        }
    }
    Ok(None)
}

pub(super) struct Output {
    pub layout: Layout,
    pub pipe: Pipe,
    buffer: Dma,
    partial: [u8; PACKET_BYTES],
    fill: usize,
    queued: usize,
    next_completion: usize,
    phase: u32,
    failed: bool,
}

impl Output {
    pub fn new(layout: Layout) -> Result<Self, Error> {
        Ok(Self {
            layout,
            pipe: Pipe::new(layout.endpoint)?,
            buffer: Dma::new(4)?,
            partial: [0; PACKET_BYTES],
            fill: 0,
            queued: 0,
            next_completion: 0,
            phase: 0,
            failed: false,
        })
    }

    fn submit(&mut self) {
        let offset = self.pipe.producer.index * PACKET_STRIDE;
        unsafe {
            ptr::copy_nonoverlapping(
                self.partial.as_ptr(),
                (self.buffer.address as *mut u8).add(offset),
                PACKET_BYTES,
            );
        }
        // One TD per 1 ms service interval, as soon as the endpoint is ready.
        self.pipe.producer.submit(
            &self.pipe.ring,
            0,
            RING_TRBS,
            [Trb::new(
                5,
                self.buffer.physical() + offset as u64,
                PACKET_BYTES as u32,
                (1 << 31) | (1 << 5),
            )],
        );
        self.fill = 0;
        self.queued += 1;
    }

    fn queue(&mut self, rate: u16, bytes: &[u8]) -> Result<(), Errno> {
        let frames = bytes.len() / crate::audio_abi::FRAME_BYTES;
        let rate = u32::from(rate);
        let output_frames = (self.phase + frames as u32 * SAMPLE_RATE) / rate;
        let packets =
            (self.fill + output_frames as usize * crate::audio_abi::FRAME_BYTES) / PACKET_BYTES;
        if self.queued + packets > MAX_QUEUED {
            return Err(Errno::EAGAIN);
        }
        // Preserve phase across writes when converting lower PCM rates to 48 kHz.
        for frame in bytes.chunks_exact(crate::audio_abi::FRAME_BYTES) {
            self.phase += SAMPLE_RATE;
            while self.phase >= rate {
                self.phase -= rate;
                let end = self.fill + frame.len();
                self.partial[self.fill..end].copy_from_slice(frame);
                self.fill = end;
                if self.fill == PACKET_BYTES {
                    self.submit();
                }
            }
        }
        Ok(())
    }

    pub fn complete(&mut self, event: Trb) {
        if event.completion() == RING_UNDERRUN {
            return;
        }
        let base = self.pipe.ring.physical();
        let Some(offset) = event.parameter.checked_sub(base) else {
            return;
        };
        if offset % 16 != 0 || offset / 16 >= PACKET_SLOTS as u64 {
            return;
        }
        let index = offset as usize / 16;
        let consumed = (index + PACKET_SLOTS - self.next_completion) % PACKET_SLOTS + 1;
        if consumed > self.queued {
            return;
        }
        self.next_completion = (index + 1) % PACKET_SLOTS;
        self.queued -= consumed;
        if !matches!(event.completion(), SUCCESS | SHORT_PACKET | MISSED_SERVICE) {
            self.failed = true;
        }
    }
}

impl Controller {
    pub(in crate::usb) fn audio_ports(&self) -> impl Iterator<Item = (usize, u64, bool)> + '_ {
        self.caps
            .ports
            .iter()
            .enumerate()
            .filter_map(|(index, port)| {
                let device = port.device.as_ref().filter(|device| !device.retired)?;
                let output = device.audio.as_ref().filter(|output| !output.failed)?;
                (!self.failed).then_some((index, device.generation, output.layout.preferred))
            })
    }

    pub(in crate::usb) fn owns_audio(&self, index: usize, generation: u64) -> bool {
        !self.failed
            && self
                .caps
                .ports
                .get(index)
                .and_then(|port| port.device.as_ref())
                .is_some_and(|device| {
                    !device.retired && device.generation == generation && device.audio.is_some()
                })
    }

    pub(in crate::usb) fn audio_write(
        &mut self,
        index: usize,
        rate: u16,
        bytes: Option<&[u8]>,
    ) -> Result<i64, Errno> {
        if self.drain_events().is_err() {
            self.quarantine();
            return Err(Errno::EIO);
        }
        if self.port_status(index) & (CONNECTED | PORT_ENABLED | CONNECT_CHANGE)
            != CONNECTED | PORT_ENABLED
        {
            return Err(Errno::ENODEV);
        }
        let device = self.caps.ports[index]
            .device
            .as_mut()
            .ok_or(Errno::ENODEV)?;
        let output = device.audio.as_mut().ok_or(Errno::ENODEV)?;
        if output.failed {
            return Err(Errno::EIO);
        }
        let previous = output.queued;
        let result = if let Some(bytes) = bytes {
            output.queue(rate, bytes)?;
            Ok(bytes.len() as i64)
        } else {
            if output.fill != 0 && output.queued < MAX_QUEUED {
                output.partial[output.fill..].fill(0);
                output.submit();
            }
            if output.queued == 0 {
                Ok(0)
            } else {
                Err(Errno::EAGAIN)
            }
        };
        if output.queued != previous {
            fence(Ordering::Release);
            self.regs.write(
                self.caps.doorbells + usize::from(device.slot) * 4,
                output.pipe.endpoint.dci(),
            );
        }
        result
    }

    pub(in crate::usb) fn audio_stop(&mut self, index: usize) {
        let device = self.caps.ports[index].device.as_mut().unwrap();
        let output = device.audio.as_mut().unwrap();
        output.phase = 0;
        output.fill = 0;
        if output.queued == 0 && !output.failed {
            return;
        }
        let dci = output.pipe.endpoint.dci();
        let flags = (u32::from(device.slot) << 24) | (dci << 16);
        fence(Ordering::Acquire);
        let state = device.memory.read32(dci as usize * self.caps.context_size) & 7;
        let stopped = match state {
            1 => self.command(STOP_ENDPOINT, 0, flags).map(|_| ()),
            2 => self.command(RESET_ENDPOINT, 0, flags).map(|_| ()),
            3 | 4 => Ok(()),
            _ => Err(Error::Disconnected),
        };
        let output = self.caps.ports[index]
            .device
            .as_mut()
            .unwrap()
            .audio
            .as_mut()
            .unwrap();
        let dequeue = (output.pipe.ring.physical() + output.pipe.producer.index as u64 * 16)
            | u64::from(output.pipe.producer.cycle);
        let result = stopped.and_then(|()| self.command(SET_TR_DEQUEUE, dequeue, flags));
        let output = self.caps.ports[index]
            .device
            .as_mut()
            .unwrap()
            .audio
            .as_mut()
            .unwrap();
        output.queued = 0;
        output.next_completion = output.pipe.producer.index;
        output.failed = result.is_err();
        if matches!(result, Err(Error::Host | Error::Timeout("command"))) {
            self.quarantine();
        }
    }
}
