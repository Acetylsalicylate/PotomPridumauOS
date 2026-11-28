use crate::io::{inb, outb};
use core::fmt::{self, Write};

pub const VGA_WIDTH: usize = 80;
pub const VGA_HEIGHT: usize = 25;
pub const VGA_BUFFER: *mut u16 = 0xB8000 as *mut u16;

#[allow(dead_code)]
#[repr(u8)]
#[derive(Clone, Copy)]
pub enum Color {
    Black = 0,
    Blue = 1,
    Green = 2,
    Cyan = 3,
    Red = 4,
    Magenta = 5,
    Brown = 6,
    LightGrey = 7,
    DarkGrey = 8,
    LightBlue = 9,
    LightGreen = 10,
    LightCyan = 11,
    LightRed = 12,
    Pink = 13,
    Yellow = 14,
    White = 15,
}

#[derive(Clone, Copy)]
pub struct ColorCode(u8);

impl ColorCode {
    pub const fn new(fg: Color, bg: Color) -> Self {
        Self(((bg as u8) << 4) | (fg as u8))
    }
}

pub struct VgaWriter {
    row: usize,
    col: usize,
    color: ColorCode,
}

impl VgaWriter {
    pub fn new() -> Self {
        let mut writer = Self {
            row: 0,
            col: 0,
            color: ColorCode::new(Color::LightGrey, Color::Black),
        };
        writer.clear();
        writer
    }

    pub const fn at(row: usize, col: usize, color: ColorCode) -> Self {
        Self { row, col, color }
    }

    pub fn set_color(&mut self, fg: Color, bg: Color) {
        self.color = ColorCode::new(fg, bg);
    }

    pub fn clear(&mut self) {
        let blank = self.vga_entry(b' ');
        for i in 0..(VGA_WIDTH * VGA_HEIGHT) {
            unsafe {
                VGA_BUFFER.add(i).write_volatile(blank);
            }
        }
        self.row = 0;
        self.col = 0;
    }

    pub fn vga_entry(&self, ch: u8) -> u16 {
        (ch as u16) | ((self.color.0 as u16) << 8)
    }

    pub fn new_line(&mut self) {
        self.col = 0;
        if self.row + 1 < VGA_HEIGHT {
            self.row += 1;
        } else {
            self.scroll();
        }
    }

    pub fn scroll(&mut self) {
        for y in 0..(VGA_HEIGHT - 1) {
            for x in 0..VGA_WIDTH {
                unsafe {
                    let val = VGA_BUFFER.add((y + 1) * VGA_WIDTH + x).read_volatile();
                    VGA_BUFFER.add(y * VGA_WIDTH + x).write_volatile(val);
                }
            }
        }
        let blank = self.vga_entry(b' ');
        for x in 0..VGA_WIDTH {
            unsafe {
                VGA_BUFFER
                    .add((VGA_HEIGHT - 1) * VGA_WIDTH + x)
                    .write_volatile(blank);
            }
        }
        self.row = VGA_HEIGHT - 1;
    }

    pub fn write_byte(&mut self, byte: u8) {
        match byte {
            b'\n' => self.new_line(),
            b'\r' => self.col = 2,
            0x08 => {
                // Backspace
                if self.col > 2 {
                    self.col -= 1;
                    let blank = self.vga_entry(b' ');
                    unsafe {
                        VGA_BUFFER
                            .add(self.row * VGA_WIDTH + self.col)
                            .write_volatile(blank);
                    }
                }
            }
            byte => {
                if self.col >= VGA_WIDTH {
                    self.new_line();
                }
                let entry = self.vga_entry(byte);
                unsafe {
                    VGA_BUFFER
                        .add(self.row * VGA_WIDTH + self.col)
                        .write_volatile(entry);
                }
                self.col += 1;
            }
        }
    }

    /// Update the hardware cursor position
    pub fn update_cursor(&self) {
        let pos = (self.row * VGA_WIDTH + self.col) as u16;
        unsafe {
            outb(0x3D4, 14);
            outb(0x3D5, (pos >> 8) as u8);
            outb(0x3D4, 15);
            outb(0x3D5, (pos & 0xFF) as u8);
        }
    }

    /// Enable the VGA hardware cursor (underline style)
    pub fn enable_cursor(&self) {
        unsafe {
            outb(0x3D4, 0x0A);
            let cur = inb(0x3D5);
            outb(0x3D5, (cur & 0xC0) | 13); // cursor start scanline
            outb(0x3D4, 0x0B);
            let cur = inb(0x3D5);
            outb(0x3D5, (cur & 0xE0) | 15); // cursor end scanline
        }
    }
}

impl Write for VgaWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            match byte {
                0x20..=0x7E | b'\n' | b'\r' | 0x08 => self.write_byte(byte),
                _ => self.write_byte(b'?'),
            }
        }
        Ok(())
    }
}