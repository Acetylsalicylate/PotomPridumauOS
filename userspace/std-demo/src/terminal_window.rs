use std::collections::VecDeque;
use std::io;
use std::os::potompridumau::terminal;

use crate::graphics::{Canvas, Rect};

const COLUMNS: usize = 49;
const ROWS: usize = 13;
const HISTORY: usize = 128;
const CELL_WIDTH: u16 = 12;
const CELL_HEIGHT: u16 = 16;
const PADDING: u16 = 12;
pub const WIDTH: u16 = COLUMNS as u16 * CELL_WIDTH + 2 * PADDING;
pub const HEIGHT: u16 = ROWS as u16 * CELL_HEIGHT + 2 * PADDING;

pub const MIN_WIDTH: u16 = WIDTH / 2 + PADDING;
pub const MIN_HEIGHT: u16 = HEIGHT / 2 + PADDING;

struct Screen {
    cells: [[char; COLUMNS]; ROWS],
    row: usize,
    column: usize,
    cursor: bool,
}

impl Screen {
    fn new() -> Self {
        Self {
            cells: [[' '; COLUMNS]; ROWS],
            row: 0,
            column: 0,
            cursor: true,
        }
    }

    fn character(&mut self, character: char) {
        match character {
            '\r' => self.column = 0,
            '\n' if self.row + 1 < ROWS => self.row += 1,
            ch if !ch.is_control() && self.column < COLUMNS => {
                self.cells[self.row][self.column] = ch;
                self.column += 1;
            }
            _ => {}
        }
    }

    fn control(&mut self, parameters: &[u8], command: u8) {
        match (parameters, command) {
            ([b'2'], b'J') => self.cells.fill([' '; COLUMNS]),
            ([] | [b'0'], b'K') => self.cells[self.row][self.column..].fill(' '),
            (b"?25", b'h' | b'l') => self.cursor = command == b'h',
            (_, b'H' | b'f') => {
                let mut values = parameters.split(|&byte| byte == b';');
                let coordinate = |value: Option<&[u8]>, max| {
                    value
                        .and_then(|bytes| std::str::from_utf8(bytes).ok())
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(1)
                        .saturating_sub(1)
                        .min(max)
                };
                self.row = coordinate(values.next(), ROWS - 1);
                self.column = coordinate(values.next(), COLUMNS - 1);
            }
            _ => {}
        }
    }
}

#[derive(Default)]
enum Escape {
    #[default]
    Text,
    Start,
    Sequence(Vec<u8>),
}

pub struct Terminal {
    // Keep hard line breaks so resizing never loses text at soft wraps.
    lines: VecDeque<Vec<char>>,
    columns: usize,
    rows: usize,
    column: usize,
    scroll: usize,
    input: VecDeque<u8>,
    escape: Escape,
    screen: Option<Screen>,
    utf8: [u8; 4],
    utf8_len: usize,
}

impl Terminal {
    pub fn new() -> Self {
        let mut terminal = Self {
            lines: VecDeque::new(),
            columns: COLUMNS,
            rows: ROWS,
            column: 0,
            scroll: 0,
            input: VecDeque::new(),
            escape: Escape::Text,
            screen: None,
            utf8: [0; 4],
            utf8_len: 0,
        };
        terminal.newline();
        terminal
    }

    pub fn resize(&mut self, area: Rect) {
        self.columns = usize::from((area.width - 2 * PADDING) / CELL_WIDTH);
        self.rows = usize::from((area.height - 2 * PADDING) / CELL_HEIGHT);
        self.scroll(0);
    }

    pub fn page(&mut self, direction: i32) {
        self.scroll(direction * (self.rows as i32 - 1));
    }

    fn visual_rows(&self) -> usize {
        self.lines
            .iter()
            .map(|line| line.len().div_ceil(self.columns).max(1))
            .sum()
    }

    fn newline(&mut self) {
        if self.lines.len() == HISTORY {
            self.lines.pop_front();
        }
        self.lines.push_back(Vec::new());
        self.column = 0;
        if self.scroll != 0 {
            self.scroll(1);
        }
    }

    fn put(&mut self, character: char) {
        let line = self.lines.back_mut().unwrap();
        if self.column == line.len() {
            // Bound output from programs that never emit a newline.
            if line.len() == HISTORY * COLUMNS {
                line.drain(..self.columns);
                self.column -= self.columns;
            }
            line.push(character);
        } else {
            line[self.column] = character;
        }
        self.column += 1;
        if self.scroll != 0 && self.column > 1 && (self.column - 1) % self.columns == 0 {
            self.scroll(1);
        }
    }

    fn output_byte(&mut self, byte: u8) {
        match &mut self.escape {
            Escape::Text if byte == 0x1b => {
                if self.utf8_len != 0 {
                    self.utf8_len = 0;
                    self.character('�');
                }
                self.escape = Escape::Start;
            }
            Escape::Text => self.utf8_byte(byte),
            Escape::Start if byte == b'[' => self.escape = Escape::Sequence(Vec::new()),
            Escape::Start => {
                self.escape = Escape::Text;
                self.utf8_byte(byte);
            }
            Escape::Sequence(parameters) if (0x40..=0x7e).contains(&byte) => {
                match (&parameters[..], byte) {
                    (b"?1049", b'h') => self.screen = Some(Screen::new()),
                    (b"?1049", b'l') => self.screen = None,
                    _ => {
                        if let Some(screen) = &mut self.screen {
                            screen.control(parameters, byte);
                        }
                    }
                }
                self.escape = Escape::Text;
            }
            Escape::Sequence(parameters) if parameters.len() < 24 => parameters.push(byte),
            Escape::Sequence(_) => self.escape = Escape::Text,
        }
    }

    fn utf8_byte(&mut self, byte: u8) {
        if self.utf8_len != 0 && byte & 0xc0 != 0x80 {
            self.utf8_len = 0;
            self.character('�');
        }
        self.utf8[self.utf8_len] = byte;
        self.utf8_len += 1;
        match std::str::from_utf8(&self.utf8[..self.utf8_len]) {
            Ok(text) => {
                let character = text.chars().next().unwrap();
                self.utf8_len = 0;
                self.character(character);
            }
            Err(error) if error.error_len().is_none() && self.utf8_len < 4 => {}
            Err(_) => {
                self.utf8_len = 0;
                self.character('�');
            }
        }
    }

    fn character(&mut self, character: char) {
        if let Some(screen) = &mut self.screen {
            screen.character(character);
            return;
        }
        match character {
            '\n' => self.newline(),
            '\r' => self.column = 0,
            '\x08' if self.column != 0 => self.column -= 1,
            '\t' => {
                for _ in 0..4 - self.column % 4 {
                    self.put(' ');
                }
            }
            ch if !ch.is_control() => self.put(ch),
            _ => {}
        }
    }

    pub fn read(&mut self) -> io::Result<bool> {
        let mut bytes = [0; 4096];
        let count = terminal::output(&mut bytes)?;
        for &byte in &bytes[..count] {
            self.output_byte(byte);
        }
        Ok(count != 0)
    }

    pub fn fullscreen(&self) -> bool {
        self.screen.is_some()
    }

    pub fn application_key(&mut self, code: u16, text: Option<char>) {
        let mut encoded = [0; 4];
        let sequence: &[u8] = match code {
            0x01 => b"\x1b",
            0x148 => b"\x1b[A",
            0x150 => b"\x1b[B",
            0x14d => b"\x1b[C",
            0x14b => b"\x1b[D",
            0x147 => b"\x1b[H",
            0x14f => b"\x1b[F",
            0x153 => b"\x1b[3~",
            0x149 => b"\x1b[5~",
            0x151 => b"\x1b[6~",
            _ => match text {
                Some(ch) => ch.encode_utf8(&mut encoded).as_bytes(),
                None => return,
            },
        };
        if self.input.len() + sequence.len() <= 4096 {
            self.input.extend(sequence);
        }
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

    pub fn key(&mut self, character: char) {
        let mut bytes = [0; 4];
        let bytes = character.encode_utf8(&mut bytes).as_bytes();
        if self.input.len() + bytes.len() <= 4096 {
            self.input.extend(bytes);
        }
        self.scroll = 0;
    }

    pub fn scroll(&mut self, rows: i32) {
        self.scroll = self
            .scroll
            .saturating_add_signed(rows as isize)
            .min(self.visual_rows().saturating_sub(self.rows));
    }

    pub fn paint(&self, canvas: &mut Canvas<'_>, area: Rect, focused: bool) {
        canvas.fill(area, 0x0d1926);
        // Transient window bounds can be smaller than the logical terminal grid.
        let available = area.width.saturating_sub(2 * PADDING);
        let space = area.height.saturating_sub(2 * PADDING);
        if let Some(screen) = &self.screen {
            // Alternate-screen programs expect a fixed 49x13 TTY.
            let scale = if area.width >= WIDTH && area.height >= HEIGHT {
                2
            } else {
                1
            };
            let cell_width = CELL_WIDTH * scale / 2;
            let cell_height = CELL_HEIGHT * scale / 2;
            let columns = usize::from(available / cell_width);
            let rows = usize::from(space / cell_height);
            for (row, line) in screen.cells.iter().take(rows).enumerate() {
                let text: String = line.iter().take(columns).collect();
                canvas.text(
                    area.x + PADDING,
                    area.y + PADDING + row as u16 * cell_height,
                    text.trim_end(),
                    scale,
                    0xdceadc,
                );
            }
            if focused && screen.cursor && screen.column < columns.min(COLUMNS) && screen.row < rows
            {
                canvas.fill(
                    Rect::new(
                        area.x + PADDING + screen.column as u16 * cell_width,
                        area.y + PADDING + (screen.row as u16 + 1) * cell_height - 2,
                        cell_width - 2,
                        2,
                    ),
                    0x86dba9,
                );
            }
            return;
        }
        let columns = self.columns.min(usize::from(available / CELL_WIDTH));
        let total = self.visual_rows();
        let end = total.saturating_sub(self.scroll);
        let start = end.saturating_sub(self.rows);
        let mut base = 0;
        for (index, line) in self.lines.iter().enumerate() {
            let count = line.len().div_ceil(self.columns).max(1);
            for part in start.saturating_sub(base)..count.min(end.saturating_sub(base)) {
                if base + part - start >= usize::from(space / CELL_HEIGHT) {
                    return;
                }
                let y = area.y + PADDING + (base + part - start) as u16 * CELL_HEIGHT;
                if u32::from(y) >= canvas.area.bottom()
                    || u32::from(y + CELL_HEIGHT) <= u32::from(canvas.area.y)
                {
                    continue;
                }
                let offset = part * self.columns;
                let text: String = line[offset..line.len().min(offset + columns)]
                    .iter()
                    .collect();
                canvas.text(area.x + PADDING, y, text.trim_end(), 2, 0xdceadc);
                if focused
                    && self.column % self.columns < columns
                    && self.scroll == 0
                    && index + 1 == self.lines.len()
                    && self.column / self.columns == part
                {
                    let x = area.x + PADDING + (self.column % self.columns) as u16 * CELL_WIDTH;
                    canvas.fill(
                        Rect::new(x, y + CELL_HEIGHT - 2, CELL_WIDTH - 2, 2),
                        0x86dba9,
                    );
                }
            }
            base += count;
        }
    }
}
