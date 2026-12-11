use potom_gui_toolkit::widgets::{Button, Label, Widget};
use std::io;
use std::process::ExitCode;
use std_demo::desktop::{self, Client, Input};
use std_demo::graphics::{Canvas, Rect};

const BUTTON: Rect = Rect::new(12, 49, 74, 22);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("desktop-counter: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> io::Result<()> {
    let client = Client::connect()?;
    let mut pixels = vec![0; desktop::PIXELS];
    let mut count = 0u32;
    let mut button = Button {
        bounds: BUTTON,
        label: "ДОБАВИТЬ",
        color: 0x126049,
        focused: true,
        activation: Default::default(),
    };
    loop {
        let mut canvas = Canvas {
            area: Rect::new(0, 0, desktop::WIDTH, desktop::HEIGHT),
            pixels: &mut pixels,
        };
        canvas.fill(canvas.area, 0xe8f5ee);
        Label {
            bounds: Rect::new(12, 10, 100, 8),
            text: "КЛИКИ",
            color: 0x295a4b,
            scale: 1,
        }
        .paint(&mut canvas);
        canvas.text(12, 23, &count.to_string(), 2, 0x153f31);
        button.paint(&mut canvas);
        client.draw(&pixels)?;
        loop {
            let event = client.input(true)?.unwrap();
            if matches!(event, Input::Close) {
                return Ok(());
            }
            let activated = button.event(event);
            let wheel = match event {
                Input::Pointer { x, y, wheel, .. } if x != u16::MAX && y != u16::MAX => {
                    i32::from(wheel)
                }
                _ => 0,
            };
            let increment = i32::from(activated) + wheel;
            if increment != 0 {
                count = count.saturating_add_signed(increment);
                break;
            }
        }
    }
}
