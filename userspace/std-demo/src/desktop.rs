//! Window IPC. Frame pixels live in a shared mapping; IPC carries notifications and input.
use std::io;
use std::os::potompridumau::{self as os, gui, ipc};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering, fence};
use std::time::Duration;

pub use potom_gui_toolkit::widgets::Event as Input;

pub const WIDTH: u16 = 144;
pub const HEIGHT: u16 = 84;
pub const PIXELS: usize = WIDTH as usize * HEIGHT as usize;
pub const LARGE_WIDTH: u16 = 320;
pub const LARGE_HEIGHT: u16 = 192;
// Terminal -> compositor: opcode, fullscreen flag, absolute UTF-8 file path.
pub const PLAY_VIDEO: u8 = 7;
// Requests from Files or the terminal, forwarded only to the matching client.
pub const OPEN_FILE: u8 = 8;
pub const FILE_SAVED: u8 = 9;
pub const PLAYER: u8 = 3;
pub const FILES: u8 = 5;
pub const EDITOR: u8 = 6;
const FRAME: [u8; 1] = [1];

pub enum Message {
    Event(Input),
    Open(PathBuf),
    Saved(PathBuf),
}

pub fn request(packet: &[u8]) -> io::Result<()> {
    let pid = os::parent_pid()?.ok_or(io::ErrorKind::NotConnected)?;
    ipc::send(pid, packet)
}

pub fn request_file(target: u8, path: &Path) -> io::Result<()> {
    let mut bytes = vec![OPEN_FILE, target];
    bytes.extend_from_slice(path.to_str().ok_or(io::ErrorKind::InvalidInput)?.as_bytes());
    if bytes.len() > ipc::MAX_MESSAGE_BYTES {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    request(&bytes)
}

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
    pixels: usize,
}

impl Client {
    pub fn connect() -> io::Result<Self> {
        Self::with_size(WIDTH, HEIGHT)
    }

    pub fn with_size(width: u16, height: u16) -> io::Result<Self> {
        let pixels = width as usize * height as usize;
        let compositor = os::parent_pid()?.ok_or_else(|| io::Error::from_raw_os_error(3))?;
        let address = gui::shared_create((1 + pixels) * size_of::<AtomicU32>())?;
        Ok(Self {
            compositor,
            address,
            pixels,
        })
    }

    pub fn draw(&self, pixels: &[u32]) -> io::Result<()> {
        assert_eq!(pixels.len(), self.pixels);
        // The kernel supplies an aligned, zero-filled mapping that only this
        // task writes. Atomic pixels let the compositor discard racing reads.
        let shared = unsafe {
            std::slice::from_raw_parts(self.address as *const AtomicU32, self.pixels + 1)
        };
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
        loop {
            match self.message(blocking)? {
                Some(Message::Event(input)) => return Ok(Some(input)),
                None => return Ok(None),
                _ => {}
            }
        }
    }

    pub fn message(&self, blocking: bool) -> io::Result<Option<Message>> {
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
            if sender != self.compositor {
                continue;
            }
            let bytes = &buffer[..length];
            if let Some(input) = decode(bytes) {
                return Ok(Some(Message::Event(input)));
            }
            if let [kind @ (OPEN_FILE | FILE_SAVED), path @ ..] = bytes
                && let Ok(path) = std::str::from_utf8(path)
                && path.starts_with('/')
            {
                return Ok(Some(if *kind == OPEN_FILE {
                    Message::Open(path.into())
                } else {
                    Message::Saved(path.into())
                }));
            }
        }
    }
}

pub struct Surface {
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<u32>,
    sequence: u32,
}

impl Surface {
    pub fn new(background: u32, width: u16, height: u16) -> Self {
        Self {
            width,
            height,
            pixels: vec![background; width as usize * height as usize],
            sequence: 0,
        }
    }

    pub fn receive(&mut self, sender: u32, bytes: &[u8], staging: &mut [u32]) -> bool {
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
        // All windows are sampled serially. One scratch buffer fits in the
        // compositor heap even when Files, Editor, Tasks and Player coexist.
        let staging = &mut staging[..self.pixels.len()];
        for (pixel, slot) in staging.iter_mut().zip(&shared[1..]) {
            *pixel = slot.load(Ordering::Relaxed);
        }
        fence(Ordering::SeqCst);
        if sequence != shared[0].load(Ordering::Relaxed) {
            return false;
        }
        self.sequence = sequence;
        self.pixels.copy_from_slice(staging);
        true
    }
}
