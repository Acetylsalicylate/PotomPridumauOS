//! Drawing, layout and widgets for applications. No compositor or syscall dependency.
#![no_std]

extern crate alloc;

pub mod widgets;
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Rect {
    pub const fn new(x: u16, y: u16, width: u16, height: u16) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(self) -> u32 {
        u32::from(self.x) + u32::from(self.width)
    }

    pub fn bottom(self) -> u32 {
        u32::from(self.y) + u32::from(self.height)
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let width = self.right().min(other.right()).checked_sub(u32::from(x))?;
        let height = self
            .bottom()
            .min(other.bottom())
            .checked_sub(u32::from(y))?;
        (width != 0 && height != 0).then_some(Self::new(x, y, width as u16, height as u16))
    }

    pub fn contains(self, x: u16, y: u16) -> bool {
        x >= self.x && u32::from(x) < self.right() && y >= self.y && u32::from(y) < self.bottom()
    }

    pub fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self::new(
            x,
            y,
            (self.right().max(other.right()) - u32::from(x)).min(u32::from(u16::MAX)) as u16,
            (self.bottom().max(other.bottom()) - u32::from(y)).min(u32::from(u16::MAX)) as u16,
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
        for y in 0..usize::from(clipped.height) {
            let y = y + usize::from(clipped.y - self.area.y);
            let start = y * usize::from(self.area.width) + usize::from(offset);
            self.pixels[start..start + clipped.width as usize].fill(color);
        }
    }

    pub fn text(&mut self, mut x: u16, y: u16, text: &str, scale: u16, color: u32) {
        if scale == 0 || u32::from(x) >= self.area.right() || u32::from(y) >= self.area.bottom() {
            return;
        }
        for character in text.chars() {
            if u32::from(x) >= self.area.right() {
                break;
            }
            let byte = u8::try_from(character as u32).unwrap_or(0);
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
                _ => cyrillic(character).unwrap_or([14, 17, 1, 2, 4, 0, 4]),
            };
            for (row, bits) in glyph.into_iter().enumerate() {
                for column in 0u16..5 {
                    if bits & (16 >> column) != 0 {
                        self.fill(
                            Rect::new(
                                x.saturating_add(column.saturating_mul(scale)),
                                y.saturating_add((row as u16).saturating_mul(scale)),
                                scale,
                                scale,
                            ),
                            color,
                        );
                    }
                }
            }
            x = x.saturating_add(6u16.saturating_mul(scale));
        }
    }

    pub fn surface(&mut self, rect: Rect, pixels: &[u32], scale: u16) {
        if scale == 0 {
            return;
        }
        let Some(clipped) = self.area.intersection(rect) else {
            return;
        };
        let width = usize::from(rect.width.div_ceil(scale));
        let height = usize::from(rect.height.div_ceil(scale));
        if width * height > pixels.len() {
            return;
        }
        for row in 0..clipped.height {
            let y = u32::from(clipped.y) + u32::from(row);
            let source_row = ((y - u32::from(rect.y)) / u32::from(scale)) as usize * width;
            let destination_row =
                (y - u32::from(self.area.y)) as usize * usize::from(self.area.width);
            for column in 0..clipped.width {
                let x = u32::from(clipped.x) + u32::from(column);
                let source = source_row + ((x - u32::from(rect.x)) / u32::from(scale)) as usize;
                let destination = destination_row + (x - u32::from(self.area.x)) as usize;
                self.pixels[destination] = pixels[source];
            }
        }
    }

    /// Nearest-neighbour mapping in destination coordinates, including partial repaints.
    pub fn scaled_surface(&mut self, rect: Rect, pixels: &[u32], width: u16, height: u16) {
        let Some(clipped) = self.area.intersection(rect) else {
            return;
        };
        if width == 0 || height == 0 || usize::from(width) * usize::from(height) > pixels.len() {
            return;
        }
        for y in u32::from(clipped.y)..clipped.bottom() {
            let row = (y - u32::from(rect.y)) * u32::from(height) / u32::from(rect.height);
            let src = row as usize * usize::from(width);
            let dst = (y - u32::from(self.area.y)) as usize * usize::from(self.area.width)
                + usize::from(clipped.x - self.area.x);
            for column in 0..usize::from(clipped.width) {
                let x = usize::from(clipped.x - rect.x) + column;
                self.pixels[dst + column] =
                    pixels[src + x * usize::from(width) / usize::from(rect.width)];
            }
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

fn cyrillic(character: char) -> Option<[u8; 7]> {
    let lowercase = match character {
        'а' => Some(LOWERCASE[0]),
        'е' => Some(LOWERCASE[4]),
        'о' => Some(LOWERCASE[14]),
        'р' => Some(LOWERCASE[15]),
        'с' => Some(LOWERCASE[2]),
        'у' => Some(LOWERCASE[24]),
        'х' => Some(LOWERCASE[23]),
        'б' => Some([6, 8, 16, 30, 17, 17, 14]),
        'в' => Some([0, 0, 30, 17, 30, 17, 30]),
        'г' => Some([0, 0, 31, 16, 16, 16, 16]),
        'д' => Some([0, 0, 14, 10, 10, 31, 17]),
        'ё' => Some([10, 0, 14, 17, 31, 16, 14]),
        'ж' => Some([0, 0, 21, 14, 4, 14, 21]),
        'з' => Some([0, 0, 14, 1, 6, 1, 14]),
        'и' => Some([0, 0, 17, 19, 21, 25, 17]),
        'й' => Some([10, 4, 17, 19, 21, 25, 17]),
        'к' => Some([0, 0, 18, 20, 24, 20, 18]),
        'л' => Some([0, 0, 7, 9, 9, 9, 17]),
        'м' => Some([0, 0, 17, 27, 21, 17, 17]),
        'н' => Some([0, 0, 17, 17, 31, 17, 17]),
        'п' => Some([0, 0, 31, 17, 17, 17, 17]),
        'т' => Some([0, 0, 31, 4, 4, 4, 4]),
        'ф' => Some([4, 14, 21, 21, 14, 4, 4]),
        'ц' => Some([0, 0, 18, 18, 18, 31, 1]),
        'ч' => Some([0, 0, 17, 17, 15, 1, 1]),
        'ш' => Some([0, 0, 21, 21, 21, 21, 31]),
        'щ' => Some([0, 0, 21, 21, 21, 31, 1]),
        'ъ' => Some([0, 0, 24, 8, 14, 9, 14]),
        'ы' => Some([0, 0, 17, 17, 29, 21, 29]),
        'ь' => Some([0, 0, 16, 16, 30, 17, 30]),
        'э' => Some([0, 0, 14, 17, 7, 17, 14]),
        'ю' => Some([0, 0, 18, 21, 29, 21, 18]),
        'я' => Some([0, 0, 15, 17, 15, 5, 9]),
        _ => None,
    };
    if lowercase.is_some() {
        return lowercase;
    }
    let upper = character;
    Some(match upper {
        'А' => FONT[0],
        'В' => FONT[1],
        'Е' => FONT[4],
        'К' => FONT[10],
        'М' => FONT[12],
        'Н' => FONT[7],
        'О' => FONT[14],
        'Р' => FONT[15],
        'С' => FONT[2],
        'Т' => FONT[19],
        'У' => FONT[24],
        'Х' => FONT[23],
        'Б' => [31, 16, 16, 30, 17, 17, 30],
        'Г' => [31, 16, 16, 16, 16, 16, 16],
        'Д' => [14, 10, 10, 10, 10, 31, 17],
        'Ё' => [10, 0, 31, 16, 30, 16, 31],
        'Ж' => [21, 21, 14, 4, 14, 21, 21],
        'З' => [14, 17, 1, 6, 1, 17, 14],
        'И' => [17, 17, 19, 21, 25, 17, 17],
        'Й' => [10, 4, 17, 19, 21, 25, 17],
        'Л' => [7, 9, 9, 9, 9, 9, 17],
        'П' => [31, 17, 17, 17, 17, 17, 17],
        'Ф' => [4, 14, 21, 21, 21, 14, 4],
        'Ц' => [18, 18, 18, 18, 18, 31, 1],
        'Ч' => [17, 17, 17, 15, 1, 1, 1],
        'Ш' => [21, 21, 21, 21, 21, 21, 31],
        'Щ' => [21, 21, 21, 21, 21, 31, 1],
        'Ъ' => [24, 8, 8, 14, 9, 9, 14],
        'Ы' => [17, 17, 17, 29, 21, 21, 29],
        'Ь' => [16, 16, 16, 30, 17, 17, 30],
        'Э' => [14, 17, 1, 7, 1, 17, 14],
        'Ю' => [18, 21, 21, 29, 21, 21, 18],
        'Я' => [15, 17, 17, 15, 5, 9, 17],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_partial_stripes_in_surface_coordinates() {
        let mut pixels = [0; 6];
        Canvas {
            area: Rect::new(12, 11, 3, 2),
            pixels: &mut pixels,
        }
        .scaled_surface(Rect::new(10, 10, 5, 3), &[1, 2, 3, 4], 2, 2);
        assert_eq!(pixels, [1, 2, 2, 3, 4, 4]);
    }

    #[test]
    fn clips_and_copies_at_the_u16_boundary() {
        let mut pixels = [0; 4];
        let area = Rect::new(u16::MAX - 1, u16::MAX - 1, 2, 2);
        let mut canvas = Canvas {
            area,
            pixels: &mut pixels,
        };
        canvas.surface(Rect::new(u16::MAX, u16::MAX, 2, 2), &[1, 2, 3, 4], 1);
        assert_eq!(pixels, [0, 0, 0, 1]);
    }
}
