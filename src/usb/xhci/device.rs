//! Address devices, validate descriptors and configure endpoint contexts.
use super::{
    Controller, Device, Dma, EP0_OFFSET, Error, HidPipe, PAGE, Pipe, Producer, Protocol,
    RESET_ENDPOINT, SET_TR_DEQUEUE, SLOT_NOT_ENABLED, StoragePipes, audio, control::ControlData,
};
use crate::debug::Level;
use crate::timer;
use crate::usb::{hid, msc};
use alloc::vec::Vec;

const ENABLE_SLOT: u32 = 9;
const ADDRESS_DEVICE: u32 = 11;
const CONFIGURE_ENDPOINT: u32 = 12;
const EVALUATE_CONTEXT: u32 = 13;
const DEVICE_DESCRIPTOR_SIZE: usize = 18;

impl Controller {
    pub(super) fn enumerate(&mut self, index: usize, protocol: Protocol) -> Result<(), Error> {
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
        timer::wait_millis(2);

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
        let storage = msc::find_interface(&descriptors, protocol.major)?;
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

    fn configure_interfaces(
        &mut self,
        index: usize,
        configuration: u8,
        storage: Option<msc::Layout>,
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
                    let dequeue = device.ep0.dequeue(&device.memory, EP0_OFFSET);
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
}
