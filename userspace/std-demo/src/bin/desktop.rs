#![feature(potompridumau_gui, potompridumau_process)]

use std::collections::VecDeque;
use std::io;
use std::os::potompridumau::{self as os, gui, ipc, terminal};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;
use std_demo::desktop::{HEIGHT, Input, Surface, WIDTH};
use std_demo::graphics::{Canvas, Rect, pointer, present};
use std_demo::terminal_window::{self, Terminal};

const BACKGROUND: u32 = 0x142333;
const BAR: i32 = 44;
const TITLE: i32 = 32;
const SCALE: i32 = 2;
const WINDOW_WIDTH: i32 = WIDTH * SCALE + 4;
const WINDOW_HEIGHT: i32 = HEIGHT * SCALE + TITLE + 2;
const TERMINAL_WIDTH: i32 = terminal_window::WIDTH + 4;
const TERMINAL_HEIGHT: i32 = terminal_window::HEIGHT + TITLE + 2;

enum Content {
    App(Surface),
    Console(Terminal),
}

struct Window {
    pid: u32,
    title: &'static str,
    bounds: Rect,
    content: Content,
    outgoing: VecDeque<Input>,
}

impl Window {
    fn new(pid: u32, title: &'static str, x: i32, y: i32) -> Self {
        Self {
            pid,
            title,
            bounds: Rect::new(x, y, WINDOW_WIDTH, WINDOW_HEIGHT),
            content: Content::App(Surface::new(0xdce4eb)),
            outgoing: VecDeque::new(),
        }
    }

    fn content(&self) -> Rect {
        Rect::new(
            self.bounds.x + 2,
            self.bounds.y + TITLE,
            self.bounds.width - 4,
            self.bounds.height - TITLE - 2,
        )
    }

    fn close_button(&self) -> Rect {
        Rect::new(
            self.bounds.x + self.bounds.width - 30,
            self.bounds.y + 5,
            23,
            22,
        )
    }

    fn damage(&self) -> Rect {
        Rect::new(
            self.bounds.x,
            self.bounds.y,
            self.bounds.width + 5,
            self.bounds.height + 6,
        )
    }

    fn enqueue(&mut self, input: Input) {
        if let Some(last @ Input::Pointer { .. }) = self.outgoing.back_mut()
            && let (
                Input::Pointer {
                    buttons: old,
                    wheel: 0,
                    ..
                },
                Input::Pointer {
                    buttons: new,
                    wheel: 0,
                    ..
                },
            ) = (*last, input)
            && old == new
        {
            *last = input;
            return;
        }
        if self.outgoing.len() == 64 {
            self.outgoing.pop_front();
        }
        self.outgoing.push_back(input);
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Content::Console(terminal) = &mut self.content {
            return terminal.flush();
        }
        while let Some(&input) = self.outgoing.front() {
            match input.send(self.pid) {
                Ok(()) => {
                    self.outgoing.pop_front();
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    self.outgoing.clear();
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn paint(&self, canvas: &mut Canvas<'_>, focused: bool) {
        let Rect {
            x,
            y,
            width,
            height,
        } = self.bounds;
        canvas.fill(Rect::new(x + 5, y + 6, width, height), 0x0b1521);
        canvas.fill(self.bounds, 0xced7df);
        canvas.fill(
            Rect::new(x, y, width, TITLE),
            if focused { 0x245668 } else { 0x35485b },
        );
        canvas.text(x + 12, y + 10, self.title, 2, 0xffffff);
        let close = self.close_button();
        canvas.fill(close, 0x203449);
        canvas.text(close.x + 6, close.y + 4, "X", 2, 0xe9f3fc);
        match &self.content {
            Content::App(surface) => canvas.surface(self.content(), &surface.pixels, SCALE),
            Content::Console(terminal) => terminal.paint(canvas, self.content(), focused),
        }
    }
}

struct Desktop {
    screen: Rect,
    windows: Vec<Window>,
    cursor: Rect,
    damage: Option<Rect>,
    left: bool,
    dragging: Option<u32>,
    captured: Option<u32>,
    key_owner: [Option<u32>; 512],
    status: &'static str,
}

impl Desktop {
    fn foreground(&mut self, program: &str, arguments: &[&str]) {
        let result = os::spawn_foreground(Path::new(program), arguments).and_then(os::wait);
        self.status = match result {
            Ok(os::ExitStatus::Exited(0)) => "",
            Ok(os::ExitStatus::Exited(_)) => "APP FAILED   SEE SERIAL LOG",
            Ok(os::ExitStatus::Faulted) => "APP FAULTED   SEE SERIAL LOG",
            Err(error) => {
                eprintln!("desktop: {program}: {error}");
                "APP UNAVAILABLE   SEE SERIAL LOG"
            }
        };
        self.left = false;
        self.dragging = None;
        self.captured = None;
        self.key_owner.fill(None);
        self.invalidate(self.screen);
    }

    fn invalidate(&mut self, area: Rect) {
        self.damage = Some(self.damage.map_or(area, |previous| previous.union(area)));
    }

    fn focus(&mut self, index: usize) {
        if index + 1 != self.windows.len() {
            let window = self.windows.remove(index);
            self.invalidate(self.windows.last().unwrap().damage());
            self.invalidate(window.damage());
            self.windows.push(window);
        }
    }

    fn open_terminal(&mut self) -> io::Result<()> {
        if let Some(index) = self
            .windows
            .iter()
            .position(|window| matches!(window.content, Content::Console(_)))
        {
            self.focus(index);
            return Ok(());
        }
        let pid = terminal::spawn(Path::new("/bin/std-demo"), &["--shell"])?;
        if let Some(window) = self.windows.last() {
            self.invalidate(window.damage());
        }
        let window = Window {
            pid,
            title: "TERMINAL",
            bounds: Rect::new(
                (self.screen.width - TERMINAL_WIDTH) / 2,
                self.screen.height - TERMINAL_HEIGHT - 44,
                TERMINAL_WIDTH,
                TERMINAL_HEIGHT,
            ),
            content: Content::Console(Terminal::new()),
            outgoing: VecDeque::new(),
        };
        self.invalidate(window.damage());
        self.windows.push(window);
        Ok(())
    }

    fn key(&mut self, code: u16, pressed: bool, text: Option<u8>) {
        if code == 0x0f {
            if pressed && self.windows.len() > 1 {
                self.focus(0);
            }
            return;
        }
        let Some(owner) = self.key_owner.get_mut(usize::from(code)) else {
            return;
        };
        if owner.is_none()
            && let Some(window) = self.windows.last_mut()
            && let Content::Console(terminal) = &mut window.content
        {
            if pressed {
                match code {
                    0x149 => terminal.scroll(12),
                    0x151 => terminal.scroll(-12),
                    _ => {
                        if let Some(byte) = text {
                            terminal.key(byte);
                        }
                    }
                }
                let area = window.content();
                self.invalidate(area);
            }
            return;
        }
        let target = if pressed {
            *owner = owner.or_else(|| self.windows.last().map(|window| window.pid));
            *owner
        } else {
            owner.take()
        };
        if let Some(window) = self
            .windows
            .iter_mut()
            .find(|window| Some(window.pid) == target)
        {
            window.enqueue(Input::Key { code, pressed });
        }
    }

    fn mouse(&mut self, dx: i32, dy: i32, buttons: u8, wheel: i32) -> io::Result<()> {
        let old_cursor = self.cursor;
        self.cursor.x = (old_cursor.x + dx).clamp(0, self.screen.width - 1);
        self.cursor.y = (old_cursor.y + dy).clamp(0, self.screen.height - 1);
        if old_cursor != self.cursor {
            self.invalidate(old_cursor.union(self.cursor));
        }
        let left = buttons & 1 != 0;
        let press = left && !self.left;
        self.left = left;
        let (x, y) = (self.cursor.x, self.cursor.y);

        if let Some(pid) = self.dragging {
            if !left {
                self.dragging = None;
            } else if let Some(window) = self.windows.iter_mut().find(|window| window.pid == pid) {
                let old = window.damage();
                window.bounds.x = (window.bounds.x + self.cursor.x - old_cursor.x)
                    .clamp(0, self.screen.width - window.bounds.width);
                window.bounds.y = (window.bounds.y + self.cursor.y - old_cursor.y)
                    .clamp(BAR, self.screen.height - window.bounds.height);
                let damage = old.union(window.damage());
                self.invalidate(damage);
            }
            return Ok(());
        }
        if press
            && let Some(index) = self
                .windows
                .iter()
                .rposition(|window| window.bounds.contains(x, y))
        {
            self.focus(index);
            let window = self.windows.last_mut().unwrap();
            if window.close_button().contains(x, y) {
                if matches!(window.content, Content::Console(_)) {
                    return os::terminate(window.pid);
                }
                window.enqueue(Input::Close);
                return Ok(());
            }
            if y < window.bounds.y + TITLE {
                self.dragging = Some(window.pid);
                return Ok(());
            }
            if window.content().contains(x, y) {
                self.captured = Some(window.pid);
            }
        }

        let target = self.captured.or_else(|| {
            if left {
                return None;
            }
            self.windows
                .iter()
                .rev()
                .find(|window| window.bounds.contains(x, y))
                .map(|window| window.pid)
        });
        if let Some(window) = self
            .windows
            .iter_mut()
            .find(|window| Some(window.pid) == target)
        {
            let content = window.content();
            let (local_x, local_y) = if content.contains(x, y) {
                (
                    ((x - content.x) / SCALE) as u8,
                    ((y - content.y) / SCALE) as u8,
                )
            } else {
                (u8::MAX, u8::MAX)
            };
            match &mut window.content {
                Content::Console(terminal) => {
                    if wheel != 0 && content.contains(x, y) {
                        terminal.scroll(wheel * 3);
                        self.invalidate(content);
                    }
                }
                Content::App(_) => window.enqueue(Input::Pointer {
                    x: local_x,
                    y: local_y,
                    buttons,
                    wheel: wheel as i8,
                }),
            }
        }
        if !left {
            self.captured = None;
        }
        Ok(())
    }

    fn reap(&mut self) -> io::Result<()> {
        let mut index = 0;
        while index < self.windows.len() {
            let window = &self.windows[index];
            if let Some(status) = os::try_wait(window.pid)? {
                let window = self.windows.remove(index);
                println!("desktop: {} {status:?}", window.title);
                self.invalidate(window.damage());
                if self.captured == Some(window.pid) {
                    self.captured = None;
                }
                if self.dragging == Some(window.pid) {
                    self.dragging = None;
                }
                if index == self.windows.len() {
                    if let Some(window) = self.windows.last() {
                        self.invalidate(window.damage());
                    }
                }
            } else {
                index += 1;
            }
        }
        Ok(())
    }

    fn paint(&self, canvas: &mut Canvas<'_>) {
        canvas.fill(Rect::new(0, 0, self.screen.width, BAR), 0x1f3348);
        canvas.fill(Rect::new(0, BAR - 2, self.screen.width, 2), 0x438d99);
        canvas.text(20, 14, "POTOMPRIDUMAUOS", 2, 0xffffff);
        canvas.text(
            self.screen.width - 435,
            14,
            "F1 TERMINAL   F2 VIDEO   F3 DOOM",
            2,
            0xb9d8eb,
        );
        canvas.text(
            20,
            self.screen.height - 32,
            if self.status.is_empty() {
                "TAB SWITCHES WINDOWS   PGUP PGDN SCROLL   ESC EXIT"
            } else {
                self.status
            },
            2,
            0xadc4d4,
        );
        for (index, window) in self.windows.iter().enumerate() {
            window.paint(canvas, index + 1 == self.windows.len());
        }
        pointer(canvas, self.cursor);
    }
}

fn run() -> io::Result<()> {
    let display = gui::display()?;
    let screen = Rect::new(0, 0, display.width as i32, display.height as i32);
    let layout_width = WINDOW_WIDTH * 2 + 32;
    if screen.width < layout_width.max(TERMINAL_WIDTH)
        || screen.height < WINDOW_HEIGHT + BAR + TERMINAL_HEIGHT + 66
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "display too small for the desktop",
        ));
    }
    let x = (screen.width - layout_width) / 2;
    let y = BAR + 12;
    let counter = os::spawn(Path::new("/bin/desktop-counter"), &[] as &[&str])?;
    let clock = os::spawn(Path::new("/bin/desktop-clock"), &[] as &[&str])?;
    let mut desktop = Desktop {
        screen,
        windows: vec![
            Window::new(counter, "COUNTER", x, y),
            Window::new(clock, "CLOCK", x + WINDOW_WIDTH + 32, y),
        ],
        cursor: Rect::new(screen.width / 2, screen.height / 2, 11, 16),
        damage: Some(screen),
        left: false,
        dragging: None,
        captured: None,
        key_owner: [None; 512],
        status: "",
    };
    desktop.open_terminal()?;
    let mut packet = [0; ipc::MAX_MESSAGE_BYTES];
    let mut pixels = Vec::with_capacity(gui::MAX_BLIT_PIXELS);
    println!("desktop: ready, counter PID {counter}, clock PID {clock}");
    loop {
        for _ in 0..32 {
            let Some((sender, length)) = ipc::try_receive(&mut packet)? else {
                break;
            };
            if let Some(window) = desktop
                .windows
                .iter_mut()
                .find(|window| window.pid == sender)
                && let Content::App(surface) = &mut window.content
                && surface.receive(&packet[..length])
            {
                let content = window.content();
                desktop.invalidate(content);
            }
        }
        let mut terminal_damage = None;
        for window in &mut desktop.windows {
            if let Content::Console(terminal) = &mut window.content
                && terminal.read()?
            {
                terminal_damage = Some(window.content());
            }
        }
        if let Some(damage) = terminal_damage {
            desktop.invalidate(damage);
        }
        desktop.reap()?;
        for _ in 0..32 {
            match gui::poll_event()? {
                Some(gui::Event::Key {
                    scan_code: 1,
                    pressed: true,
                    ..
                }) => {
                    return present(&mut pixels, screen, screen, BACKGROUND, |_| {});
                }
                Some(gui::Event::Key {
                    scan_code: 0x3b,
                    pressed: true,
                    ..
                }) => {
                    desktop.open_terminal()?;
                }
                Some(gui::Event::Key {
                    scan_code: 0x3c,
                    pressed: true,
                    ..
                }) => {
                    desktop.foreground("/bin/bad-apple", &[]);
                }
                Some(gui::Event::Key {
                    scan_code: 0x3d,
                    pressed: true,
                    ..
                }) => {
                    desktop.foreground("/bin/doom", &[]);
                }
                Some(gui::Event::Key {
                    scan_code,
                    pressed,
                    text,
                }) => desktop.key(scan_code, pressed, text),
                Some(gui::Event::Pointer {
                    dx,
                    dy,
                    buttons,
                    wheel,
                }) => desktop.mouse(dx, dy, buttons, wheel)?,
                None => break,
            }
        }
        for window in &mut desktop.windows {
            window.flush()?;
        }
        if let Some(damage) = desktop.damage.take() {
            present(&mut pixels, screen, damage, BACKGROUND, |canvas| {
                desktop.paint(canvas)
            })?;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("desktop: {error}");
            ExitCode::FAILURE
        }
    }
}
