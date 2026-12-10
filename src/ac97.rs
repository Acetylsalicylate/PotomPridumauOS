//! Intel ICH AC'97 PCM output for the device emulated by QEMU.

use core::cell::UnsafeCell;
use core::hint::spin_loop;
use core::ptr;
use core::slice;
use core::sync::atomic::{AtomicBool, Ordering, fence};

use crate::audio_abi as abi;
use crate::io::{inb, inw, outb, outw};
use crate::pci::{self, inl, outl};
use crate::vm;

const MIXER_RESET: u16 = 0x00;
const MASTER_VOLUME: u16 = 0x02;
const PCM_VOLUME: u16 = 0x18;
const EXT_AUDIO_ID: u16 = 0x28;
const EXT_AUDIO_CONTROL: u16 = 0x2a;
const FRONT_DAC_RATE: u16 = 0x2c;
const VARIABLE_RATE: u16 = 1 << 0;

const PO_BDBAR: u16 = 0x10;
const PO_CIV: u16 = 0x14;
const PO_LVI: u16 = 0x15;
const PO_STATUS: u16 = 0x16;
const PO_CONTROL: u16 = 0x1b;
const GLOBAL_CONTROL: u16 = 0x2c;
const GLOBAL_STATUS: u16 = 0x30;
const CODEC_READY: u32 = 1 << 8;
const COLD_RESET: u32 = 1 << 1;
const HALTED: u16 = 1 << 0;
const FIFO_ERROR: u16 = 1 << 4;
const STATUS_ACK: u16 = FIFO_ERROR | (1 << 3) | (1 << 2);
const RUN: u8 = 1 << 0;
const RESET: u8 = 1 << 1;

const DESCRIPTORS: usize = 32;
const RING_MASK: u8 = DESCRIPTORS as u8 - 1;
const PREFILL: u8 = 8;
const AGAIN: i64 = -11;
const DEVICE_ERROR: i64 = -5;

#[repr(C)]
#[derive(Clone, Copy)]
struct Descriptor {
    address: u32,
    samples: u32,
}

#[repr(C, align(4096))]
struct Dma {
    descriptors: [Descriptor; DESCRIPTORS],
    data: [[u8; abi::BLOCK_BYTES]; DESCRIPTORS],
}

// The linker places this region in the identity-mapped kernel image below
// 4 GiB. Only the driver writes here, and the device only reads queued slots.
static mut DMA: Dma = Dma {
    descriptors: [Descriptor {
        address: 0,
        samples: 0,
    }; DESCRIPTORS],
    data: [[0; abi::BLOCK_BYTES]; DESCRIPTORS],
};

struct Playback {
    owner: u32,
    bus_master: u16,
    next: u8,
    running: bool,
}

impl Playback {
    fn open(rate: u16, owner: u32) -> Result<Self, i64> {
        let device = pci::find_ac97().ok_or(-19i64)?;
        let mixer = device
            .read_bar_io(0)
            .filter(|base| base.checked_add(0xff).is_some())
            .ok_or(DEVICE_ERROR)?;
        let bus_master = device
            .read_bar_io(1)
            .filter(|base| base.checked_add(0x3f).is_some())
            .ok_or(DEVICE_ERROR)?;
        device.enable_bus_master_and_io();
        unsafe { outl(bus_master + GLOBAL_CONTROL, COLD_RESET) };
        wait_for(|| unsafe { inl(bus_master + GLOBAL_STATUS) } & CODEC_READY != 0)?;

        unsafe {
            outb(bus_master + PO_CONTROL, 0);
            outw(mixer + MIXER_RESET, 0);
            if inw(mixer + EXT_AUDIO_ID) & VARIABLE_RATE != 0 {
                let control = inw(mixer + EXT_AUDIO_CONTROL);
                outw(mixer + EXT_AUDIO_CONTROL, control | VARIABLE_RATE);
                outw(mixer + FRONT_DAC_RATE, rate);
            }
            if inw(mixer + FRONT_DAC_RATE) != rate {
                return Err(-95);
            }
            outw(mixer + MASTER_VOLUME, 0);
            outw(mixer + PCM_VOLUME, 0x0808);
            outb(bus_master + PO_CONTROL, RESET);
        }
        wait_for(|| unsafe { inb(bus_master + PO_CONTROL) } & RESET == 0)?;
        unsafe {
            outw(bus_master + PO_STATUS, STATUS_ACK);
            outl(
                bus_master + PO_BDBAR,
                (&raw const DMA.descriptors).addr() as u32,
            );
        }
        Ok(Self {
            owner,
            bus_master,
            next: 0,
            running: false,
        })
    }

    fn halted(&self) -> Result<bool, i64> {
        let status = unsafe { inw(self.bus_master + PO_STATUS) };
        if status & FIFO_ERROR != 0 {
            return Err(DEVICE_ERROR);
        }
        Ok(status & HALTED != 0)
    }

    fn queue(&mut self, bytes: &[u8]) -> Result<i64, i64> {
        if self.running && !self.halted()? {
            let current = unsafe { inb(self.bus_master + PO_CIV) } & RING_MASK;
            // Keep one slot free so wrapping can never overwrite the current buffer.
            if self.next.wrapping_sub(current) & RING_MASK == RING_MASK {
                return Err(AGAIN);
            }
        }

        let index = usize::from(self.next);
        unsafe {
            let data = (&raw mut DMA.data)
                .cast::<[u8; abi::BLOCK_BYTES]>()
                .add(index)
                .cast::<u8>();
            ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
            let descriptor = (&raw mut DMA.descriptors).cast::<Descriptor>().add(index);
            descriptor.write(Descriptor {
                address: data.addr() as u32,
                // AC'97 counts individual 16-bit samples, including both channels.
                samples: (bytes.len() / 2) as u32,
            });
            fence(Ordering::SeqCst);
            outb(self.bus_master + PO_LVI, self.next);
        }
        self.next = (self.next + 1) & RING_MASK;
        if !self.running && self.next == PREFILL {
            self.start();
        }
        Ok(bytes.len() as i64)
    }

    fn start(&mut self) {
        // Interrupt enables stay clear. Userspace polls DMA progress with PIT sleeps.
        unsafe { outb(self.bus_master + PO_CONTROL, RUN) };
        self.running = true;
    }

    fn drain(&mut self) -> Result<i64, i64> {
        if !self.running {
            if self.next == 0 {
                return Ok(0);
            }
            self.start();
        }
        if self.halted()? { Ok(0) } else { Err(AGAIN) }
    }

    fn stop(self) {
        unsafe {
            outb(self.bus_master + PO_CONTROL, 0);
            outw(self.bus_master + PO_STATUS, STATUS_ACK);
        }
    }
}

fn wait_for(ready: impl Fn() -> bool) -> Result<(), i64> {
    for _ in 0..10_000 {
        if ready() {
            return Ok(());
        }
        spin_loop();
    }
    Err(DEVICE_ERROR)
}

struct AudioState {
    busy: AtomicBool,
    playback: UnsafeCell<Option<Playback>>,
}

// Only the BSP calls the driver. The guard asserts exclusive access for
// syscall dispatch and cleanup after returning from ring 3.
unsafe impl Sync for AudioState {}

static STATE: AudioState = AudioState {
    busy: AtomicBool::new(false),
    playback: UnsafeCell::new(None),
};

fn with_playback<T>(f: impl FnOnce(&mut Option<Playback>) -> T) -> T {
    assert!(!STATE.busy.swap(true, Ordering::Acquire));
    let result = f(unsafe { &mut *STATE.playback.get() });
    STATE.busy.store(false, Ordering::Release);
    result
}

fn stop(playback: &mut Option<Playback>) {
    if let Some(stream) = playback.take() {
        stream.stop();
    }
}

pub(crate) fn reset_process(owner: u32) {
    with_playback(|playback| {
        if playback
            .as_ref()
            .is_some_and(|stream| stream.owner == owner)
        {
            stop(playback);
        }
    });
}

pub(crate) fn syscall(owner: u32, number: u64, address: u64, length: u64) -> i64 {
    with_playback(|playback| dispatch(playback, owner, number, address, length))
        .unwrap_or_else(|error| error)
}

fn dispatch(
    playback: &mut Option<Playback>,
    owner: u32,
    number: u64,
    address: u64,
    length: u64,
) -> Result<i64, i64> {
    if number != abi::START
        && playback
            .as_ref()
            .is_some_and(|stream| stream.owner != owner)
    {
        return Err(-13);
    }
    match number {
        abi::START => {
            if playback.is_some() {
                return Err(-16);
            }
            let rate = match address {
                0 => abi::MAX_SAMPLE_RATE as u16,
                rate if (u64::from(abi::MIN_SAMPLE_RATE)..=u64::from(abi::MAX_SAMPLE_RATE))
                    .contains(&rate) =>
                {
                    rate as u16
                }
                _ => return Err(-22),
            };
            *playback = Some(Playback::open(rate, owner)?);
            Ok(0)
        }
        abi::QUEUE => {
            let stream = playback.as_mut().ok_or(-9i64)?;
            if length == 0
                || length > abi::BLOCK_BYTES as u64
                || !length.is_multiple_of(abi::FRAME_BYTES as u64)
            {
                return Err(-22);
            }
            if !vm::user_buffer(address, length, false) {
                return Err(-14);
            }
            stream.queue(unsafe { slice::from_raw_parts(address as *const u8, length as usize) })
        }
        abi::DRAIN => playback.as_mut().ok_or(-9i64)?.drain(),
        abi::STOP => {
            stop(playback);
            Ok(0)
        }
        _ => Err(-38),
    }
}
