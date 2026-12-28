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

#[path = "desktop/geometry.rs"]
mod geometry;
use geometry::Drag;

const DOOM: &str = "/data/bin/doom";
const BACKGROUND: u32 = 0x142333;
const BAR: u16 = 44;
const TITLE: u16 = 32;
const SCALE: u16 = 2;
const WINDOW_WIDTH: u16 = WIDTH * SCALE + 4;
const WINDOW_HEIGHT: u16 = HEIGHT * SCALE + TITLE + 2;
const TERMINAL_WIDTH: u16 = terminal_window::WIDTH + 4;
const TERMINAL_HEIGHT: u16 = terminal_window::HEIGHT + TITLE + 2;

#[path = "desktop/icons.rs"]
mod icons;
use icons::{Icon, rounded};

struct Shortcut {
    label: &'static str,
    name: &'static str,
    icon: Icon,
}
const SHORTCUTS: [Shortcut; 6] = [
    Shortcut {
        label: "TERMINAL",
        name: "Terminal",
        icon: Icon::Terminal,
    },
    Shortcut {
        label: "COUNTER",
        name: "Counter",
        icon: Icon::Counter,
    },
    Shortcut {
        label: "CLOCK",
        name: "Clock",
        icon: Icon::Clock,
    },
    Shortcut {
        label: "VIDEO",
        name: "Video Player",
        icon: Icon::Video,
    },
    Shortcut {
        label: "TASKS",
        name: "Task Manager",
        icon: Icon::Tasks,
    },
    Shortcut {
        label: "DOOM",
        name: "Doom",
        icon: Icon::Game,
    },
];

fn shortcut(index: usize, height: u16) -> Rect {
    let pitch = ((height - BAR - 40) / 6).min(92);
    Rect::new(
        8,
        BAR + pitch.saturating_sub(82) + index as u16 * pitch,
        156,
        pitch.min(86),
    )
}

fn paint_shortcuts(canvas: &mut Canvas<'_>, hover: Option<usize>, count: usize, height: u16) {
    for (index, item) in SHORTCUTS[..count].iter().enumerate() {
        let tile = shortcut(index, height);
        if tile.intersection(canvas.area).is_none() {
            continue;
        }
        if hover == Some(index) {
            rounded(canvas, tile, 9, 0x57728b);
            rounded(
                canvas,
                Rect::new(tile.x + 1, tile.y + 1, tile.width - 2, tile.height - 2),
                8,
                0x29435f,
            );
        }
        item.icon.paint(canvas, tile.x + 52, tile.y + 4);
        let x = tile.x + (tile.width - item.name.len() as u16 * 12) / 2 + 1;
        canvas.text(x, tile.y + 64, item.name, 2, 0x081424);
        canvas.text(x, tile.y + 62, item.name, 2, 0xf1f6fc);
    }
}

fn wallpaper(canvas: &mut Canvas<'_>, screen: Rect) {
    for y in u32::from(canvas.area.y)..canvas.area.bottom() {
        let level = (screen.height as u32 - y) * 64 / screen.height as u32;
        let color = 0x0d1726 + (level / 5 << 16) + (level / 2 << 8) + level * 2 / 3;
        canvas.fill(
            Rect::new(canvas.area.x, y as u16, canvas.area.width, 1),
            color,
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
    restore: Option<Rect>,
    minimized: bool,
    content: Content,
    outgoing: VecDeque<Input>,
}

impl Window {
    fn new(pid: u32, title: &'static str, x: u16, y: u16) -> Self {
        let (width, height) = if title == "TASKS" {
            (320, 192)
        } else {
            (WIDTH, HEIGHT)
        };
        Self {
            pid,
            title,
            restore: None,
            minimized: false,
            bounds: Rect::new(x, y, width * SCALE + 4, height * SCALE + TITLE + 2),
            content: Content::App(Surface::new(0xdce4eb, width, height)),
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

    fn viewport(&self) -> Rect {
        let area = self.content();
        let Content::App(surface) = &self.content else {
            return area;
        };
        let scale = (u32::from(area.width) * 1024 / u32::from(surface.width))
            .min(u32::from(area.height) * 1024 / u32::from(surface.height));
        let width = (scale * u32::from(surface.width) / 1024) as u16;
        let height = (scale * u32::from(surface.height) / 1024) as u16;
        Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        )
    }

    fn resize(&mut self, bounds: Rect) {
        self.bounds = bounds;
        let area = self.content();
        if let Content::Console(terminal) = &mut self.content {
            terminal.resize(area);
        }
    }

    fn slot(&self) -> usize {
        SHORTCUTS
            .iter()
            .position(|item| item.label == self.title)
            .unwrap()
    }
    fn display_name(&self, available: u16) -> &'static str {
        let name = SHORTCUTS[self.slot()].name;
        if name.len() * 12 > usize::from(available) {
            "Tasks"
        } else {
            name
        }
    }
    fn task(&self) -> Rect {
        let slot = self.slot();
        Rect::new(
            220 + (if slot == 4 { 3 } else { slot }) as u16 * 126,
            6,
            120,
            30,
        )
    }

    fn button(&self, index: u16) -> Rect {
        Rect::new(
            self.bounds.x + self.bounds.width - 30 - index * 29,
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
            if focused { 0x304964 } else { 0x233246 },
        );
        canvas.text(
            x + 12,
            y + 10,
            self.display_name(width.saturating_sub(104)),
            2,
            0xffffff,
        );
        let close = self.button(0);
        canvas.fill(close, if focused { 0xa43f50 } else { 0x203449 });
        let max = self.button(1);
        let min = self.button(2);
        canvas.fill(min, 0x203449);
        canvas.fill(Rect::new(min.x + 6, min.y + 14, 11, 2), 0xffffff);
        canvas.fill(max, 0x203449);
        if self.restore.is_some() {
            canvas.fill(Rect::new(max.x + 9, max.y + 4, 10, 9), 0xffffff);
            canvas.fill(Rect::new(max.x + 10, max.y + 6, 8, 6), 0x203449);
        }
        let offset = if self.restore.is_some() { 2 } else { 0 };
        canvas.fill(
            Rect::new(max.x + 6 - offset, max.y + 6 + offset, 11, 10),
            0xffffff,
        );
        canvas.fill(
            Rect::new(max.x + 7 - offset, max.y + 8 + offset, 9, 7),
            0x203449,
        );
        canvas.text(close.x + 6, close.y + 4, "X", 2, 0xe9f3fc);
        match &self.content {
            Content::App(surface) => {
                canvas.fill(self.content(), 0x142333);
                canvas.scaled_surface(
                    self.viewport(),
                    &surface.pixels,
                    surface.width,
                    surface.height,
                );
            }
            Content::Console(terminal) => terminal.paint(canvas, self.content(), focused),
        }
        if self.restore.is_none() {
            for row in 0..4 {
                canvas.fill(
                    Rect::new(x + width - 4 - row * 3, y + height - 4, 2, 2),
                    0x528b9c,
                );
                canvas.fill(
                    Rect::new(x + width - 13 + row * 3, y + height - 4 - row * 3, 2, 2),
                    0x528b9c,
                );
            }
        }
    }
}

fn cursor_damage(cursor: Rect) -> Rect {
    Rect::new(
        cursor.x.saturating_sub(8),
        cursor.y.saturating_sub(8),
        24,
        24,
    )
}

struct Desktop {
    screen: Rect,
    windows: Vec<Window>,
    cursor: Rect,
    damage: Option<Rect>,
    left: bool,
    dragging: Option<Drag>,
    doom_installed: bool,
    captured: Option<u32>,
    key_owner: [Option<u32>; 512],
    status: &'static str,
}

impl Desktop {
    fn shortcut_count(&self) -> usize {
        SHORTCUTS.len() - usize::from(!self.doom_installed)
    }

    fn refresh_packages(&mut self) {
        let installed = Path::new(DOOM).is_file();
        if self.doom_installed != installed {
            self.doom_installed = installed;
            self.status = "";
            self.invalidate(self.screen);
        }
    }

    fn minimize(&mut self) {
        let mut window = self.windows.pop().unwrap();
        window.minimized = true;
        self.windows.insert(0, window);
        self.invalidate(self.screen);
    }

    fn maximize(&mut self) {
        let window = self.windows.last_mut().unwrap();
        let bounds = window.restore.take().unwrap_or_else(|| {
            window.restore = Some(window.bounds);
            Rect::new(0, BAR, self.screen.width, self.screen.height - BAR)
        });
        window.resize(bounds);
        self.invalidate(self.screen);
    }

    fn active(&self) -> Option<&Window> {
        self.windows.last().filter(|w| !w.minimized)
    }

    fn launch(&mut self, index: usize) -> io::Result<()> {
        self.status = "";
        self.invalidate(self.screen);
        self.dragging = None;

        match index {
            0 => self.open_terminal()?,
            1 | 2 | 4 => {
                let title = SHORTCUTS[index].label;
                if let Some(window) = self.windows.iter().position(|window| window.title == title) {
                    self.focus(window);
                } else {
                    let path = if index == 4 {
                        "/bin/ctm"
                    } else if index == 1 {
                        "/bin/desktop-counter"
                    } else {
                        "/bin/desktop-clock"
                    };
                    let pid = os::spawn(Path::new(path), &[] as &[&str])?;
                    let x = if index == 4 {
                        (self.screen.width - 644) / 2
                    } else {
                        (self.screen.width - WINDOW_WIDTH * 2 - 32) / 2
                            + (index as u16 - 1) * (WINDOW_WIDTH + 32)
                    };
                    let window = Window::new(pid, title, x, BAR + 12);
                    self.windows.push(window);
                }
            }
            3 => self.foreground("/bin/bad-apple", &[]),
            5 if Path::new(DOOM).is_file() => self.foreground(DOOM, &[]),
            5 => self.status = "INSTALL DOOM WITH postman -i doom",
            _ => unreachable!(),
        }
        Ok(())
    }

    fn terminal_fullscreen(&self) -> bool {
        matches!(self.active().map(|window| &window.content),
            Some(Content::Console(terminal)) if terminal.fullscreen())
    }

    fn play_video(&mut self, file: &str, fullscreen: bool) {
        let title = SHORTCUTS[3].label;
        if let Some(index) = self.windows.iter().position(|w| w.title == title) {
            self.focus(index);
            self.status = "CLOSE CURRENT VIDEO FIRST";
        } else if fullscreen {
            self.foreground("/bin/ffplay", &["-autoexit", "-fs", file]);
        } else {
            match os::spawn(Path::new("/bin/ffplay"), &["-autoexit", file]) {
                Ok(pid) => {
                    self.status = "";
                    self.windows.push(Window::new(pid, title, 32, BAR + 12));
                }
                Err(_) => self.status = "CANNOT START FFPLAY",
            }
        }
        self.invalidate(self.screen);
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
        if index + 1 != self.windows.len() || self.windows[index].minimized {
            let mut window = self.windows.remove(index);
            window.minimized = false;
            self.windows.push(window);
            self.invalidate(self.screen);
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
        let window = Window {
            pid,
            title: "TERMINAL",
            restore: None,
            minimized: false,
            bounds: Rect::new(
                (self.screen.width - TERMINAL_WIDTH) / 2,
                self.screen.height - TERMINAL_HEIGHT - 44,
                TERMINAL_WIDTH,
                TERMINAL_HEIGHT,
            ),
            content: Content::Console(Terminal::new()),
            outgoing: VecDeque::new(),
        };
        self.windows.push(window);
        Ok(())
    }

    fn key(&mut self, code: u16, pressed: bool, text: Option<char>) {
        if code == 0x0f && !self.terminal_fullscreen() {
            if pressed && let Some(index) = self.windows.iter().position(|w| !w.minimized) {
                self.focus(index);
            }
            return;
        }
        let Some(owner) = self.key_owner.get_mut(usize::from(code)) else {
            return;
        };
        if owner.is_none()
            && let Some(window) = self.windows.last_mut().filter(|w| !w.minimized)
            && let Content::Console(terminal) = &mut window.content
        {
            if pressed && terminal.fullscreen() {
                terminal.application_key(code, text);
            } else if pressed {
                match code {
                    0x149 => terminal.page(1),
                    0x151 => terminal.page(-1),
                    0x147 | 0x148 | 0x14b | 0x14d | 0x14f | 0x150 | 0x153 => {
                        terminal.application_key(code, text);
                    }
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
            *owner = owner.or_else(|| {
                self.windows
                    .last()
                    .filter(|w| !w.minimized)
                    .map(|window| window.pid)
            });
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
            .any(|window| !window.minimized && window.bounds.contains(x, y))
        {
            return None;
        }
        (0..self.shortcut_count()).find(|&index| shortcut(index, self.screen.height).contains(x, y))
    }

    fn mouse(&mut self, dx: i32, dy: i32, buttons: u8, wheel: i32) -> io::Result<()> {
        let old_cursor = self.cursor;
        let old_shortcut = self.shortcut_at(old_cursor.x, old_cursor.y);
        self.cursor.x = shift(old_cursor.x, dx, self.screen.width - 1);
        self.cursor.y = shift(old_cursor.y, dy, self.screen.height - 1);
        if old_cursor != self.cursor {
            self.invalidate(cursor_damage(old_cursor).union(cursor_damage(self.cursor)));
        }
        let left = buttons & 1 != 0;
        let press = left && !self.left;
        self.left = left;
        let (x, y) = (self.cursor.x, self.cursor.y);
        let hovered = self.shortcut_at(x, y);
        if old_shortcut != hovered {
            for index in [old_shortcut, hovered].into_iter().flatten() {
                self.invalidate(shortcut(index, self.screen.height));
            }
        }

        if let Some(drag) = self.dragging {
            if !left {
                self.dragging = None;
            }
            if let Some(window) = self
                .windows
                .iter_mut()
                .find(|window| window.pid == drag.pid)
            {
                let minimum = match window.content {
                    Content::Console(_) => (
                        terminal_window::MIN_WIDTH + 4,
                        terminal_window::MIN_HEIGHT + TITLE + 2,
                    ),
                    Content::App(_) => (200, HEIGHT + TITLE + 2),
                };
                let bounds = drag.bounds(x, y, self.screen, minimum);
                if window.bounds != bounds {
                    let old = window.damage();
                    window.resize(bounds);
                    let damage = old.union(window.damage());
                    self.invalidate(damage);
                }
            }
            return Ok(());
        }
        if press && let Some(index) = self.windows.iter().position(|w| w.task().contains(x, y)) {
            if index + 1 == self.windows.len() && !self.windows[index].minimized {
                self.minimize();
            } else {
                self.focus(index);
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
                .rposition(|window| !window.minimized && window.bounds.contains(x, y))
        {
            self.focus(index);
            let window = self.windows.last_mut().unwrap();
            if window.button(0).contains(x, y) {
                if matches!(window.content, Content::Console(_)) {
                    return os::terminate(window.pid);
                }
                window.enqueue(Input::Close);
                return Ok(());
            }
            if window.button(1).contains(x, y) {
                self.maximize();
                return Ok(());
            }
            if window.button(2).contains(x, y) {
                self.minimize();
                return Ok(());
            }
            if window.restore.is_none()
                && let Some(drag) = Drag::start(window.pid, window.bounds, x, y)
            {
                self.dragging = Some(drag);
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
                .find(|window| !window.minimized && window.bounds.contains(x, y))
                .map(|window| window.pid)
        });
        if let Some(window) = self
            .windows
            .iter_mut()
            .find(|window| Some(window.pid) == target)
        {
            let content = window.content();
            let view = window.viewport();
            let (local_x, local_y) = if let Content::App(surface) = &window.content
                && view.contains(x, y)
            {
                (
                    ((x - view.x) as u32 * surface.width as u32 / view.width as u32) as u16,
                    ((y - view.y) as u32 * surface.height as u32 / view.height as u32) as u16,
                )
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
                self.invalidate(window.task());
                self.invalidate(window.damage());
                if self.captured == Some(window.pid) {
                    self.captured = None;
                }
                if self.dragging.is_some_and(|drag| drag.pid == window.pid) {
                    self.dragging = None;
                }
                if matches!(window.content, Content::Console(_)) {
                    self.refresh_packages();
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
        wallpaper(canvas, self.screen);
        canvas.fill(Rect::new(0, 0, self.screen.width, BAR), 0x101a29);
        canvas.fill(Rect::new(0, BAR - 1, self.screen.width, 1), 0x384b61);
        canvas.text(20, 15, "PotomPridumauOS", 2, 0xffffff);
        paint_shortcuts(
            canvas,
            self.shortcut_at(self.cursor.x, self.cursor.y),
            self.shortcut_count(),
            self.screen.height,
        );
        canvas.text(
            20,
            self.screen.height - 32,
            if self.status.is_empty() {
                "F4 Tasks    Tab Switch    PgUp/PgDn Scroll    Esc Exit"
            } else {
                self.status
            },
            2,
            0x91a8bf,
        );
        for (index, window) in self.windows.iter().enumerate() {
            let focused = index + 1 == self.windows.len() && !window.minimized;
            let task = window.task();
            rounded(canvas, task, 5, if focused { 0x304964 } else { 0x1b2b40 });
            canvas.text(
                task.x + 12,
                task.y + 8,
                window.display_name(task.width - 24),
                2,
                if window.minimized { 0x8da4b8 } else { 0xffffff },
            );
            if !window.minimized {
                canvas.fill(
                    Rect::new(task.x, task.y + 28, task.width, 2),
                    if focused { 0x60ebc3 } else { 0x548297 },
                );
                if canvas.area.intersection(window.damage()).is_some() {
                    window.paint(canvas, focused);
                }
            }
        }
        let (x, y) = (self.cursor.x, self.cursor.y);
        let drag = self.dragging.or_else(|| {
            if self.captured.is_some() {
                return None;
            }
            let window = self
                .windows
                .iter()
                .rev()
                .find(|w| !w.minimized && w.bounds.contains(x, y))?;
            if window.restore.is_some() {
                return None;
            }
            Drag::start(window.pid, window.bounds, x, y)
        });
        if !drag.is_some_and(|d| d.paint_resize_cursor(canvas, x, y)) {
            pointer(canvas, self.cursor);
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
        doom_installed: Path::new(DOOM).is_file(),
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
            // Display ownership and shared surfaces require a direct child.
            if let [std_demo::desktop::PLAY_VIDEO, fullscreen @ 0..=1, path @ ..] =
                &packet[..length]
                && desktop
                    .windows
                    .iter()
                    .any(|w| w.pid == sender && matches!(w.content, Content::Console(_)))
                && let Ok(file) = std::str::from_utf8(path)
                && file.starts_with('/')
            {
                desktop.play_video(file, *fullscreen == 1);
                continue;
            }
            // Only the compositor-launched manager may control sibling windows.
            if desktop
                .windows
                .iter()
                .any(|w| w.pid == sender && w.title == "TASKS")
            {
                match packet[..length] {
                    [5, a, b, c, d] => {
                        let pid = u32::from_le_bytes([a, b, c, d]);
                        if pid != sender && desktop.windows.iter().any(|w| w.pid == pid) {
                            let _ = os::terminate(pid);
                        }
                    }
                    [6, index @ 0..=2] => {
                        if desktop.launch(index as usize).is_err() {
                            desktop.status = "CANNOT START TASK";
                        }
                    }
                    _ => {}
                }
            }
            if let Some(window) = desktop
                .windows
                .iter_mut()
                .find(|window| window.pid == sender)
                && let Content::App(surface) = &mut window.content
                && surface.receive(sender, &packet[..length])
                && !window.minimized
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
                terminal_damage = Some((window.content(), window.minimized));
            }
        }
        if let Some((damage, hidden)) = terminal_damage {
            desktop.refresh_packages();
            if !hidden {
                desktop.invalidate(damage);
            }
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
                    desktop.launch(5)?;
                }
                Some(gui::Event::Key {
                    scan_code: 0x3e,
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
