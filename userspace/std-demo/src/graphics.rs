pub use potom_gui_toolkit::{Canvas, Rect};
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
    let rows = (gui::MAX_BLIT_PIXELS / usize::from(area.width)).max(1) as u32;
    if usize::from(area.width) > gui::MAX_BLIT_PIXELS {
        return Err(io::Error::from_raw_os_error(22));
    }
    for y in (u32::from(area.y)..area.bottom()).step_by(rows as usize) {
        let height = rows.min(area.bottom() - y) as u16;
        let stripe = Rect::new(area.x, y as u16, area.width, height);
        pixels.resize(
            usize::from(stripe.width) * usize::from(stripe.height),
            background,
        );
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

pub fn pointer(canvas: &mut Canvas<'_>, cursor: Rect) {
    for row in 0..cursor.height {
        let width = (row + 1).min(cursor.width - row.saturating_sub(10));
        canvas.fill(
            Rect::new(cursor.x, cursor.y.saturating_add(row), width, 1),
            0x0a141a,
        );
        if row > 1 && row < 13 {
            canvas.fill(
                Rect::new(
                    cursor.x.saturating_add(1),
                    cursor.y.saturating_add(row),
                    width.saturating_sub(2),
                    1,
                ),
                0xffffff,
            );
        }
    }
}

pub fn shift(value: u16, delta: i32, maximum: u16) -> u16 {
    i32::from(value)
        .saturating_add(delta)
        .clamp(0, i32::from(maximum)) as u16
}
