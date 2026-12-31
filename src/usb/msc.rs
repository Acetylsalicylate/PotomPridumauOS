//! USB Mass Storage Bulk-Only Transport with transparent SCSI, LUN 0.
use super::xhci::{BulkData, Controller, Endpoint, Error, Operation};
use crate::timer;

const STALL: u8 = 6;
const CBW_SIGNATURE: u32 = 0x4342_5355;
const CSW_SIGNATURE: u32 = 0x5342_5355;

pub(super) struct Layout {
    pub interface: u8,
    pub input: Endpoint,
    pub output: Endpoint,
}

pub(super) fn find_interface(config: &[u8], major: u8) -> Result<Option<Layout>, Error> {
    let mut descriptors = config;
    let mut interface = None;
    let mut input: Option<Endpoint> = None;
    let mut output: Option<Endpoint> = None;
    let mut companion = None;
    while !descriptors.is_empty() {
        let length = usize::from(descriptors[0]);
        if length < 2 || length > descriptors.len() {
            return Err(Error::Descriptor);
        }
        let (descriptor, rest) = descriptors.split_at(length);
        descriptors = rest;
        let kind = descriptor[1];
        if companion.is_some() && kind != 0x30 {
            return Err(Error::Descriptor);
        }
        if kind == 4 {
            if let (Some(interface), Some(input), Some(output)) = (interface, input, output) {
                return Ok(Some(Layout {
                    interface,
                    input,
                    output,
                }));
            }
            if length < 9 {
                return Err(Error::Descriptor);
            }
            interface =
                (descriptor[3] == 0 && descriptor[5..8] == [8, 6, 0x50]).then_some(descriptor[2]);
            input = None;
            output = None;
        } else if interface.is_some() && kind == 5 {
            if length < 7 {
                return Err(Error::Descriptor);
            }
            if descriptor[3] & 3 != 2 {
                continue;
            }
            let address = descriptor[2];
            let packet = u16::from_le_bytes([descriptor[4], descriptor[5]]);
            let valid_packet = if major == 3 {
                packet == 1024
            } else {
                matches!(packet, 8 | 16 | 32 | 64 | 512)
            };
            if address & 0xf == 0 || address & 0x70 != 0 || !valid_packet {
                return Err(Error::Descriptor);
            }
            let endpoint = Endpoint {
                address,
                packet,
                burst: 0,
            };
            let direction = address & 0x80 != 0;
            let pipe = if direction { &mut input } else { &mut output };
            if pipe.replace(endpoint).is_some() {
                return Err(Error::Descriptor);
            }
            if major == 3 {
                companion = Some(direction);
            }
        } else if let Some(direction) = companion.take() {
            if length < 6 || descriptor[2] > 15 {
                return Err(Error::Descriptor);
            }
            let pipe = if direction { &mut input } else { &mut output };
            pipe.as_mut().ok_or(Error::Descriptor)?.burst = descriptor[2];
        }
    }
    if companion.is_some() {
        return Err(Error::Descriptor);
    }
    Ok(match (interface, input, output) {
        (Some(interface), Some(input), Some(output)) => Some(Layout {
            interface,
            input,
            output,
        }),
        _ => None,
    })
}

enum Data<'a> {
    In(&'a mut [u8]),
    Out(&'a [u8]),
    None,
}

fn recover(controller: &mut Controller, port: usize) -> Result<(), Error> {
    controller.mass_storage_reset(port)?;
    for input in [true, false] {
        controller.clear_bulk_halt(port, input)?;
        controller.reset_bulk_ring(port, input)?;
    }
    Ok(())
}

fn clear_stall(controller: &mut Controller, port: usize, input: bool) -> Result<(), Error> {
    controller.clear_bulk_halt(port, input)?;
    controller.reset_bulk_ring(port, input)
}

fn transact(
    controller: &mut Controller,
    port: usize,
    command: &[u8],
    data: Data<'_>,
) -> Result<usize, Error> {
    let (len, input) = match &data {
        Data::In(bytes) => (bytes.len(), true),
        Data::Out(bytes) => (bytes.len(), false),
        Data::None => (0, false),
    };
    let mut cbw = [0; 31];
    let tag = controller.tag();
    cbw[..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
    cbw[4..8].copy_from_slice(&tag.to_le_bytes());
    cbw[8..12].copy_from_slice(&(len as u32).to_le_bytes());
    cbw[12] = if input { 0x80 } else { 0 };
    cbw[14] = command.len() as u8;
    cbw[15..15 + command.len()].copy_from_slice(command);
    if controller.bulk(port, BulkData::Out(&cbw))? != cbw.len() {
        return Err(Error::Storage);
    }

    let data_result = match data {
        Data::None => Ok(0),
        Data::In(bytes) => controller.bulk(port, BulkData::In(bytes)),
        Data::Out(bytes) => controller.bulk(port, BulkData::Out(bytes)),
    };
    let transferred = match data_result {
        Err(Error::Transfer(STALL)) => {
            clear_stall(controller, port, input)?;
            None
        }
        other => Some(other?),
    };

    let mut csw = [0; 13];
    let count = match controller.bulk(port, BulkData::In(&mut csw)) {
        Err(Error::Transfer(STALL)) => {
            clear_stall(controller, port, true)?;
            controller.bulk(port, BulkData::In(&mut csw))?
        }
        other => other?,
    };
    if count != csw.len()
        || csw[..4] != CSW_SIGNATURE.to_le_bytes()
        || csw[4..8] != tag.to_le_bytes()
    {
        return Err(Error::Storage);
    }
    let residue = u32::from_le_bytes([csw[8], csw[9], csw[10], csw[11]]) as usize;
    let processed = len.checked_sub(residue).ok_or(Error::Storage)?;
    match csw[12] {
        0 => {
            if let Some(transferred) = transferred {
                if processed > transferred || input && processed != transferred {
                    return Err(Error::Storage);
                }
            } else if processed != 0 {
                // A stalled data TD cannot establish how many bytes were
                // transferred; fail operations that depend on those bytes.
                return Err(Error::Storage);
            }
            Ok(processed)
        }
        1 => Err(Error::Scsi),
        _ => Err(Error::Storage),
    }
}

fn run(
    controller: &mut Controller,
    port: usize,
    command: &[u8],
    data: Data<'_>,
) -> Result<usize, Error> {
    match transact(controller, port, command, data) {
        Err(
            error @ (Error::Storage | Error::Transfer(_) | Error::Timeout(Operation::BulkTransfer)),
        ) => {
            recover(controller, port).map_err(|_| Error::StorageRecovery)?;
            Err(error)
        }
        Err(Error::Timeout(Operation::ControlTransfer)) => Err(Error::StorageRecovery),
        other => other,
    }
}

#[derive(Clone, Copy)]
pub(super) struct Geometry {
    pub blocks: u64,
    pub bytes_per_block: usize,
}

pub(super) fn probe(controller: &mut Controller, port: usize) -> Result<Geometry, Error> {
    let mut ready = false;
    for _ in 0..10 {
        match run(controller, port, &[0; 6], Data::None) {
            Ok(_) => {
                ready = true;
                break;
            }
            Err(Error::Scsi) => {
                let mut sense = [0; 18];
                run(controller, port, &[3, 0, 0, 0, 18, 0], Data::In(&mut sense))?;
                timer::wait_until_ticks(timer::ticks() + 10);
            }
            Err(error) => return Err(error),
        }
    }
    if !ready {
        return Err(Error::Scsi);
    }
    let mut response = [0; 8];
    let count = run(
        controller,
        port,
        &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        Data::In(&mut response),
    )?;
    if count != response.len() {
        return Err(Error::Storage);
    }
    let last = u32::from_be_bytes([response[0], response[1], response[2], response[3]]);
    let bytes_per_block = u32::from_be_bytes([response[4], response[5], response[6], response[7]]);
    if last == u32::MAX || !matches!(bytes_per_block, 512 | 1024 | 2048 | 4096) {
        return Err(Error::Storage);
    }
    Ok(Geometry {
        blocks: u64::from(last) + 1,
        bytes_per_block: bytes_per_block as usize,
    })
}

fn block_command(opcode: u8, lba: u32) -> [u8; 10] {
    let mut command = [0; 10];
    command[0] = opcode;
    command[2..6].copy_from_slice(&lba.to_be_bytes());
    command[8] = 1;
    command
}

pub(super) fn read(
    controller: &mut Controller,
    port: usize,
    lba: u32,
    output: &mut [u8],
) -> Result<(), Error> {
    let len = output.len();
    let count = run(
        controller,
        port,
        &block_command(0x28, lba),
        Data::In(output),
    )?;
    if count != len {
        return Err(Error::Storage);
    }
    Ok(())
}

pub(super) fn write(
    controller: &mut Controller,
    port: usize,
    lba: u32,
    input: &[u8],
) -> Result<(), Error> {
    let count = run(
        controller,
        port,
        &block_command(0x2a, lba),
        Data::Out(input),
    )?;
    if count != input.len() {
        return Err(Error::Storage);
    }
    Ok(())
}

pub(super) fn sync(controller: &mut Controller, port: usize) -> Result<(), Error> {
    run(
        controller,
        port,
        &[0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        Data::None,
    )
    .map(|_| ())
}
