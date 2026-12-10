use std::io;
use std::os::potompridumau::{self as os, ipc};
use std::time::Duration;

pub const WIDTH: i32 = 144;
pub const HEIGHT: i32 = 84;
pub const PIXELS: usize = (WIDTH * HEIGHT) as usize;
const ROW_BYTES: usize = WIDTH as usize * 4;
const TILE_ROWS: usize = 6;
const TILE: u8 = 1;
const _: () = assert!(HEIGHT as usize % TILE_ROWS == 0);
const _: () = assert!(2 + ROW_BYTES * TILE_ROWS <= ipc::MAX_MESSAGE_BYTES);

#[derive(Clone, Copy)]
pub enum Input {
    Key {
        code: u16,
        pressed: bool,
    },
    Pointer {
        x: u8,
        y: u8,
        buttons: u8,
        wheel: i8,
    },
    Close,
}

impl Input {
    pub fn send(self, pid: u32) -> io::Result<()> {
        match self {
            Self::Key { code, pressed } => {
                let [low, high] = code.to_le_bytes();
                ipc::send(pid, &[2, low, high, u8::from(pressed)])
            }
            Self::Pointer {
                x,
                y,
                buttons,
                wheel,
            } => ipc::send(pid, &[3, x, y, buttons, wheel as u8]),
            Self::Close => ipc::send(pid, &[4]),
        }
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        match bytes {
            [2, low, high, pressed @ (0 | 1)] => Some(Self::Key {
                code: u16::from_le_bytes([*low, *high]),
                pressed: *pressed != 0,
            }),
            [3, x, y, buttons, wheel] => Some(Self::Pointer {
                x: *x,
                y: *y,
                buttons: *buttons,
                wheel: *wheel as i8,
            }),
            [4] => Some(Self::Close),
            _ => None,
        }
    }
}

pub struct Client {
    compositor: u32,
}

impl Client {
    pub fn connect() -> io::Result<Self> {
        let compositor = os::parent_pid()?.ok_or_else(|| io::Error::from_raw_os_error(3))?;
        Ok(Self { compositor })
    }

    pub fn draw(&self, pixels: &[u32]) -> io::Result<()> {
        assert_eq!(pixels.len(), PIXELS);
        let mut packet = [0; 2 + ROW_BYTES * TILE_ROWS];
        packet[0] = TILE;
        for (tile, pixels) in pixels.chunks_exact(WIDTH as usize * TILE_ROWS).enumerate() {
            packet[1] = (tile * TILE_ROWS) as u8;
            for (pixel, destination) in pixels.iter().zip(packet[2..].chunks_exact_mut(4)) {
                destination.copy_from_slice(&pixel.to_le_bytes());
            }
            loop {
                match ipc::send(self.compositor, &packet) {
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(8));
                    }
                    result => {
                        result?;
                        break;
                    }
                }
            }
        }
        Ok(())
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
                && let Some(input) = Input::decode(&buffer[..length])
            {
                return Ok(Some(input));
            }
        }
    }
}

pub struct Surface {
    pub pixels: Vec<u32>,
    staging: Vec<u32>,
    next_row: usize,
}

impl Surface {
    pub fn new(background: u32) -> Self {
        Self {
            pixels: vec![background; PIXELS],
            staging: vec![0; PIXELS],
            next_row: 0,
        }
    }

    /// Publish only after receiving all tiles for a frame in order.
    pub fn receive(&mut self, bytes: &[u8]) -> bool {
        let [TILE, row, body @ ..] = bytes else {
            return false;
        };
        let row = usize::from(*row);
        if body.len() != ROW_BYTES * TILE_ROWS
            || row + TILE_ROWS > HEIGHT as usize
            || (row != 0 && row != self.next_row)
        {
            return false;
        }
        let start = row * WIDTH as usize;
        for (pixel, bytes) in self.staging[start..].iter_mut().zip(body.chunks_exact(4)) {
            *pixel = u32::from_le_bytes(bytes.try_into().unwrap());
        }
        self.next_row = row + TILE_ROWS;
        if self.next_row != HEIGHT as usize {
            return false;
        }
        self.next_row = 0;
        std::mem::swap(&mut self.pixels, &mut self.staging);
        true
    }
}
