#![feature(potompridumau_gui, potompridumau_process)]

use std::io;
use std::os::potompridumau::gui::{self, Event};
use std::process::ExitCode;
use std::time::Duration;
use std_demo::graphics::{Canvas, Rect, pointer, present};

const BACKGROUND: u32 = 0x121c29;
const PANEL: u32 = 0xeff3f1;
const INK: u32 = 0x162b30;
const MUTED: u32 = 0x47615d;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gui-demo: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> io::Result<()> {
    let display = gui::display()?;
    let screen = Rect::new(0, 0, display.width as i32, display.height as i32);
    if screen.width < 440 || screen.height < 300 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "display must be at least 440x300",
        ));
    }
    let panel = Rect::new(
        (screen.width - 432) / 2,
        (screen.height - 256) / 2,
        432,
        256,
    );
    let mut scene = Scene {
        panel,
        cursor: Rect::new(screen.width / 2, screen.height / 2, 11, 16),
        count: 0,
        source: "",
    };
    let mut pixels = Vec::new();
    present(&mut pixels, screen, screen, BACKGROUND, |canvas| {
        scene.paint(canvas)
    })?;
    println!("gui-demo: ready ({}x{})", screen.width, screen.height);

    let mut left_button = false;
    let mut held_keys = [false; 2];
    loop {
        let Some(event) = gui::poll_event()? else {
            std::thread::sleep(Duration::from_millis(8));
            continue;
        };
        let old_cursor = scene.cursor;
        let old_hover = scene.hovering();
        let mut changed = false;
        match event {
            Event::Key {
                scan_code: 0x01,
                pressed: true,
                ..
            } => return present(&mut pixels, screen, screen, BACKGROUND, |_| {}),
            Event::Key {
                scan_code: code @ (0x1c | 0x39),
                pressed,
                ..
            } => {
                let held = &mut held_keys[usize::from(code == 0x39)];
                if pressed && !*held {
                    scene.add("KEYBOARD");
                    changed = true;
                }
                *held = pressed;
            }
            Event::Pointer {
                dx,
                dy,
                buttons,
                wheel,
            } => {
                scene.cursor.x = (scene.cursor.x + dx).clamp(0, screen.width - 1);
                scene.cursor.y = (scene.cursor.y + dy).clamp(0, screen.height - 1);
                if buttons & 1 != 0 && !left_button && scene.hovering() {
                    scene.add("MOUSE");
                    changed = true;
                }
                left_button = buttons & 1 != 0;
                if wheel != 0 {
                    scene.count = scene.count.saturating_add_signed(i64::from(wheel));
                    scene.source = "SCROLL";
                    changed = true;
                }
            }
            _ => {}
        }

        let paint = |canvas: &mut Canvas<'_>| scene.paint(canvas);
        if changed {
            present(&mut pixels, screen, scene.panel, BACKGROUND, paint)?;
        } else if old_hover != scene.hovering() {
            present(&mut pixels, screen, scene.button(), BACKGROUND, paint)?;
        }
        if old_cursor != scene.cursor {
            present(&mut pixels, screen, old_cursor, BACKGROUND, paint)?;
            present(&mut pixels, screen, scene.cursor, BACKGROUND, paint)?;
        }
    }
}

struct Scene {
    panel: Rect,
    cursor: Rect,
    count: u64,
    source: &'static str,
}

impl Scene {
    fn button(&self) -> Rect {
        Rect::new(self.panel.x + 24, self.panel.y + 152, 142, 44)
    }

    fn hovering(&self) -> bool {
        self.button().contains(self.cursor.x, self.cursor.y)
    }

    fn add(&mut self, source: &'static str) {
        self.count = self.count.saturating_add(1);
        self.source = source;
    }

    fn paint(&self, canvas: &mut Canvas<'_>) {
        let Rect {
            x,
            y,
            width,
            height,
        } = self.panel;
        canvas.fill(Rect::new(x + 5, y + 6, width, height), 0x0b121c);
        canvas.fill(self.panel, PANEL);
        canvas.fill(Rect::new(x, y, width, 5), 0x37b88e);
        if canvas.area.intersection(self.panel).is_some() {
            canvas.text(x + 24, y + 22, "CLICK COUNTER", 3, INK);
            canvas.fill(Rect::new(x + 24, y + 58, width - 48, 1), 0xc0d0ca);
            canvas.text(x + 24, y + 76, "CLICKS", 2, MUTED);
            canvas.text(x + 24, y + 102, &self.count.to_string(), 3, INK);
            canvas.fill(
                self.button(),
                if self.hovering() { 0x11654d } else { 0x174838 },
            );
            canvas.text(x + 52, y + 167, "ADD ONE", 2, 0xffffff);
            canvas.text(x + 190, y + 167, self.source, 2, MUTED);
            canvas.fill(Rect::new(x + 24, y + 212, width - 48, 1), 0xc0d0ca);
            canvas.text(x + 24, y + 226, "SPACE TO ADD    ESC TO CLOSE", 2, MUTED);
        }

        pointer(canvas, self.cursor);
    }
}
