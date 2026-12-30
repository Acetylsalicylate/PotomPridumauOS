//! Fixed-size RGBA icons from the boot filesystem.
use crate::graphics::{Canvas, Rect};
use std::io::Read;

pub struct Icon {
    side: u16,
    data: Vec<u8>,
}

impl Icon {
    pub fn load(name: &str) -> Self {
        Self::read(format!("/icons/{name}.rgba"), 52)
    }

    pub fn small(name: &str) -> Self {
        Self::read(format!("/icons/small/{name}.rgba"), 13)
    }

    pub fn medium(name: &str) -> Self {
        Self::read(format!("/icons/medium/{name}.rgba"), 40)
    }

    fn read(path: String, side: u16) -> Self {
        let bytes = usize::from(side).pow(2) * 4;
        let mut data = Vec::with_capacity(bytes + 1);
        if let Ok(file) = std::fs::File::open(&path)
            && file.take(bytes as u64 + 1).read_to_end(&mut data).is_ok()
            && data.len() == bytes
        {
            return Self { side, data };
        }
        eprintln!("desktop: missing or invalid {path}");
        Self {
            side,
            data: Vec::new(),
        }
    }

    pub fn paint(&self, canvas: &mut Canvas<'_>, x: u16, y: u16) {
        let side = self.side;
        if self.data.is_empty() {
            let scale = if side == 52 { 3 } else { 1 };
            canvas.text(
                x + (side - 5 * scale) / 2,
                y + (side - 7 * scale) / 2,
                "?",
                scale,
                0xa3bbd1,
            );
            return;
        }
        let Some(clip) = canvas.area.intersection(Rect::new(x, y, side, side)) else {
            return;
        };
        for row in clip.y..clip.y + clip.height {
            let src = usize::from((row - y) * side + (clip.x - x)) * 4;
            let dst = usize::from(row - canvas.area.y) * usize::from(canvas.area.width)
                + usize::from(clip.x - canvas.area.x);
            for (pixel, rgba) in canvas.pixels[dst..dst + usize::from(clip.width)]
                .iter_mut()
                .zip(self.data[src..].chunks_exact(4))
            {
                let alpha = u32::from(rgba[3]);
                let blend = |channel: u8, shift: u32| {
                    let bg = (*pixel >> shift) & 255;
                    (u32::from(channel) * alpha + bg * (255 - alpha) + 127) / 255
                };
                *pixel = (blend(rgba[0], 16) << 16) | (blend(rgba[1], 8) << 8) | blend(rgba[2], 0);
            }
        }
    }
}
