#![feature(potompridumau_gui, potompridumau_process)]

use std::collections::VecDeque;
use std::io;
use std::os::potompridumau::{self as os, gui, ipc, terminal};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;
use std_demo::desktop::{HEIGHT, Input, Surface, WIDTH, send_input};
use std_demo::graphics::{Canvas, Rect, pointer, present, shift};
use std_demo::terminal_window::{self, Terminal};

const BACKGROUND: u32 = 0x142333;
const BAR: u16 = 44;
const TITLE: u16 = 32;
const SCALE: u16 = 2;
const WINDOW_WIDTH: u16 = WIDTH * SCALE + 4;
const WINDOW_HEIGHT: u16 = HEIGHT * SCALE + TITLE + 2;
const TERMINAL_WIDTH: u16 = terminal_window::WIDTH + 4;
const TERMINAL_HEIGHT: u16 = terminal_window::HEIGHT + TITLE + 2;

struct Shortcut {
    label: &'static str,
    color: u32,
    glyph: [u16; 12],
}

const SHORTCUTS: [Shortcut; 5] = [
    Shortcut {
        label: "TERMINAL",
        color: 0x3c7974,
        glyph: [
            0, 0xffe, 0x802, 0xa02, 0x902, 0x882, 0x90e, 0xa02, 0x802, 0xffe, 0, 0,
        ],
    },
    Shortcut {
        label: "COUNTER",
        color: 0x496fb4,
        glyph: [
            0, 0x420, 0x420, 0x420, 0xffe, 0x420, 0x420, 0xffe, 0x420, 0x420, 0x420, 0,
        ],
    },
    Shortcut {
        label: "CLOCK",
        color: 0xa36b36,
        glyph: [
            0, 0x1f0, 0x208, 0x444, 0x442, 0x442, 0x47a, 0x402, 0x204, 0x108, 0x0f0, 0,
        ],
    },
    Shortcut {
        label: "VIDEO",
        color: 0x8b5e9b,
        glyph: [
            0, 0, 0x200, 0x300, 0x380, 0x3c0, 0x3e0, 0x3c0, 0x380, 0x300, 0x200, 0,
        ],
    },
    Shortcut {
        label: "DOOM",
        color: 0x9d4947,
        glyph: [
            0, 0x1f8, 0x3fc, 0x7fe, 0x672, 0x672, 0x7fe, 0x3fc, 0x1f8, 0x158, 0, 0,
        ],
    },
];

fn shortcut(index: usize) -> Rect {
    Rect::new(4, BAR + 16 + index as u16 * 92, 96, 82)
}

fn paint_shortcuts(canvas: &mut Canvas<'_>, hover: Option<usize>) {
    for (index, item) in SHORTCUTS.iter().enumerate() {
        let tile = shortcut(index);
        if hover == Some(index) {
            canvas.fill(tile, 0x25415b);
        }
        let x = tile.x + 24;
        let y = tile.y + 5;
        canvas.fill(Rect::new(x + 2, y + 3, 48, 48), 0x101c2b);
        canvas.fill(Rect::new(x, y, 48, 48), item.color);
        for (row, bits) in item.glyph.iter().copied().enumerate() {
            for column in 0..12 {
                if bits & (0x800 >> column) != 0 {
                    canvas.fill(
                        Rect::new(x + 6 + column * 3, y + 6 + row as u16 * 3, 3, 3),
                        0xf3f8fd,
                    );
                }
            }
        }
        let text_width = item.label.len() as u16 * 12;
        canvas.text(
            tile.x + (tile.width - text_width) / 2,
            tile.y + 62,
            item.label,
            2,
            0xe5f3fa,
        );
    }
}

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
    fn new(pid: u32, title: &'static str, x: u16, y: u16) -> Self {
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
            match send_input(input, self.pid) {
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
    fn launch(&mut self, index: usize) -> io::Result<()> {
        match index {
            0 => self.open_terminal()?,
            1 | 2 => {
                let title = SHORTCUTS[index].label;
                if let Some(window) = self.windows.iter().position(|window| window.title == title) {
                    self.focus(window);
                } else {
                    let path = if index == 1 {
                        "/bin/desktop-counter"
                    } else {
                        "/bin/desktop-clock"
                    };
                    let pid = os::spawn(Path::new(path), &[] as &[&str])?;
                    let x = (self.screen.width - WINDOW_WIDTH * 2 - 32) / 2
                        + (index as u16 - 1) * (WINDOW_WIDTH + 32);
                    let window = Window::new(pid, title, x, BAR + 12);
                    self.invalidate(window.damage());
                    if let Some(old) = self.windows.last() {
                        self.invalidate(old.damage());
                    }
                    self.windows.push(window);
                }
            }
            3 => self.foreground("/bin/bad-apple", &[]),
            4 if Path::new("/data/bin/doom").exists() => self.foreground("/data/bin/doom", &[]),
            4 => self.status = "INSTALL DOOM WITH postman -i doom",
            _ => unreachable!(),
        }
        Ok(())
    }

    fn terminal_fullscreen(&self) -> bool {
        matches!(self.windows.last().map(|window| &window.content),
            Some(Content::Console(terminal)) if terminal.fullscreen())
    }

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

    fn key(&mut self, code: u16, pressed: bool, text: Option<char>) {
        if code == 0x0f && !self.terminal_fullscreen() {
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
            if pressed && terminal.fullscreen() {
                terminal.application_key(code, text);
            } else if pressed {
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
            window.enqueue(Input::Key {
                code,
                pressed,
                text,
            });
        }
    }

    fn shortcut_at(&self, x: u16, y: u16) -> Option<usize> {
        if self
            .windows
            .iter()
            .any(|window| window.bounds.contains(x, y))
        {
            return None;
        }
        (0..SHORTCUTS.len()).find(|&index| shortcut(index).contains(x, y))
    }

    fn mouse(&mut self, dx: i32, dy: i32, buttons: u8, wheel: i32) -> io::Result<()> {
        let old_cursor = self.cursor;
        let old_shortcut = self.shortcut_at(old_cursor.x, old_cursor.y);
        self.cursor.x = shift(old_cursor.x, dx, self.screen.width - 1);
        self.cursor.y = shift(old_cursor.y, dy, self.screen.height - 1);
        if old_cursor != self.cursor {
            self.invalidate(old_cursor.union(self.cursor));
        }
        let left = buttons & 1 != 0;
        let press = left && !self.left;
        self.left = left;
        let (x, y) = (self.cursor.x, self.cursor.y);
        let hovered = self.shortcut_at(x, y);
        if old_shortcut != hovered {
            for index in [old_shortcut, hovered].into_iter().flatten() {
                self.invalidate(shortcut(index));
            }
        }

        if let Some(pid) = self.dragging {
            if !left {
                self.dragging = None;
            } else if let Some(window) = self.windows.iter_mut().find(|window| window.pid == pid) {
                let old = window.damage();
                window.bounds.x = shift(
                    window.bounds.x,
                    i32::from(self.cursor.x) - i32::from(old_cursor.x),
                    self.screen.width - window.bounds.width,
                );
                window.bounds.y = shift(
                    window.bounds.y,
                    i32::from(self.cursor.y) - i32::from(old_cursor.y),
                    self.screen.height - window.bounds.height,
                )
                .max(BAR);
                let damage = old.union(window.damage());
                self.invalidate(damage);
            }
            return Ok(());
        }
        if press && let Some(index) = hovered {
            return self.launch(index);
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
                ((x - content.x) / SCALE, (y - content.y) / SCALE)
            } else {
                (u16::MAX, u16::MAX)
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
        paint_shortcuts(canvas, self.shortcut_at(self.cursor.x, self.cursor.y));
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
    let screen = Rect::new(
        0,
        0,
        u16::try_from(display.width).map_err(|_| io::Error::from_raw_os_error(22))?,
        u16::try_from(display.height).map_err(|_| io::Error::from_raw_os_error(22))?,
    );
    let layout_width = WINDOW_WIDTH * 2 + 32;
    if screen.width < layout_width.max(TERMINAL_WIDTH)
        || screen.height < WINDOW_HEIGHT + BAR + TERMINAL_HEIGHT + 66
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "display too small for the desktop",
        ));
    }
    let mut desktop = Desktop {
        screen,
        windows: Vec::new(),
        cursor: Rect::new(screen.width / 2, screen.height / 2, 11, 16),
        damage: Some(screen),
        left: false,
        dragging: None,
        captured: None,
        key_owner: [None; 512],
        status: "",
    };
    let mut packet = [0; ipc::MAX_MESSAGE_BYTES];
    let mut pixels = Vec::with_capacity(gui::MAX_BLIT_PIXELS);
    println!("desktop: ready");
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
                && surface.receive(sender, &packet[..length])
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
                }) if !desktop.terminal_fullscreen() => {
                    return present(&mut pixels, screen, screen, BACKGROUND, |_| {});
                }
                Some(gui::Event::Key {
                    scan_code: 0x3b,
                    pressed: true,
                    ..
                }) => {
                    desktop.launch(0)?;
                }
                Some(gui::Event::Key {
                    scan_code: 0x3c,
                    pressed: true,
                    ..
                }) => {
                    desktop.launch(3)?;
                }
                Some(gui::Event::Key {
                    scan_code: 0x3d,
                    pressed: true,
                    ..
                }) => {
                    desktop.launch(4)?;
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
