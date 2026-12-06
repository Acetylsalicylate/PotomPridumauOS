use crate::io::{inb, outb};
use core::arch::asm;
use core::cell::UnsafeCell;
use core::fmt::{self, Write};
use core::hint::spin_loop;
use core::sync::atomic::{AtomicBool, Ordering};

pub const VGA_WIDTH: usize = 80;
pub const VGA_HEIGHT: usize = 25;
pub const VGA_BUFFER: *mut u16 = 0xB8000 as *mut u16;
const HISTORY_CAPACITY: usize = 256;
const DEFAULT_ENTRY: u16 = 0x0720;
const INTERRUPT_FLAG: usize = 1 << 9;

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

pub struct EmergencyWriter {
    row: usize,
    col: usize,
    color: ColorCode,
}

impl EmergencyWriter {
    pub fn new(color: ColorCode) -> Self {
        let writer = Self {
            row: 0,
            col: 0,
            color,
        };
        writer.clear();
        writer
    }

    fn clear(&self) {
        let blank = self.entry(b' ');
        for index in 0..VGA_WIDTH * VGA_HEIGHT {
            unsafe {
                VGA_BUFFER.add(index).write_volatile(blank);
            }
        }
    }

    fn entry(&self, byte: u8) -> u16 {
        byte as u16 | ((self.color.0 as u16) << 8)
    }

    fn write_byte(&mut self, byte: u8) {
        match byte {
            b'\n' => {
                self.col = 0;
                if self.row + 1 < VGA_HEIGHT {
                    self.row += 1;
                } else {
                    for row in 0..VGA_HEIGHT - 1 {
                        for column in 0..VGA_WIDTH {
                            let entry = unsafe {
                                VGA_BUFFER
                                    .add((row + 1) * VGA_WIDTH + column)
                                    .read_volatile()
                            };
                            unsafe {
                                VGA_BUFFER
                                    .add(row * VGA_WIDTH + column)
                                    .write_volatile(entry);
                            }
                        }
                    }
                    self.clear_last_row();
                }
            }
            byte => {
                if self.col >= VGA_WIDTH {
                    self.write_byte(b'\n');
                }
                unsafe {
                    VGA_BUFFER
                        .add(self.row * VGA_WIDTH + self.col)
                        .write_volatile(self.entry(byte));
                }
                self.col += 1;
            }
        }
    }

    fn clear_last_row(&self) {
        let blank = self.entry(b' ');
        for column in 0..VGA_WIDTH {
            unsafe {
                VGA_BUFFER
                    .add((VGA_HEIGHT - 1) * VGA_WIDTH + column)
                    .write_volatile(blank);
            }
        }
    }
}

struct ConsoleBuffer {
    live: [[u16; VGA_WIDTH]; VGA_HEIGHT],
    history: [[u16; VGA_WIDTH]; HISTORY_CAPACITY],
    history_start: usize,
    history_len: usize,
    scroll_offset: usize,
}

impl ConsoleBuffer {
    const fn new() -> Self {
        Self {
            live: [[DEFAULT_ENTRY; VGA_WIDTH]; VGA_HEIGHT],
            history: [[DEFAULT_ENTRY; VGA_WIDTH]; HISTORY_CAPACITY],
            history_start: 0,
            history_len: 0,
            scroll_offset: 0,
        }
    }
}

struct SharedConsole(UnsafeCell<ConsoleBuffer>);

unsafe impl Sync for SharedConsole {}

static CONSOLE: SharedConsole = SharedConsole(UnsafeCell::new(ConsoleBuffer::new()));
static CONSOLE_LOCKED: AtomicBool = AtomicBool::new(false);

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

    pub const fn at(mut row: usize, mut col: usize, color: ColorCode) -> Self {
        if row >= VGA_HEIGHT {
            row = VGA_HEIGHT - 1;
        }
        if col > VGA_WIDTH {
            col = VGA_WIDTH;
        }
        Self { row, col, color }
    }

    pub fn set_color(&mut self, fg: Color, bg: Color) {
        self.color = ColorCode::new(fg, bg);
    }

    pub fn clear(&mut self) {
        let _lock = ConsoleLock::acquire();
        let state = unsafe { &mut *CONSOLE.0.get() };
        let blank = self.vga_entry(b' ');
        state.live.fill([blank; VGA_WIDTH]);
        state.history_start = 0;
        state.history_len = 0;
        state.scroll_offset = 0;
        render(state);
        self.row = 0;
        self.col = 0;
    }

    pub fn vga_entry(&self, ch: u8) -> u16 {
        (ch as u16) | ((self.color.0 as u16) << 8)
    }

    pub fn scroll_history_up(&mut self, lines: usize) {
        let _lock = ConsoleLock::acquire();
        let state = unsafe { &mut *CONSOLE.0.get() };
        state.scroll_offset = state
            .history_len
            .min(state.scroll_offset.saturating_add(lines));
        render(state);
        if state.scroll_offset == 0 {
            show_cursor(self.row, self.col);
        } else {
            hide_cursor();
        }
    }

    pub fn scroll_history_down(&mut self, lines: usize) {
        let _lock = ConsoleLock::acquire();
        let state = unsafe { &mut *CONSOLE.0.get() };
        state.scroll_offset = state.scroll_offset.saturating_sub(lines);
        render(state);
        if state.scroll_offset == 0 {
            show_cursor(self.row, self.col);
        } else {
            hide_cursor();
        }
    }

    pub fn write_byte(&mut self, byte: u8) {
        let _lock = ConsoleLock::acquire();
        let state = unsafe { &mut *CONSOLE.0.get() };
        let was_scrolled = state.scroll_offset != 0;
        state.scroll_offset = 0;
        let mut redraw = was_scrolled;
        let mut changed_cell = None;

        match byte {
            b'\n' => {
                self.col = 0;
                if self.row + 1 < VGA_HEIGHT {
                    self.row += 1;
                } else {
                    scroll_live(state, self.vga_entry(b' '));
                    redraw = true;
                }
            }
            b'\r' => self.col = 2,
            0x08 => {
                if self.col > 0 {
                    self.col -= 1;
                    let blank = self.vga_entry(b' ');
                    state.live[self.row][self.col] = blank;
                    changed_cell = Some((self.row, self.col, blank));
                }
            }
            byte => {
                if self.col >= VGA_WIDTH {
                    self.col = 0;
                    if self.row + 1 < VGA_HEIGHT {
                        self.row += 1;
                    } else {
                        scroll_live(state, self.vga_entry(b' '));
                        redraw = true;
                    }
                }
                let entry = self.vga_entry(byte);
                state.live[self.row][self.col] = entry;
                changed_cell = Some((self.row, self.col, entry));
                self.col += 1;
            }
        }

        if redraw {
            render(state);
        } else if let Some((row, column, entry)) = changed_cell {
            unsafe {
                VGA_BUFFER
                    .add(row * VGA_WIDTH + column)
                    .write_volatile(entry);
            }
        }
        if was_scrolled {
            show_cursor(self.row, self.col);
        }
    }

    /// Update the hardware cursor position
    pub fn update_cursor(&self) {
        let _lock = ConsoleLock::acquire();
        let state = unsafe { &*CONSOLE.0.get() };
        if state.scroll_offset == 0 {
            show_cursor(self.row, self.col);
        } else {
            hide_cursor();
        }
    }

    /// Enable the VGA hardware cursor (underline style)
    pub fn enable_cursor(&self) {
        show_cursor(self.row, self.col);
    }
}

fn scroll_live(state: &mut ConsoleBuffer, blank: u16) {
    let oldest = if state.history_len < HISTORY_CAPACITY {
        let index = (state.history_start + state.history_len) % HISTORY_CAPACITY;
        state.history_len += 1;
        index
    } else {
        let index = state.history_start;
        state.history_start = (state.history_start + 1) % HISTORY_CAPACITY;
        index
    };
    state.history[oldest] = state.live[0];
    for row in 0..VGA_HEIGHT - 1 {
        state.live[row] = state.live[row + 1];
    }
    state.live[VGA_HEIGHT - 1] = [blank; VGA_WIDTH];
    state.scroll_offset = 0;
}

fn render(state: &ConsoleBuffer) {
    let first_line = state.history_len - state.scroll_offset;
    for row in 0..VGA_HEIGHT {
        let line = first_line + row;
        for column in 0..VGA_WIDTH {
            let entry = if line < state.history_len {
                state.history[(state.history_start + line) % HISTORY_CAPACITY][column]
            } else {
                state.live[line - state.history_len][column]
            };
            unsafe {
                VGA_BUFFER
                    .add(row * VGA_WIDTH + column)
                    .write_volatile(entry);
            }
        }
    }
}

fn show_cursor(row: usize, col: usize) {
    let position = (row * VGA_WIDTH + col.min(VGA_WIDTH - 1)) as u16;
    unsafe {
        outb(0x3D4, 0x0A);
        let start = inb(0x3D5);
        outb(0x3D5, start & !0x20);
        outb(0x3D4, 0x0B);
        let end = inb(0x3D5);
        outb(0x3D5, (end & 0xE0) | 15);
        outb(0x3D4, 14);
        outb(0x3D5, (position >> 8) as u8);
        outb(0x3D4, 15);
        outb(0x3D5, position as u8);
    }
}

fn hide_cursor() {
    unsafe {
        outb(0x3D4, 0x0A);
        let start = inb(0x3D5);
        outb(0x3D5, start | 0x20);
    }
}

struct ConsoleLock {
    restore_interrupts: bool,
}

impl ConsoleLock {
    fn acquire() -> Self {
        let flags: usize;
        unsafe {
            asm!("pushfq", "pop {}", out(reg) flags, options(nomem));
            asm!("cli", options(nostack));
        }
        while CONSOLE_LOCKED
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            spin_loop();
        }
        Self {
            restore_interrupts: flags & INTERRUPT_FLAG != 0,
        }
    }
}

impl Drop for ConsoleLock {
    fn drop(&mut self) {
        CONSOLE_LOCKED.store(false, Ordering::Release);
        if self.restore_interrupts {
            unsafe { asm!("sti", options(nostack)) };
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

impl Write for EmergencyWriter {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            match byte {
                0x20..=0x7E | b'\n' => self.write_byte(byte),
                _ => self.write_byte(b'?'),
            }
        }
        Ok(())
    }
}
