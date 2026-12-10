use std::io;
use std::os::potompridumau::gui;

pub fn present(
    pixels: &mut Vec<u32>,
    screen: Rect,
    area: Rect,
    background: u32,
    paint: impl Fn(&mut Canvas<'_>),
) -> io::Result<()> {
    let Some(area) = screen.intersection(area) else {
        return Ok(());
    };
    let rows = (gui::MAX_BLIT_PIXELS / area.width as usize) as i32;
    for y in (area.y..area.y + area.height).step_by(rows as usize) {
        let height = rows.min(area.y + area.height - y);
        let stripe = Rect::new(area.x, y, area.width, height);
        pixels.resize((stripe.width * stripe.height) as usize, background);
        pixels.fill(background);
        paint(&mut Canvas {
            area: stripe,
            pixels,
        });
        gui::blit(
            stripe.x as u32,
            stripe.y as u32,
            stripe.width as u32,
            height as u32,
            pixels,
        )?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let width = (self.x + self.width).min(other.x + other.width) - x;
        let height = (self.y + self.height).min(other.y + other.height) - y;
        (width > 0 && height > 0).then_some(Self::new(x, y, width, height))
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }

    pub fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self::new(
            x,
            y,
            (self.x + self.width).max(other.x + other.width) - x,
            (self.y + self.height).max(other.y + other.height) - y,
        )
    }
}

pub struct Canvas<'a> {
    pub area: Rect,
    pub pixels: &'a mut [u32],
}

impl Canvas<'_> {
    pub fn fill(&mut self, rect: Rect, color: u32) {
        let Some(clipped) = self.area.intersection(rect) else {
            return;
        };
        let offset = clipped.x - self.area.x;
        for y in clipped.y - self.area.y..clipped.y - self.area.y + clipped.height {
            let start = (y * self.area.width + offset) as usize;
            self.pixels[start..start + clipped.width as usize].fill(color);
        }
    }

    pub fn text(&mut self, mut x: i32, y: i32, text: &str, scale: i32, color: u32) {
        if self
            .area
            .intersection(Rect::new(x, y, text.len() as i32 * 6 * scale, 7 * scale))
            .is_none()
        {
            return;
        }
        for byte in text.bytes() {
            let glyph = match byte {
                b'A'..=b'Z' => FONT[(byte - b'A') as usize],
                b'a'..=b'z' => LOWERCASE[(byte - b'a') as usize],
                b'0'..=b'9' => FONT[(byte - b'0') as usize + 26],
                b':' => [0, 4, 4, 0, 4, 4, 0],
                b';' => [0, 4, 4, 0, 4, 4, 8],
                b'.' => [0, 0, 0, 0, 0, 4, 4],
                b',' => [0, 0, 0, 0, 0, 4, 8],
                b'/' => [1, 1, 2, 4, 8, 16, 16],
                b'\\' => [16, 16, 8, 4, 2, 1, 1],
                b'>' => [16, 8, 4, 2, 4, 8, 16],
                b'<' => [1, 2, 4, 8, 4, 2, 1],
                b'-' => [0, 0, 0, 31, 0, 0, 0],
                b'_' => [0, 0, 0, 0, 0, 0, 31],
                b'|' => [4; 7],
                b'+' => [0, 4, 4, 31, 4, 4, 0],
                b'=' => [0, 0, 31, 0, 31, 0, 0],
                b'(' => [2, 4, 8, 8, 8, 4, 2],
                b')' => [8, 4, 2, 2, 2, 4, 8],
                b'[' => [14, 8, 8, 8, 8, 8, 14],
                b']' => [14, 2, 2, 2, 2, 2, 14],
                b'"' => [10, 10, 10, 0, 0, 0, 0],
                b'\'' => [4, 4, 4, 0, 0, 0, 0],
                b'!' => [4, 4, 4, 4, 4, 0, 4],
                b'%' => [25, 25, 2, 4, 8, 19, 19],
                b'*' => [0, 21, 14, 31, 14, 21, 0],
                b'~' => [0, 0, 9, 22, 0, 0, 0],
                b' ' => [0; 7],
                _ => [14, 17, 1, 2, 4, 0, 4],
            };
            for (row, bits) in glyph.into_iter().enumerate() {
                for column in 0..5 {
                    if bits & (16 >> column) != 0 {
                        self.fill(
                            Rect::new(x + column * scale, y + row as i32 * scale, scale, scale),
                            color,
                        );
                    }
                }
            }
            x += 6 * scale;
        }
    }

    pub fn surface(&mut self, rect: Rect, pixels: &[u32], scale: i32) {
        let Some(clipped) = self.area.intersection(rect) else {
            return;
        };
        let width = rect.width / scale;
        for y in clipped.y..clipped.y + clipped.height {
            let source_row = (y - rect.y) / scale * width;
            let destination_row = (y - self.area.y) * self.area.width;
            for x in clipped.x..clipped.x + clipped.width {
                let source = source_row + (x - rect.x) / scale;
                let destination = destination_row + x - self.area.x;
                self.pixels[destination as usize] = pixels[source as usize];
            }
        }
    }
}

pub fn pointer(canvas: &mut Canvas<'_>, cursor: Rect) {
    for row in 0..cursor.height {
        let width = (row + 1).min(cursor.width - (row - 10).max(0));
        canvas.fill(Rect::new(cursor.x, cursor.y + row, width, 1), 0x0a141a);
        if row > 1 && row < 13 {
            canvas.fill(
                Rect::new(cursor.x + 1, cursor.y + row, width - 2, 1),
                0xffffff,
            );
        }
    }
}

// Five columns by seven rows for ASCII A-Z and 0-9.
const FONT: [[u8; 7]; 36] = [
    [14, 17, 17, 31, 17, 17, 17],
    [30, 17, 17, 30, 17, 17, 30],
    [14, 17, 16, 16, 16, 17, 14],
    [30, 17, 17, 17, 17, 17, 30],
    [31, 16, 16, 30, 16, 16, 31],
    [31, 16, 16, 30, 16, 16, 16],
    [14, 17, 16, 23, 17, 17, 15],
    [17, 17, 17, 31, 17, 17, 17],
    [14, 4, 4, 4, 4, 4, 14],
    [7, 2, 2, 2, 18, 18, 12],
    [17, 18, 20, 24, 20, 18, 17],
    [16, 16, 16, 16, 16, 16, 31],
    [17, 27, 21, 21, 17, 17, 17],
    [17, 25, 21, 19, 17, 17, 17],
    [14, 17, 17, 17, 17, 17, 14],
    [30, 17, 17, 30, 16, 16, 16],
    [14, 17, 17, 17, 21, 18, 13],
    [30, 17, 17, 30, 20, 18, 17],
    [15, 16, 16, 14, 1, 1, 30],
    [31, 4, 4, 4, 4, 4, 4],
    [17, 17, 17, 17, 17, 17, 14],
    [17, 17, 17, 17, 17, 10, 4],
    [17, 17, 17, 21, 21, 21, 10],
    [17, 17, 10, 4, 10, 17, 17],
    [17, 17, 10, 4, 4, 4, 4],
    [31, 1, 2, 4, 8, 16, 31],
    [14, 17, 19, 21, 25, 17, 14],
    [4, 12, 4, 4, 4, 4, 14],
    [14, 17, 1, 2, 4, 8, 31],
    [30, 1, 1, 14, 1, 1, 30],
    [2, 6, 10, 18, 31, 2, 2],
    [31, 16, 16, 30, 1, 1, 30],
    [14, 16, 16, 30, 17, 17, 14],
    [31, 1, 2, 4, 8, 8, 8],
    [14, 17, 17, 14, 17, 17, 14],
    [14, 17, 17, 15, 1, 1, 14],
];

const LOWERCASE: [[u8; 7]; 26] = [
    [0, 0, 14, 1, 15, 17, 15],
    [16, 16, 22, 25, 17, 17, 30],
    [0, 0, 14, 17, 16, 17, 14],
    [1, 1, 13, 19, 17, 17, 15],
    [0, 0, 14, 17, 31, 16, 14],
    [6, 9, 8, 28, 8, 8, 8],
    [0, 0, 15, 17, 15, 1, 14],
    [16, 16, 22, 25, 17, 17, 17],
    [4, 0, 12, 4, 4, 4, 14],
    [2, 0, 6, 2, 2, 18, 12],
    [16, 16, 18, 20, 24, 20, 18],
    [12, 4, 4, 4, 4, 4, 14],
    [0, 0, 26, 21, 21, 21, 21],
    [0, 0, 22, 25, 17, 17, 17],
    [0, 0, 14, 17, 17, 17, 14],
    [0, 0, 30, 17, 30, 16, 16],
    [0, 0, 15, 17, 15, 1, 1],
    [0, 0, 22, 25, 16, 16, 16],
    [0, 0, 15, 16, 14, 1, 30],
    [8, 8, 28, 8, 8, 9, 6],
    [0, 0, 17, 17, 17, 19, 13],
    [0, 0, 17, 17, 17, 10, 4],
    [0, 0, 17, 21, 21, 21, 10],
    [0, 0, 17, 10, 4, 10, 17],
    [0, 0, 17, 17, 15, 1, 14],
    [0, 0, 31, 2, 4, 8, 31],
];
