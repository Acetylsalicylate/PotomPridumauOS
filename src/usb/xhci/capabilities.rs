//! Discover port protocols and take ownership from firmware.
use super::{Error, Operation, Port, Registers, wait};
use alloc::vec::Vec;

#[derive(Clone, Copy)]
pub(super) struct Protocol {
    pub(super) major: u8,
    pub(super) minor: u8,
    pub(super) slot_type: u32,
    pub(super) packet_sizes: [u16; 16],
}

pub(super) struct Capabilities {
    pub(super) operational: usize,
    pub(super) interrupter: usize,
    pub(super) doorbells: usize,
    pub(super) slots: u8,
    pub(super) context_size: usize,
    pub(super) scratchpads: usize,
    pub(super) ports: Vec<Port>,
}

impl Capabilities {
    pub(super) fn read(regs: &Registers) -> Result<Self, Error> {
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
                    wait(1000, Operation::FirmwareHandoff, || {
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
