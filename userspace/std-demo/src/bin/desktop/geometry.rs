use super::{BAR, Rect, TITLE, shift};

#[derive(Clone, Copy)]
pub struct Drag {
    pub pid: u32,
    origin: Rect,
    x: u16,
    y: u16,
    horizontal: i8,
    vertical: i8,
}

impl Drag {
    pub fn start(pid: u32, origin: Rect, x: u16, y: u16) -> Option<Self> {
        let edge = |position: u16, size: u16| {
            if position < 5 {
                -1
            } else if position >= size - 5 {
                1
            } else {
                0
            }
        };
        let (dx, dy) = (x - origin.x, y - origin.y);
        let mut horizontal = edge(dx, origin.width);
        let mut vertical = edge(dy, origin.height);
        if dx >= origin.width - 14 && dy >= origin.height - 14 {
            horizontal = 1;
            vertical = 1;
        }
        if horizontal == 0 && vertical == 0 && dy >= TITLE {
            return None;
        }
        Some(Self {
            pid,
            origin,
            x,
            y,
            horizontal,
            vertical,
        })
    }

    pub fn bounds(self, x: u16, y: u16, screen: Rect, minimum: (u16, u16)) -> Rect {
        let mut r = self.origin;
        let dx = i32::from(x) - i32::from(self.x);
        let dy = i32::from(y) - i32::from(self.y);
        if self.horizontal == 0 && self.vertical == 0 {
            r.x = shift(r.x, dx, screen.width - r.width);
            r.y = shift(r.y, dy, screen.height - r.height).max(BAR);
            return r;
        }
        let right = r.x + r.width;
        let bottom = r.y + r.height;
        match self.horizontal {
            -1 => {
                r.x = shift(r.x, dx, right - minimum.0);
                r.width = right - r.x;
            }
            1 => r.width = shift(r.width, dx, screen.width - r.x).max(minimum.0),
            _ => {}
        }
        match self.vertical {
            -1 => {
                r.y = shift(r.y, dy, bottom - minimum.1).max(BAR);
                r.height = bottom - r.y;
            }
            1 => r.height = shift(r.height, dy, screen.height - r.y).max(minimum.1),
            _ => {}
        }
        r
    }
}

impl Drag {
    pub fn paint_resize_cursor(self, canvas: &mut super::Canvas<'_>, x: u16, y: u16) -> bool {
        let (dx, dy) = (i32::from(self.horizontal), i32::from(self.vertical));
        if (dx, dy) == (0, 0) {
            return false;
        }
        for (radius, color) in [(1, 0x081422), (0, 0xffffff)] {
            let mut dot = |a: i32, b: i32| {
                let px = i32::from(x) + a * dx - b * dy - radius;
                let py = i32::from(y) + a * dy + b * dx - radius;
                let size = (radius * 2 + 1) as u16;
                if let (Ok(px), Ok(py)) = (u16::try_from(px), u16::try_from(py)) {
                    canvas.fill(Rect::new(px, py, size, size), color);
                }
            };
            for step in -6..=6 {
                dot(step, 0);
            }
            for sign in [-1, 1] {
                for step in 1..=3 {
                    dot(sign * (6 - step), step);
                    dot(sign * (6 - step), -step);
                }
            }
        }
        true
    }
}
