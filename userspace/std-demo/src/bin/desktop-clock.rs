use potom_gui_toolkit::widgets::{Button, Label, Widget};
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
    let mut button = Button {
        bounds: BUTTON,
        label: "ПАУЗА",
        color: 0x284a82,
        focused: true,
        activation: Default::default(),
    };
    loop {
        while let Some(input) = client.input(false)? {
            if matches!(input, Input::Close) {
                return Ok(());
            }
            if button.event(input) {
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
            Label {
                bounds: Rect::new(12, 10, 100, 8),
                text: "ВРЕМЯ СЕАНСА",
                color: 0x294677,
                scale: 1,
            }
            .paint(&mut canvas);
            let time = format!(
                "{:02}:{:02}:{:02}",
                seconds / 3600,
                seconds / 60 % 60,
                seconds % 60
            );
            canvas.text(12, 23, &time, 2, 0x182e59);
            button.label = if paused.is_some() {
                "ПРОДОЛЖИТЬ"
            } else {
                "ПАУЗА"
            };
            button.paint(&mut canvas);
            client.draw(&pixels)?;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}
