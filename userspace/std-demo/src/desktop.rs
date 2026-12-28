//! Window IPC. Frame pixels live in a shared mapping; IPC carries notifications and input.
use std::io;
use std::os::potompridumau::{self as os, gui, ipc};
use std::sync::atomic::{AtomicU32, Ordering, fence};
use std::time::Duration;

pub use potom_gui_toolkit::widgets::Event as Input;

pub const WIDTH: u16 = 144;
pub const HEIGHT: u16 = 84;
pub const PIXELS: usize = WIDTH as usize * HEIGHT as usize;
const SURFACE_BYTES: usize = (1 + PIXELS) * size_of::<AtomicU32>();
// Terminal -> compositor: opcode, fullscreen flag, absolute UTF-8 file path.
pub const PLAY_VIDEO: u8 = 7;
const FRAME: [u8; 1] = [1];

pub fn send_input(input: Input, pid: u32) -> io::Result<()> {
    match input {
        Input::Key {
            code,
            pressed,
            text,
        } => {
            let [a, b] = code.to_le_bytes();
            let [c, d, e, f] = text.map_or(0, u32::from).to_le_bytes();
            ipc::send(pid, &[2, a, b, u8::from(pressed), c, d, e, f])
        }
        Input::Pointer {
            x,
            y,
            buttons,
            wheel,
        } => {
            let [a, b] = x.to_le_bytes();
            let [c, d] = y.to_le_bytes();
            ipc::send(pid, &[3, a, b, c, d, buttons, wheel as u8])
        }
        Input::Close => ipc::send(pid, &[4]),
    }
}

fn decode(bytes: &[u8]) -> Option<Input> {
    match *bytes {
        [2, a, b, pressed @ (0 | 1), c, d, e, f] => {
            let scalar = u32::from_le_bytes([c, d, e, f]);
            Some(Input::Key {
                code: u16::from_le_bytes([a, b]),
                pressed: pressed != 0,
                text: if scalar == 0 {
                    None
                } else {
                    Some(char::from_u32(scalar)?)
                },
            })
        }
        [3, a, b, c, d, buttons, wheel] => Some(Input::Pointer {
            x: u16::from_le_bytes([a, b]),
            y: u16::from_le_bytes([c, d]),
            buttons,
            wheel: wheel as i8,
        }),
        [4] => Some(Input::Close),
        _ => None,
    }
}

pub struct Client {
    compositor: u32,
    address: usize,
}

impl Client {
    pub fn connect() -> io::Result<Self> {
        let compositor = os::parent_pid()?.ok_or_else(|| io::Error::from_raw_os_error(3))?;
        let address = gui::shared_create(SURFACE_BYTES)?;
        Ok(Self {
            compositor,
            address,
        })
    }

    pub fn draw(&self, pixels: &[u32]) -> io::Result<()> {
        assert_eq!(pixels.len(), PIXELS);
        // The kernel supplies an aligned, zero-filled mapping that only this
        // task writes. Atomic pixels let the compositor discard racing reads.
        let shared =
            unsafe { std::slice::from_raw_parts(self.address as *const AtomicU32, PIXELS + 1) };
        shared[0].fetch_add(1, Ordering::SeqCst);
        for (slot, &pixel) in shared[1..].iter().zip(pixels) {
            slot.store(pixel, Ordering::Relaxed);
        }
        shared[0].fetch_add(1, Ordering::Release);
        loop {
            match ipc::send(self.compositor, &FRAME) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(8));
                }
                result => return result,
            }
        }
    }

    pub fn input(&self, blocking: bool) -> io::Result<Option<Input>> {
        let mut buffer = [0; ipc::MAX_MESSAGE_BYTES];
        loop {
            let message = if blocking {
                Some(ipc::receive(&mut buffer)?)
            } else {
                ipc::try_receive(&mut buffer)?
            };
            let Some((sender, length)) = message else {
                return Ok(None);
            };
            if sender == self.compositor
                && let Some(input) = decode(&buffer[..length])
            {
                return Ok(Some(input));
            }
        }
    }
}

pub struct Surface {
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<u32>,
    staging: Vec<u32>,
    sequence: u32,
}

impl Surface {
    pub fn new(background: u32, width: u16, height: u16) -> Self {
        Self {
            width,
            height,
            pixels: vec![background; width as usize * height as usize],
            staging: vec![0; width as usize * height as usize],
            sequence: 0,
        }
    }

    pub fn receive(&mut self, sender: u32, bytes: &[u8]) -> bool {
        if bytes != FRAME {
            return false;
        }
        let Ok(address) = gui::shared_lookup(sender, (self.pixels.len() + 1) * 4) else {
            return false;
        };
        // The read-only alias is kept alive by the kernel until this task
        // reaps the sender. No reference escapes this call.
        let shared = unsafe {
            std::slice::from_raw_parts(address as *const AtomicU32, self.pixels.len() + 1)
        };
        let sequence = shared[0].load(Ordering::Acquire);
        if sequence % 2 != 0 || sequence == self.sequence {
            return false;
        }
        for (pixel, slot) in self.staging.iter_mut().zip(&shared[1..]) {
            *pixel = slot.load(Ordering::Relaxed);
        }
        fence(Ordering::SeqCst);
        if sequence != shared[0].load(Ordering::Relaxed) {
            return false;
        }
        self.sequence = sequence;
        std::mem::swap(&mut self.pixels, &mut self.staging);
        true
    }
}
