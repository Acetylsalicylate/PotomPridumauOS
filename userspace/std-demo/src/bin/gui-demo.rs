#![feature(potompridumau_gui, potompridumau_process)]

use potom_gui_toolkit::widgets::{
    Button, Checkbox, Column, Event as WidgetEvent, ProgressBar, TextField, Widget,
};
use std::io;
use std::os::potompridumau::gui::{self, Event};
use std::process::ExitCode;
use std::time::Duration;
use std_demo::graphics::{Canvas, Rect, pointer, present, shift};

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
    let screen = Rect::new(
        0,
        0,
        u16::try_from(display.width).map_err(|_| io::Error::from_raw_os_error(22))?,
        u16::try_from(display.height).map_err(|_| io::Error::from_raw_os_error(22))?,
    );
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
    let mut column = Column::new(Rect::new(panel.x + 220, panel.y + 90, 184, 114), 8);
    let editor = TextField::new(column.row(22).unwrap(), 64);
    let accents = Checkbox {
        button: Button {
            bounds: column.row(22).unwrap(),
            label: "ЦВЕТНАЯ ШКАЛА",
            focused: false,
            color: 0x315672,
            activation: Default::default(),
        },
        checked: true,
    };
    let meter = column.row(8).unwrap();
    let mut scene = Scene {
        panel,
        cursor: Rect::new(screen.width / 2, screen.height / 2, 11, 16),
        count: 0,
        source: "",
        editor,
        accents,
        meter,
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
                scan_code,
                pressed,
                text,
            } if scene.editor.focused => {
                changed = scene.editor.event(WidgetEvent::Key {
                    code: scan_code,
                    pressed,
                    text,
                });
            }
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
                scene.cursor.x = shift(scene.cursor.x, dx, screen.width - 1);
                scene.cursor.y = shift(scene.cursor.y, dy, screen.height - 1);
                let event = WidgetEvent::Pointer {
                    x: scene.cursor.x,
                    y: scene.cursor.y,
                    buttons,
                    wheel: wheel.clamp(-128, 127) as i8,
                };
                changed |= scene.editor.event(event);
                changed |= scene.accents.event(event);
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
    editor: TextField,
    accents: Checkbox<'static>,
    meter: Rect,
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
            canvas.text(x + 220, y + 76, "ТЕКСТ UTF-8", 1, MUTED);
            self.editor.paint(canvas);
            self.accents.paint(canvas);
            ProgressBar {
                bounds: self.meter,
                value: self.count.min(10) as u16,
                maximum: 10,
                accent: if self.accents.checked {
                    0x37b88e
                } else {
                    0xc0d0ca
                },
            }
            .paint(canvas);
            canvas.text(x + 220, y + 185, self.source, 1, MUTED);
            canvas.fill(Rect::new(x + 24, y + 212, width - 48, 1), 0xc0d0ca);
            canvas.text(x + 24, y + 226, "SPACE TO ADD    ESC TO CLOSE", 2, MUTED);
        }

        pointer(canvas, self.cursor);
    }
}
