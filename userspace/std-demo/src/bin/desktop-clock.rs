use std::io;
use std::process::ExitCode;
use std::time::{Duration, Instant};
use std_demo::desktop::{self, Client, Input};
use std_demo::graphics::{Canvas, Rect};

const BUTTON: Rect = Rect::new(12, 49, 74, 22);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("desktop-clock: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> io::Result<()> {
    let client = Client::connect()?;
    let mut pixels = vec![0; desktop::PIXELS];
    let start = Instant::now();
    let mut paused = None;
    let mut previous = None;
    let mut space = false;
    let mut left = false;
    loop {
        while let Some(input) = client.input(false)? {
            let toggle = match input {
                Input::Key {
                    code: 0x39,
                    pressed,
                } => {
                    let was_down = std::mem::replace(&mut space, pressed);
                    pressed && !was_down
                }
                Input::Pointer { x, y, buttons, .. } => {
                    let was_down = std::mem::replace(&mut left, buttons & 1 != 0);
                    left && !was_down && BUTTON.contains(i32::from(x), i32::from(y))
                }
                Input::Close => return Ok(()),
                _ => false,
            };
            if toggle {
                paused = if paused.is_some() {
                    None
                } else {
                    Some(start.elapsed().as_secs())
                };
            }
        }
        let seconds = paused.unwrap_or_else(|| start.elapsed().as_secs());
        let state = (seconds, paused.is_some());
        if previous != Some(state) {
            previous = Some(state);
            let mut canvas = Canvas {
                area: Rect::new(0, 0, desktop::WIDTH, desktop::HEIGHT),
                pixels: &mut pixels,
            };
            canvas.fill(canvas.area, 0xe8effc);
            canvas.text(12, 10, "SESSION TIME", 1, 0x294677);
            let time = format!(
                "{:02}:{:02}:{:02}",
                seconds / 3600,
                seconds / 60 % 60,
                seconds % 60
            );
            canvas.text(12, 23, &time, 2, 0x182e59);
            canvas.fill(BUTTON, 0x284a82);
            let label = if paused.is_some() { "RESUME" } else { "PAUSE" };
            canvas.text(23, 56, label, 1, 0xffffff);
            client.draw(&pixels)?;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}
