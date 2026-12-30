#![feature(potompridumau_gui, potompridumau_process)]

use potom_gui_toolkit::animation::{color, mix};
use std::collections::VecDeque;
use std::io;
use std::os::potompridumau::{self as os, gui, ipc, terminal};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};
#[path = "desktop/motion.rs"]
mod motion;
use motion::{Highlight, Motion};
use std_demo::desktop::{
    EDITOR, FILE_SAVED, FILES, HEIGHT, Input, LARGE_HEIGHT, LARGE_WIDTH, OPEN_FILE, PLAYER,
    Surface, WIDTH, send_input,
};
use std_demo::graphics::{Canvas, Rect, pointer, present, shift};
use std_demo::icons::Icon;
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

fn rounded(c: &mut Canvas<'_>, r: Rect, radius: u16, color: u32) {
    let radius = radius.min(r.width / 2).min(r.height / 2);
    c.fill(
        Rect::new(r.x, r.y + radius, r.width, r.height - 2 * radius),
        color,
    );
    let mut inset = radius;
    for row in 0..radius {
        let dy = radius - row;
        while inset > 0 && (radius - inset + 1).pow(2) + dy.pow(2) <= radius.pow(2) + radius {
            inset -= 1;
        }
        for y in [r.y + row, r.y + r.height - 1 - row] {
            c.fill(Rect::new(r.x + inset, y, r.width - 2 * inset, 1), color);
        }
    }
}

enum Launch {
    Terminal,
    Window(&'static str),
    Foreground(&'static str),
}

struct Shortcut {
    launch: Launch,
    label: &'static str,
    name: &'static str,
    icon: &'static str,
}
const SHORTCUTS: [Shortcut; 8] = [
    Shortcut {
        label: "TERMINAL",
        name: "Terminal",
        icon: "terminal",
        launch: Launch::Terminal,
    },
    Shortcut {
        label: "COUNTER",
        name: "Counter",
        icon: "counter",
        launch: Launch::Window("/bin/desktop-counter"),
    },
    Shortcut {
        label: "CLOCK",
        name: "Clock",
        icon: "clock",
        launch: Launch::Window("/bin/desktop-clock"),
    },
    Shortcut {
        label: "VIDEO",
        name: "Media Player",
        icon: "video",
        launch: Launch::Window("/bin/desktop-player"),
    },
    Shortcut {
        label: "TASKS",
        name: "Task Manager",
        icon: "tasks",
        launch: Launch::Window("/bin/ctm"),
    },
    Shortcut {
        label: "FILES",
        name: "Files",
        icon: "files",
        launch: Launch::Window("/bin/desktop-files"),
    },
    Shortcut {
        label: "EDITOR",
        name: "Text Editor",
        icon: "editor",
        launch: Launch::Window("/bin/desktop-editor"),
    },
    Shortcut {
        label: "DOOM",
        name: "Doom",
        icon: "game",
        launch: Launch::Foreground(DOOM),
    },
];

fn shortcut(index: usize, height: u16) -> Rect {
    let rows = ((height - BAR - 40) / 80).clamp(1, SHORTCUTS.len() as u16);
    let pitch = ((height - BAR - 40) / rows).min(92);
    Rect::new(
        8 + index as u16 / rows * 160,
        BAR + pitch.saturating_sub(82) + index as u16 % rows * pitch,
        156,
        pitch.min(86),
    )
}

fn paint_shortcuts(
    canvas: &mut Canvas<'_>,
    icons: &[Icon],
    highlight: &[Highlight],
    count: usize,
    height: u16,
) {
    for (index, item) in SHORTCUTS[..count].iter().enumerate() {
        let tile = shortcut(index, height);
        if tile.intersection(canvas.area).is_none() {
            continue;
        }
        let strength = highlight[index].value;
        if strength > 0 {
            let base = wallpaper_color(tile.y + tile.height / 2, height);
            rounded(canvas, tile, 9, color(base, 0x648faa, strength));
            rounded(
                canvas,
                Rect::new(tile.x + 1, tile.y + 1, tile.width - 2, tile.height - 2),
                8,
                color(base, 0x29435f, strength),
            );
        }
        icons[index].paint(canvas, tile.x + 52, tile.y + 4 - mix(0, 3, strength));
        let x = tile.x + (tile.width - item.name.len() as u16 * 12) / 2 + 1;
        canvas.text(x, tile.y + 64, item.name, 2, 0x081424);
        canvas.text(x, tile.y + 62, item.name, 2, 0xf1f6fc);
    }
}

fn wallpaper_color(y: u16, height: u16) -> u32 {
    let level = u32::from(height.saturating_sub(y)) * 64 / u32::from(height);
    0x0d1726 + (level / 5 << 16) + (level / 2 << 8) + level * 2 / 3
}

fn wallpaper(canvas: &mut Canvas<'_>, screen: Rect) {
    for y in u32::from(canvas.area.y)..canvas.area.bottom() {
        let color = wallpaper_color(y as u16, screen.height);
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
    motion: Option<Motion>,
    highlight: Highlight,
    controls: [Highlight; 3],
    waiting_since: Option<Instant>,
    content: Content,
    outgoing: VecDeque<Input>,
}

impl Window {
    fn new(pid: u32, title: &'static str, x: u16, y: u16) -> Self {
        let (width, height) = if matches!(title, "TASKS" | "FILES" | "VIDEO" | "EDITOR") {
            (LARGE_WIDTH, LARGE_HEIGHT)
        } else {
            (WIDTH, HEIGHT)
        };
        Self {
            pid,
            title,
            restore: None,
            minimized: false,
            motion: None,
            highlight: Highlight::default(),
            controls: [Highlight::default(); 3],
            waiting_since: Some(Instant::now()),
            bounds: Rect::new(x, y, width * SCALE + 4, height * SCALE + TITLE + 2),
            content: Content::App(Surface::new(0x142333, width, height)),
            outgoing: VecDeque::new(),
        }
    }

    fn visible(&self) -> bool {
        !self.minimized && self.waiting_since.is_none()
    }

    fn content(&self) -> Rect {
        let frame = self.frame();
        Rect::new(
            frame.x + 2,
            frame.y + TITLE,
            frame.width - 4,
            frame.height - TITLE - 2,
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
        match self.title {
            "TASKS" if name.len() * 12 > usize::from(available) => "Tasks",
            "VIDEO" if name.len() * 12 > usize::from(available) => "Player",
            "EDITOR" if name.len() * 12 > usize::from(available) => "Editor",
            _ => name,
        }
    }

    fn button(&self, index: u16) -> Rect {
        let frame = self.frame();
        Rect::new(frame.x + frame.width - 30 - index * 29, frame.y + 5, 23, 22)
    }

    fn damage(&self) -> Rect {
        motion::damage(self.frame())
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
        } = self.frame();
        canvas.fill(Rect::new(x + 5, y + 6, width, height), 0x0b1521);
        canvas.fill(self.frame(), 0xced7df);
        canvas.fill(
            Rect::new(x, y, width, TITLE),
            if focused { 0x304964 } else { 0x233246 },
        );
        if width < 200 || height <= TITLE + 2 {
            canvas.fill(Rect::new(x + 5, y + TITLE - 3, width - 10, 2), 0x60ebc3);
            if width > self.display_name(width).len() as u16 * 6 + 12 {
                canvas.text(x + 6, y + 12, self.display_name(width), 1, 0xffffff);
            }
            canvas.fill(self.content(), 0x142333);
            if height > TITLE + 2
                && let Content::App(surface) = &self.content
            {
                canvas.scaled_surface(
                    self.viewport(),
                    &surface.pixels,
                    surface.width,
                    surface.height,
                );
            }
            return;
        }
        canvas.text(
            x + 12,
            y + 10,
            self.display_name(width.saturating_sub(104)),
            2,
            0xffffff,
        );
        let close = self.button(0);
        canvas.fill(
            close,
            color(
                if focused { 0xa43f50 } else { 0x203449 },
                0xe45668,
                self.controls[0].value,
            ),
        );
        let max = self.button(1);
        let min = self.button(2);
        canvas.fill(min, color(0x203449, 0x48718c, self.controls[2].value));
        canvas.fill(Rect::new(min.x + 6, min.y + 14, 11, 2), 0xffffff);
        let max_fill = color(0x203449, 0x48718c, self.controls[1].value);
        canvas.fill(max, max_fill);
        if self.restore.is_some() {
            canvas.fill(Rect::new(max.x + 9, max.y + 4, 10, 9), 0xffffff);
            canvas.fill(Rect::new(max.x + 10, max.y + 6, 8, 6), max_fill);
        }
        let offset = if self.restore.is_some() { 2 } else { 0 };
        canvas.fill(
            Rect::new(max.x + 6 - offset, max.y + 6 + offset, 11, 10),
            0xffffff,
        );
        canvas.fill(
            Rect::new(max.x + 7 - offset, max.y + 8 + offset, 9, 7),
            max_fill,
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
    icons: [Icon; SHORTCUTS.len()],
    highlight: [Highlight; SHORTCUTS.len()],
    last_frame: Instant,
    departing: Option<Window>,
    windows: Vec<Window>,
    cursor: Rect,
    damage: Option<Rect>,
    left: bool,
    dragging: Option<Drag>,
    doom_installed: bool,
    captured: Option<u32>,
    pointer_owner: Option<u32>,
    key_owner: [Option<u32>; 512],
    status: &'static str,
}

impl Desktop {
    fn task(&self, window: &Window) -> Rect {
        // Keep buttons in shortcut order even when focus changes the Z order.
        let slot = window.slot();
        let rank = self.windows.iter().filter(|w| w.slot() < slot).count() as u16;
        let pitch = ((self.screen.width - 212) / self.windows.len() as u16).min(126);
        Rect::new(212 + rank * pitch, 6, pitch - 6, 30)
    }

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
        let task = self.task(self.windows.last().unwrap());
        let mut window = self.windows.pop().unwrap();
        if window.waiting_since.is_none() {
            window.transition(window.frame(), window.dock(task));
        }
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
        let from = window.frame();
        window.motion = None;
        window.resize(bounds);
        window.transition(from, bounds);
        self.invalidate(self.screen);
    }

    fn active(&self) -> Option<&Window> {
        self.windows.last().filter(|w| !w.minimized)
    }

    fn launch(&mut self, index: usize) -> io::Result<()> {
        self.open(index, None)
    }

    fn open(&mut self, index: usize, file: Option<&str>) -> io::Result<()> {
        self.status = "";
        self.invalidate(self.screen);
        self.dragging = None;

        self.departing = None;
        if index == usize::from(PLAYER) && file == Some("/video/bad-apple.pav") {
            self.foreground("/bin/bad-apple", &[]);
            return Ok(());
        }
        let item = &SHORTCUTS[index];
        match item.launch {
            Launch::Terminal => self.open_terminal()?,
            Launch::Window("/bin/desktop-player")
                if !Path::new("/bin/desktop-player").is_file() =>
            {
                self.status = "MEDIA PLAYER UNAVAILABLE   BUILD WITH MEDIA=1";
            }
            Launch::Window(path) => {
                if let Some(window) = self.windows.iter().position(|w| w.title == item.label) {
                    self.focus(window);
                    if let Some(file) = file {
                        let mut message = vec![OPEN_FILE];
                        message.extend_from_slice(file.as_bytes());
                        if ipc::send(self.windows.last().unwrap().pid, &message).is_err() {
                            self.status = "WINDOW BUSY   TRY OPENING AGAIN";
                        }
                    }
                } else {
                    let pid = match os::spawn(Path::new(path), file.as_slice()) {
                        Ok(pid) => pid,
                        Err(error) => {
                            eprintln!("desktop: {path}: {error}");
                            self.status = "CANNOT START TASK";
                            return Ok(());
                        }
                    };
                    let mut window = Window::new(pid, item.label, 0, BAR + 12);
                    window.bounds.width = window.bounds.width.min(self.screen.width);
                    let room = self.screen.width - window.bounds.width;
                    window.bounds.x = match item.label {
                        "FILES" => (room / 2).max(room.min(164)),
                        "COUNTER" => (room - WINDOW_WIDTH - 32) / 2,
                        "CLOCK" => (room + WINDOW_WIDTH + 32) / 2,
                        _ => room / 2,
                    };
                    self.windows.push(window);
                }
            }
            Launch::Foreground(DOOM) if !Path::new(DOOM).is_file() => {
                self.status = "INSTALL DOOM WITH postman -i doom";
            }
            Launch::Foreground(path) => self.foreground(path, &[]),
        }
        Ok(())
    }

    fn terminal_fullscreen(&self) -> bool {
        matches!(self.active().map(|window| &window.content),
            Some(Content::Console(terminal)) if terminal.fullscreen())
    }

    fn play_video(&mut self, file: &str, fullscreen: bool) {
        self.departing = None;
        let title = SHORTCUTS[3].label;
        if !fullscreen {
            if self.open(PLAYER.into(), Some(file)).is_err() {
                self.status = "CANNOT START MEDIA PLAYER";
            }
        } else if let Some(index) = self.windows.iter().position(|w| w.title == title) {
            self.focus(index);
            self.status = "CLOSE CURRENT VIDEO FIRST";
        } else {
            self.foreground("/bin/ffplay", &["-autoexit", "-fs", file]);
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
            let task = self.task(&self.windows[index]);
            let mut window = self.windows.remove(index);
            if window.minimized {
                window.waiting_since = None;
                let from = window.motion.map_or_else(|| window.dock(task), |m| m.frame);
                window.transition(from, window.bounds);
            }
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
        let mut window = Window {
            pid,
            title: "TERMINAL",
            restore: None,
            minimized: false,
            motion: None,
            highlight: Highlight::default(),
            controls: [Highlight::default(); 3],
            waiting_since: None,
            bounds: Rect::new(
                (self.screen.width - TERMINAL_WIDTH) / 2,
                self.screen.height - TERMINAL_HEIGHT - 44,
                TERMINAL_WIDTH,
                TERMINAL_HEIGHT,
            ),
            content: Content::Console(Terminal::new()),
            outgoing: VecDeque::new(),
        };
        window.appear();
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
            .any(|window| window.visible() && window.frame().contains(x, y))
        {
            return None;
        }
        (0..self.shortcut_count()).find(|&index| shortcut(index, self.screen.height).contains(x, y))
    }

    fn mouse(&mut self, dx: i32, dy: i32, buttons: u8, wheel: i32) -> io::Result<()> {
        let old_cursor = self.cursor;

        self.cursor.x = shift(old_cursor.x, dx, self.screen.width - 1);
        self.cursor.y = shift(old_cursor.y, dy, self.screen.height - 1);
        if old_cursor != self.cursor {
            self.invalidate(cursor_damage(old_cursor).union(cursor_damage(self.cursor)));
        }
        let left = buttons & 1 != 0;
        let press = left && !self.left;
        self.left = left;
        if press && let Some(window) = self.departing.take() {
            self.invalidate(window.damage());
            if window.frame().contains(self.cursor.x, self.cursor.y) {
                return Ok(());
            }
        }
        let (x, y) = (self.cursor.x, self.cursor.y);
        // A client needs one leave event even when the pointer jumps directly
        // from its content into another window or onto the wallpaper.
        let under_pointer = self
            .windows
            .iter()
            .rev()
            .find(|w| w.visible() && w.frame().contains(x, y))
            .map(|w| w.pid);
        if self.captured.is_none()
            && let Some(pid) = self.pointer_owner.take()
            && let Some(window) = self.windows.iter_mut().find(|w| w.pid == pid)
        {
            if under_pointer != Some(pid) || !window.viewport().contains(x, y) {
                window.enqueue(Input::Pointer {
                    x: u16::MAX,
                    y: u16::MAX,
                    buttons: 0,
                    wheel: 0,
                });
            } else {
                self.pointer_owner = Some(pid);
            }
        }
        let hovered = self.shortcut_at(x, y);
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
        if press
            && let Some(index) = self
                .windows
                .iter()
                .position(|w| self.task(w).contains(x, y))
        {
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
                .rposition(|window| window.visible() && window.frame().contains(x, y))
        {
            self.focus(index);
            let window = self.windows.last_mut().unwrap();
            if window.frame().width < 200 || window.frame().height <= TITLE + 2 {
                return Ok(());
            }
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
            if window.motion.is_none()
                && window.restore.is_none()
                && let Some(drag) = Drag::start(window.pid, window.bounds, x, y)
            {
                self.dragging = Some(drag);
                return Ok(());
            }
            if window.content().contains(x, y) {
                self.captured = Some(window.pid);
            }
        }

        let target = self.captured.or(if left { None } else { under_pointer });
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
                Content::App(_) => {
                    self.pointer_owner = Some(window.pid);
                    window.enqueue(Input::Pointer {
                        x: local_x,
                        y: local_y,
                        buttons,
                        wheel: wheel as i8,
                    })
                }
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
                let mut window = self.windows.remove(index);
                println!("desktop: {} {status:?}", window.title);
                self.invalidate(self.screen);
                if self.captured == Some(window.pid) {
                    self.captured = None;
                }
                if self.pointer_owner == Some(window.pid) {
                    self.pointer_owner = None;
                }
                if self.dragging.is_some_and(|drag| drag.pid == window.pid) {
                    self.dragging = None;
                }
                if matches!(window.content, Content::Console(_)) {
                    self.refresh_packages();
                }
                if index == self.windows.len() && window.visible() {
                    window.depart();
                    self.departing = Some(window);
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
            &self.icons,
            &self.highlight,
            self.shortcut_count(),
            self.screen.height,
        );
        canvas.text(
            20,
            self.screen.height - 32,
            if !self.status.is_empty() {
                self.status
            } else if self.active().is_some_and(|w| w.title == "FILES") {
                "Enter Open   E Edit   P Preview   V View   Esc Back"
            } else if self.active().is_some_and(|w| w.title == "EDITOR") {
                "Ctrl+S Save   Ctrl+P Preview   Ctrl+Z Undo   Esc Close"
            } else if self.active().is_some_and(|w| w.title == "VIDEO") {
                "Space Pause   Arrows Seek/Volume   M Mute   Esc Close"
            } else {
                "F2 Media   F4 Tasks   F5 Files   F6 Editor   Tab Switch"
            },
            2,
            0x91a8bf,
        );
        for (index, window) in self.windows.iter().enumerate() {
            let focused = index + 1 == self.windows.len() && !window.minimized;
            let task = self.task(window);
            rounded(
                canvas,
                task,
                5,
                color(
                    if focused { 0x304964 } else { 0x1b2b40 },
                    0x456581,
                    window.highlight.value,
                ),
            );
            let label = window.display_name(task.width - 6);
            let scale = if label.len() * 12 <= usize::from(task.width - 6) {
                2
            } else {
                1
            };
            canvas.text(
                task.x + (task.width - label.len() as u16 * 6 * scale) / 2,
                task.y + (task.height - 7 * scale) / 2,
                label,
                scale,
                if window.minimized { 0x8da4b8 } else { 0xffffff },
            );
            if !window.minimized {
                canvas.fill(
                    Rect::new(task.x, task.y + 28, task.width, 2),
                    if focused { 0x60ebc3 } else { 0x548297 },
                );
                if window.visible() && canvas.area.intersection(window.damage()).is_some() {
                    window.paint(canvas, focused);
                }
            }
        }
        for window in self
            .windows
            .iter()
            .filter(|w| w.minimized && w.motion.is_some())
            .chain(self.departing.iter())
        {
            if canvas.area.intersection(window.damage()).is_some() {
                window.paint(canvas, true);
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
                .find(|w| w.visible() && w.frame().contains(x, y))?;
            if window.restore.is_some() || window.motion.is_some() {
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
        highlight: [Highlight::default(); SHORTCUTS.len()],
        last_frame: Instant::now(),
        departing: None,
        icons: SHORTCUTS.each_ref().map(|item| Icon::load(item.icon)),
        windows: Vec::new(),
        cursor: Rect::new(screen.width / 2, screen.height / 2, 11, 16),
        damage: Some(screen),
        left: false,
        dragging: None,
        doom_installed: Path::new(DOOM).is_file(),
        captured: None,
        pointer_owner: None,
        key_owner: [None; 512],
        status: "",
    };
    let mut packet = [0; ipc::MAX_MESSAGE_BYTES];
    let mut staging = vec![0; usize::from(LARGE_WIDTH) * usize::from(LARGE_HEIGHT)];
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
            let sender_slot = desktop
                .windows
                .iter()
                .find(|w| w.pid == sender)
                .map(|w| w.slot() as u8);
            // File associations never grant arbitrary process launch or sibling access.
            if let [OPEN_FILE, target, path @ ..] = &packet[..length]
                && let Ok(file) = std::str::from_utf8(path)
                && file.starts_with('/')
                && !file.contains('\0')
            {
                match (sender_slot, *target) {
                    (Some(FILES), EDITOR | PLAYER) | (Some(0), EDITOR) => {
                        desktop.open((*target).into(), Some(file))?
                    }
                    (Some(EDITOR), FILES) => {
                        if let Some(files) = desktop.windows.iter().find(|w| w.title == "FILES") {
                            packet[1] = FILE_SAVED;
                            let _ = ipc::send(files.pid, &packet[1..length]);
                        }
                    }
                    _ => {}
                }
                continue;
            }
            if packet[..length] == [6, FILES] && matches!(sender_slot, Some(EDITOR | PLAYER)) {
                desktop.launch(FILES.into())?;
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
                    [6, index @ (0..=2 | PLAYER | FILES | EDITOR)] => {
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
                && surface.receive(sender, &packet[..length], &mut staging)
            {
                let first = window.waiting_since.take().is_some();
                if window.minimized {
                    continue;
                }
                let damage = if first {
                    window.appear();
                    window.damage()
                } else {
                    window.content()
                };
                desktop.invalidate(damage);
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
                }) if !desktop.terminal_fullscreen()
                    && !desktop
                        .active()
                        .is_some_and(|w| matches!(w.title, "FILES" | "EDITOR" | "VIDEO")) =>
                {
                    if let Some(editor) = desktop.windows.iter().position(|w| w.title == "EDITOR") {
                        desktop.focus(editor);
                        desktop.status = "CLOSE THE EDITOR BEFORE EXITING";
                        desktop.invalidate(screen);
                        continue;
                    }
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
                    desktop.launch(7)?;
                }
                Some(gui::Event::Key {
                    scan_code: code @ 0x3e..=0x40,
                    pressed: true,
                    ..
                }) => {
                    desktop.launch(usize::from(code - 0x3a))?;
                }
                Some(gui::Event::Key {
                    scan_code: 0x41,
                    pressed: true,
                    ..
                }) => {
                    desktop.foreground("/bin/bad-apple", &[]);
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
        desktop.animate(Instant::now());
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
