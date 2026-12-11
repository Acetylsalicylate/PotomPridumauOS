//! Playback ownership and the PCM syscall ABI shared by the audio drivers.
use core::cell::UnsafeCell;
use core::slice;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::{ac97, audio_abi as abi, usb, vm};

enum Device {
    Usb(usb::AudioOutput, u16),
    Ac97(ac97::Playback),
}

struct Playback {
    owner: u32,
    device: Device,
}

impl Playback {
    fn queue(&mut self, bytes: &[u8]) -> Result<i64, i64> {
        match &mut self.device {
            Device::Usb(output, rate) => output.write(*rate, Some(bytes)),
            Device::Ac97(output) => output.queue(bytes),
        }
    }

    fn drain(&mut self) -> Result<i64, i64> {
        match &mut self.device {
            Device::Usb(output, rate) => output.write(*rate, None),
            Device::Ac97(output) => output.drain(),
        }
    }

    fn stop(self) {
        match self.device {
            Device::Usb(output, _) => output.stop(),
            Device::Ac97(output) => output.stop(),
        }
    }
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
            let device = match usb::AudioOutput::find() {
                Some(output) => Device::Usb(output, rate),
                None => Device::Ac97(ac97::Playback::open(rate)?),
            };
            *playback = Some(Playback { owner, device });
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
