use std::collections::VecDeque;
use std::io;
use std::os::potompridumau::terminal;

use crate::graphics::{Canvas, Rect};

const COLUMNS: usize = 49;
const ROWS: usize = 13;
const HISTORY: usize = 128;
const CELL_WIDTH: i32 = 12;
const CELL_HEIGHT: i32 = 16;
const PADDING: i32 = 12;
pub const WIDTH: i32 = COLUMNS as i32 * CELL_WIDTH + 2 * PADDING;
pub const HEIGHT: i32 = ROWS as i32 * CELL_HEIGHT + 2 * PADDING;

struct Line {
    bytes: [u8; COLUMNS],
    wrapped: bool,
}

pub struct Terminal {
    lines: VecDeque<Line>,
    column: usize,
    scroll: usize,
    input: VecDeque<u8>,
}

impl Terminal {
    pub fn new() -> Self {
        let mut terminal = Self {
            lines: VecDeque::new(),
            column: 0,
            scroll: 0,
            input: VecDeque::new(),
        };
        terminal.newline(false);
        terminal
    }

    fn newline(&mut self, wrapped: bool) {
        if self.lines.len() == HISTORY {
            self.lines.pop_front();
        }
        self.lines.push_back(Line {
            bytes: [b' '; COLUMNS],
            wrapped,
        });
        self.column = 0;
        if self.scroll != 0 {
            self.scroll(1);
        }
    }

    fn put(&mut self, byte: u8) {
        if self.column == COLUMNS {
            self.newline(true);
        }
        self.lines.back_mut().unwrap().bytes[self.column] = byte;
        self.column += 1;
    }

    pub fn read(&mut self) -> io::Result<bool> {
        let mut bytes = [0; 4096];
        let count = terminal::output(&mut bytes)?;
        for &byte in &bytes[..count] {
            match byte {
                b'\n' => self.newline(false),
                b'\r' => self.column = 0,
                8 if self.column != 0 => self.column -= 1,
                8 if self.lines.len() > 1 && self.lines.back().unwrap().wrapped => {
                    self.lines.pop_back();
                    self.column = COLUMNS - 1;
                }
                b'\t' => {
                    for _ in 0..4 - self.column % 4 {
                        self.put(b' ');
                    }
                }
                b' '..=b'~' => self.put(byte),
                0x80..=0xff => self.put(b'?'),
                _ => {}
            }
        }
        Ok(count != 0)
    }

    pub fn flush(&mut self) -> io::Result<()> {
        if !self.input.is_empty() {
            match terminal::input(self.input.make_contiguous()) {
                Ok(count) => {
                    self.input.drain(..count);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::BrokenPipe
                    ) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub fn key(&mut self, byte: u8) {
        if self.input.len() < 4096 {
            self.input.push_back(byte);
        }
        self.scroll = 0;
    }

    pub fn scroll(&mut self, rows: i32) {
        self.scroll = self
            .scroll
            .saturating_add_signed(rows as isize)
            .min(self.lines.len().saturating_sub(ROWS));
    }

    pub fn paint(&self, canvas: &mut Canvas<'_>, area: Rect, focused: bool) {
        canvas.fill(area, 0x0d1926);
        let end = self.lines.len() - self.scroll;
        let start = end.saturating_sub(ROWS);
        for (row, line) in self.lines.range(start..end).enumerate() {
            let text = std::str::from_utf8(&line.bytes).unwrap();
            canvas.text(
                area.x + PADDING,
                area.y + PADDING + row as i32 * CELL_HEIGHT,
                text.trim_end(),
                2,
                0xdceadc,
            );
        }
        if focused && self.scroll == 0 && self.column < COLUMNS {
            canvas.fill(
                Rect::new(
                    area.x + PADDING + self.column as i32 * CELL_WIDTH,
                    area.y + PADDING + (end - start) as i32 * CELL_HEIGHT - 2,
                    CELL_WIDTH - 2,
                    2,
                ),
                0x86dba9,
            );
        }
    }
}
