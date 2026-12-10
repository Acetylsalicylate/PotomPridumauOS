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
    let mut left = false;
    let mut held = [false; 2];
    loop {
        let mut canvas = Canvas {
            area: Rect::new(0, 0, desktop::WIDTH, desktop::HEIGHT),
            pixels: &mut pixels,
        };
        canvas.fill(canvas.area, 0xe8f5ee);
        canvas.text(12, 10, "CLICKS", 1, 0x295a4b);
        canvas.text(12, 23, &count.to_string(), 2, 0x153f31);
        canvas.fill(BUTTON, 0x126049);
        canvas.text(23, 56, "ADD ONE", 1, 0xffffff);
        client.draw(&pixels)?;
        loop {
            let increment = match client.input(true)?.unwrap() {
                Input::Key {
                    code: key @ (0x1c | 0x39),
                    pressed,
                } => {
                    let previous = std::mem::replace(&mut held[usize::from(key == 0x39)], pressed);
                    i32::from(pressed && !previous)
                }
                Input::Pointer {
                    x,
                    y,
                    buttons,
                    wheel,
                } => {
                    let previous = std::mem::replace(&mut left, buttons & 1 != 0);
                    if x == u8::MAX || y == u8::MAX {
                        0
                    } else {
                        i32::from(wheel)
                            + i32::from(
                                left && !previous && BUTTON.contains(i32::from(x), i32::from(y)),
                            )
                    }
                }
                Input::Close => return Ok(()),
                _ => 0,
            };
            if increment != 0 {
                count = count.saturating_add_signed(increment);
                break;
            }
        }
    }
}
