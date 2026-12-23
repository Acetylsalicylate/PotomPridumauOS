use super::{Canvas, Rect};

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Terminal,
    Counter,
    Clock,
    Video,
    Tasks,
    Game,
}

pub(super) fn rounded(c: &mut Canvas<'_>, r: Rect, radius: u16, color: u32) {
    let radius = radius.min(r.width / 2).min(r.height / 2);
    c.fill(
        Rect::new(r.x, r.y + radius, r.width, r.height - 2 * radius),
        color,
    );
    let mut inset = radius;
    for row in 0..radius {
        let dy = radius - row;
        while inset > 0 && (radius - inset + 1).pow(2) + dy.pow(2) <= radius.pow(2) + radius {
            inset -= 1;
        }
        for y in [r.y + row, r.y + r.height - 1 - row] {
            c.fill(Rect::new(r.x + inset, y, r.width - 2 * inset, 1), color);
        }
    }
}

impl Icon {
    pub(super) fn paint(self, c: &mut Canvas<'_>, x: u16, y: u16) {
        let mut shape =
            |dx, dy, w, h, r, color| rounded(c, Rect::new(x + dx, y + dy, w, h), r, color);
        const INK: u32 = 0x112035;
        const WHITE: u32 = 0xf4f8ff;
        const MINT: u32 = 0x60ebc3;
        match self {
            Self::Terminal | Self::Tasks => {
                shape(0, 7, 52, 42, 6, 0x081423);
                shape(0, 4, 52, 42, 6, 0xa3bbd1);
                shape(2, 6, 48, 38, 4, INK);
                if matches!(self, Self::Terminal) {
                    shape(2, 6, 48, 9, 3, 0x435b78);
                    for i in 0..3 {
                        shape(6 + i * 6, 9, 3, 3, 1, WHITE);
                    }
                    for i in 0..8 {
                        shape(10 + i, 20 + i, 4, 3, 1, MINT);
                        shape(10 + i, 34 - i, 4, 3, 1, MINT);
                    }
                    shape(25, 34, 14, 3, 1, WHITE);
                } else {
                    for i in 0..4 {
                        shape(6, 12 + i * 8, 40, 1, 0, 0x273d55);
                    }
                    for (i, h) in [9, 18, 13, 29, 21, 25].into_iter().enumerate() {
                        shape(
                            6 + i as u16 * 7,
                            39 - h,
                            5,
                            h,
                            1,
                            if i == 3 { MINT } else { 0x63b6fd },
                        );
                    }
                }
            }
            Self::Counter => {
                shape(4, 3, 44, 49, 8, 0x152d57);
                shape(4, 0, 44, 49, 8, 0x5889da);
                shape(8, 5, 36, 17, 4, INK);
                shape(9, 27, 15, 16, 4, 0x315ca4);
                shape(28, 27, 15, 16, 4, WHITE);
                shape(12, 34, 9, 2, 0, WHITE);
                shape(31, 34, 9, 2, 0, INK);
                shape(35, 30, 2, 10, 0, INK);
                c.text(x + 12, y + 7, "02", 2, WHITE);
            }
            Self::Clock => {
                shape(1, 2, 50, 50, 25, 0x081423);
                shape(1, 0, 50, 50, 25, 0xaabdd2);
                shape(4, 3, 44, 44, 22, WHITE);
                for (a, b) in [(25, 5), (25, 42), (6, 24), (43, 24)] {
                    shape(a, b, 3, 3, 1, INK);
                }
                for i in 0..11 {
                    shape(25 + i, 24 - i, 3, 3, 1, INK);
                }
                for i in 0..9 {
                    shape(25 - i, 24 - i, 3, 3, 1, INK);
                }
                shape(25, 24, 2, 15, 1, 0xe1603a);
                shape(23, 22, 6, 6, 3, 0xe1603a);
            }
            Self::Video => {
                shape(0, 7, 52, 41, 7, 0x382d69);
                shape(0, 4, 52, 41, 7, 0x917ce5);
                shape(2, 6, 48, 37, 5, 0x5945ac);
                for i in 0..6 {
                    for j in [8, 37] {
                        shape(4 + i * 8, j, 4, 4, 1, 0xc9bcff);
                    }
                }
                for i in 0..17 {
                    let h = (17 - i) * 3 / 5;
                    shape(20 + i, 24 - h, 1, 2 * h + 1, 0, WHITE);
                }
            }
            Self::Game => {
                for i in 0..18 {
                    shape(4 + i, 13 - i / 2, 44 - 2 * i, 24 + i, 6, 0xc25939);
                }
                shape(7, 14, 38, 21, 7, INK);
                shape(11, 23, 12, 4, 1, WHITE);
                shape(15, 19, 4, 12, 1, WHITE);
                shape(30, 25, 5, 5, 2, 0xffbd59);
                shape(36, 19, 5, 5, 2, 0xf47658);
            }
        }
    }
}
