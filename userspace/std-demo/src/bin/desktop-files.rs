//! A desktop client. All filesystem operations run in this process.
use potom_gui_toolkit::animation::{self, FRAME_INTERVAL};
use potom_gui_toolkit::{Canvas, Rect, widgets::Event};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std_demo::desktop::{Client, EDITOR, LARGE_HEIGHT, LARGE_WIDTH, Message, PLAYER, request_file};
use std_demo::icons::Icon;

#[path = "desktop/files_view.rs"]
mod view;
use view::{Assets, Control, View, control};

const INK: u32 = 0x112035;
const PANEL: u32 = 0x192e45;
const BORDER: u32 = 0x435b78;
const MUTED: u32 = 0xa3bbd1;
const WHITE: u32 = 0xf4f8ff;
const MINT: u32 = 0x60ebc3;
const ROWS: usize = 8;
const ROW_Y: u16 = 44;
const ROW_H: u16 = 16;
const PLACES: [(&str, &str); 4] = [
    ("Root", "/"),
    ("Data", "/data"),
    ("Programs", "/bin"),
    ("Examples", "/examples"),
];

const OK: Rect = Rect::new(174, 105, 48, 16);
const CANCEL: Rect = Rect::new(226, 105, 48, 16);

struct Entry {
    name: String,
    folder: bool,
    size: u64,
}

// Keep file activation and the grid/list icons in agreement, including FAT names.
enum Kind {
    Text,
    Markdown,
    Audio,
    Video,
    Other,
}
fn kind(name: &str) -> Kind {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return Kind::Other;
    };
    match ext.to_ascii_lowercase().as_str() {
        "md" | "markdown" | "mdown" => Kind::Markdown,
        "txt" | "log" | "ini" | "cfg" | "conf" | "csv" | "json" | "toml" | "yaml" | "yml"
        | "xml" | "html" | "css" | "js" | "py" | "sh" | "c" | "cpp" | "h" | "rs" | "lua"
        | "asm" | "s" | "svg" => Kind::Text,
        "wav" | "mp3" | "flac" | "ogg" | "oga" | "m4a" | "mka" => Kind::Audio,
        "mp4" | "m4v" | "mov" | "mkv" | "webm" | "y4m" => Kind::Video,
        _ => Kind::Other,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    New,
    Rename,
    Delete,
}
const ACTIONS: [(Action, &str); 3] = [
    (Action::New, "New folder"),
    (Action::Rename, "Rename"),
    (Action::Delete, "Delete"),
];

struct Dialog {
    action: Action,
    name: String,
}

#[derive(Default)]
struct Files {
    path: PathBuf,
    entries: Vec<Entry>,
    selected: usize,
    first: usize,
    limited: bool,
    preview: Option<Vec<String>>,
    dialog: Option<Dialog>,
    error: String,
    left: bool,
    list: bool,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    hover: Option<Control>,
}

fn preview(path: &Path) -> io::Result<Vec<String>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(4097).read_to_end(&mut bytes)?;
    let truncated = bytes.len() > 4096;
    bytes.truncate(4096);
    let mut lines = Vec::new();
    if bytes.is_empty() {
        lines.push("Empty file".into());
    } else if bytes.contains(&0)
        || std::str::from_utf8(&bytes).is_err_and(|err| !truncated || err.error_len().is_some())
    {
        for (i, chunk) in bytes.chunks(10).enumerate() {
            use std::fmt::Write;
            let mut line = format!("{:04x}  ", i * 10);
            for b in chunk {
                let _ = write!(line, "{b:02x} ");
            }
            lines.push(line);
        }
    } else {
        // A UTF-8 sequence can cross the preview boundary.
        if let Err(error) = std::str::from_utf8(&bytes) {
            bytes.truncate(error.valid_up_to());
        }
        for line in String::from_utf8_lossy(&bytes).lines() {
            let mut row = String::new();
            let mut col = 0;
            for ch in line.chars() {
                if col == 37 {
                    lines.push(std::mem::take(&mut row));
                    col = 0;
                }
                row.push(if ch.is_control() { ' ' } else { ch });
                col += 1;
            }
            lines.push(row);
        }
    }
    if truncated {
        lines.push("... first 4 KiB only".into());
    }
    Ok(lines)
}

fn name_ok(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 255
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
}

impl Files {
    fn writable(&self) -> bool {
        self.path.starts_with("/data")
    }
    fn load(&mut self, path: PathBuf, focus: Option<&str>) -> io::Result<()> {
        // Bound both the current and replacement listings on the 2 MiB heap.
        let mut entries = Vec::new();
        let mut limited = false;
        for entry in fs::read_dir(&path)? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| io::ErrorKind::InvalidData)?;
            if name == "." || name == ".." {
                continue;
            }
            if entries.len() == 1024 {
                limited = true;
                break;
            }
            let meta = entry.metadata()?;
            entries.push(Entry {
                name,
                folder: meta.is_dir(),
                size: meta.len(),
            });
        }
        entries.sort_unstable_by(|a, b| {
            b.folder
                .cmp(&a.folder)
                .then_with(|| {
                    a.name
                        .chars()
                        .flat_map(char::to_lowercase)
                        .cmp(b.name.chars().flat_map(char::to_lowercase))
                })
                .then_with(|| a.name.cmp(&b.name))
        });
        let index = entries
            .iter()
            .position(|e| Some(e.name.as_str()) == focus)
            .unwrap_or(0);
        self.entries = entries;
        self.path = path;
        self.limited = limited;
        self.preview = None;
        self.first = 0;
        self.select(index);
        Ok(())
    }
    fn select(&mut self, index: usize) {
        self.selected = index.min(self.entries.len().saturating_sub(1));
        let columns = if self.list { 1 } else { 4 };
        let row = self.selected / columns;
        self.first = (self.first / columns)
            .min(row)
            .max((row + 1).saturating_sub(ROWS / columns))
            * columns;
    }
    fn navigate(&mut self, target: PathBuf) -> io::Result<PathBuf> {
        let previous = self.path.clone();
        let focus = previous
            .strip_prefix(&target)
            .ok()
            .and_then(|p| p.iter().next())
            .and_then(|part| part.to_str());
        self.load(target, focus)?;
        Ok(previous)
    }

    fn visit(&mut self, target: PathBuf) -> io::Result<()> {
        let previous = self.navigate(target)?;
        if previous != self.path {
            if self.back.len() == 32 {
                self.back.remove(0);
            }
            self.back.push(previous);
            self.forward.clear();
        }
        Ok(())
    }

    fn history(&mut self, back: bool) -> io::Result<()> {
        if self.preview.is_some() {
            return self.up();
        }
        let stack = if back { &self.back } else { &self.forward };
        let Some(path) = stack.last().cloned() else {
            return Ok(());
        };
        let current = self.navigate(path)?;
        let (from, to) = if back {
            (&mut self.back, &mut self.forward)
        } else {
            (&mut self.forward, &mut self.back)
        };
        from.pop();
        to.push(current);
        Ok(())
    }

    fn switch_layout(&mut self, list: bool) {
        if self.preview.is_none() && self.list != list {
            self.list = list;
            self.select(self.selected);
        }
    }

    fn up(&mut self) -> io::Result<()> {
        if self.preview.take().is_some() {
            self.first = 0;
            self.select(self.selected);
        } else if let Some(parent) = self.path.parent() {
            self.visit(parent.to_owned())?;
        }
        Ok(())
    }
    fn open(&mut self) -> io::Result<()> {
        if self.preview.is_none()
            && let Some(entry) = self.entries.get(self.selected)
            && !entry.folder
        {
            if self.path == Path::new("/video") && entry.name == "bad-apple.pav" {
                return self.send_to(PLAYER);
            }
            match kind(&entry.name) {
                Kind::Text | Kind::Markdown => return self.send_to(EDITOR),
                Kind::Audio | Kind::Video => return self.send_to(PLAYER),
                Kind::Other => {}
            }
        }
        self.preview_file()
    }
    fn send_to(&self, target: u8) -> io::Result<()> {
        if let Some(entry) = self.entries.get(self.selected)
            && !entry.folder
        {
            request_file(target, &self.path.join(&entry.name))?;
        }
        Ok(())
    }
    fn preview_file(&mut self) -> io::Result<()> {
        if let Some(entry) = self.entries.get(self.selected) {
            let path = self.path.join(&entry.name);
            if entry.folder {
                self.visit(path)?;
            } else {
                self.preview = Some(preview(&path)?);
                self.first = 0;
            }
        }
        Ok(())
    }
    fn prompt(&mut self, action: Action) {
        if !self.writable() || self.preview.is_some() {
            return;
        }
        let name = if action == Action::New {
            String::new()
        } else if let Some(entry) = self.entries.get(self.selected) {
            entry.name.clone()
        } else {
            return;
        };
        self.dialog = Some(Dialog { action, name });
    }
    fn confirm(&mut self) -> io::Result<()> {
        let dialog = self.dialog.as_ref().unwrap();
        let name = dialog.name.clone();
        if dialog.action != Action::Delete && !name_ok(&name) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let target = self.path.join(&name);
        match dialog.action {
            Action::New => fs::create_dir(target)?,
            Action::Rename => {
                let old = self.path.join(&self.entries[self.selected].name);
                if target != old {
                    if target.try_exists()? {
                        return Err(io::ErrorKind::AlreadyExists.into());
                    }
                    fs::rename(old, target)?;
                }
            }
            Action::Delete => {
                if self.entries[self.selected].folder {
                    fs::remove_dir(target)?;
                } else {
                    fs::remove_file(target)?;
                }
            }
        }
        self.dialog = None;
        self.load(self.path.clone(), Some(&name))
    }
    fn scroll(&mut self, delta: isize) {
        if let Some(lines) = &self.preview {
            self.first = self
                .first
                .saturating_add_signed(delta)
                .min(lines.len().saturating_sub(ROWS));
        } else {
            self.select(self.selected.saturating_add_signed(delta));
        }
    }
    fn key(&mut self, code: u16, text: Option<char>) -> io::Result<()> {
        if let Some(dialog) = &mut self.dialog {
            match code {
                0x1c | 0x11c => return self.confirm(),
                1 => self.dialog = None,
                0x0e if dialog.action == Action::Delete => self.dialog = None,
                0x0e => {
                    dialog.name.pop();
                }
                _ if dialog.action != Action::Delete => {
                    if let Some(ch) = text
                        && !ch.is_control()
                        && dialog.name.len() + ch.len_utf8() <= 255
                    {
                        dialog.name.push(ch);
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        match code {
            1 | 0x0e => self.up()?,
            0x14b if !self.list && self.preview.is_none() => self.scroll(-1),
            0x14d if !self.list && self.preview.is_none() => self.scroll(1),
            0x14b => self.up()?,
            0x148 => self.scroll(if self.list || self.preview.is_some() {
                -1
            } else {
                -4
            }),
            0x150 => self.scroll(if self.list || self.preview.is_some() {
                1
            } else {
                4
            }),
            0x149 => self.scroll(-(ROWS as isize)),
            0x151 => self.scroll(ROWS as isize),
            0x147 => self.scroll(-isize::MAX),
            0x14f => self.scroll(isize::MAX),
            0x1c | 0x11c | 0x14d if self.preview.is_none() => self.open()?,
            0x153 => self.prompt(Action::Delete),
            _ => match text {
                Some('v' | 'V') => self.switch_layout(!self.list),
                Some('e' | 'E') => self.send_to(EDITOR)?,
                Some('p' | 'P') if self.preview.is_none() => self.preview_file()?,
                Some('n' | 'N') => self.prompt(Action::New),
                Some('r' | 'R') => self.prompt(Action::Rename),
                _ => {}
            },
        }
        Ok(())
    }
    fn click(&mut self, target: Option<Control>) -> io::Result<()> {
        let Some(target) = target else { return Ok(()) };
        match target {
            Control::Confirm => self.confirm()?,
            Control::Cancel => self.dialog = None,
            Control::Up => self.up()?,
            Control::Back => self.history(true)?,
            Control::Forward => self.history(false)?,
            Control::List => self.switch_layout(true),
            Control::Grid => self.switch_layout(false),
            Control::Reload => {
                if self.preview.is_some() {
                    self.open()?;
                } else {
                    let name = self.entries.get(self.selected).map(|e| e.name.clone());
                    self.load(self.path.clone(), name.as_deref())?;
                }
            }
            Control::Place(i) => self.visit(view::place_path(i).into())?,
            Control::Crumb(i) => {
                if let Some(parent) = self.path.ancestors().nth(i) {
                    self.visit(parent.to_owned())?;
                }
            }
            Control::Action(i) => self.prompt(ACTIONS[i].0),
            Control::Entry(i) => {
                if self.selected == i {
                    self.open()?;
                } else {
                    self.select(i);
                }
            }
        }
        self.hover = None;
        Ok(())
    }
    fn event(&mut self, input: Event, view: &View) -> bool {
        let result = match input {
            Event::Key {
                code,
                pressed: true,
                text,
            } => {
                self.hover = None;
                self.key(code, text)
            }
            Event::Pointer {
                x,
                y,
                buttons,
                wheel,
            } => {
                let target = control(self, view, x, y);
                let was_left = self.left;
                self.left = buttons & 1 != 0;
                if self.left && !was_left {
                    self.click(target)
                } else if wheel != 0 && self.dialog.is_none() {
                    self.hover = None;
                    let step = if self.list || self.preview.is_some() {
                        3
                    } else {
                        4
                    };
                    self.scroll(-isize::from(wheel) * step);
                    Ok(())
                } else {
                    let changed = self.hover != target;
                    self.hover = target;
                    return changed;
                }
            }
            _ => return false,
        };
        self.error = result.err().map_or_else(String::new, |err| err.to_string());
        true
    }
}

fn short(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let end = text.chars().count() - max + 3;
    format!("...{}", text.chars().skip(end).collect::<String>())
}

fn size(bytes: u64) -> String {
    if bytes >= 1 << 20 {
        format!("{} MiB", bytes >> 20)
    } else if bytes >= 1024 {
        format!("{} KiB", bytes >> 10)
    } else {
        format!("{bytes} B")
    }
}

fn main() -> io::Result<()> {
    let client = Client::with_size(LARGE_WIDTH, LARGE_HEIGHT)?;
    let assets = Assets::load();
    let mut app = Files::default();
    app.load("/".into(), None)?;
    let mut pixels = vec![0; LARGE_WIDTH as usize * LARGE_HEIGHT as usize];
    let mut view = View::default();
    let mut dirty = true;
    println!("files: ready");
    loop {
        if dirty || view.active() {
            let now = Instant::now();
            view.paint(
                &app,
                &mut Canvas {
                    area: Rect::new(0, 0, LARGE_WIDTH, LARGE_HEIGHT),
                    pixels: &mut pixels,
                },
                &assets,
                now,
            );
            client.draw(&pixels)?;
            dirty = false;
            if view.active() {
                std::thread::sleep(FRAME_INTERVAL.saturating_sub(now.elapsed()));
            }
        }
        // Sleep in receive when idle. Coalesce pointer motion between animation frames.
        for _ in 0..32 {
            let event = match client.message(!dirty && !view.active())? {
                Some(Message::Event(event)) => event,
                Some(Message::Saved(path))
                    if path.parent() == Some(&app.path)
                        && app.dialog.is_none()
                        && app.preview.is_none() =>
                {
                    if let Err(err) =
                        app.load(app.path.clone(), path.file_name().and_then(|n| n.to_str()))
                    {
                        app.error = err.to_string();
                    }
                    dirty = true;
                    continue;
                }
                Some(_) => continue,
                None => break,
            };
            if event == Event::Close {
                return Ok(());
            }
            dirty |= app.event(event, &view);
            if dirty
                && !matches!(
                    event,
                    Event::Pointer {
                        buttons: 0,
                        wheel: 0,
                        ..
                    }
                )
            {
                break;
            }
        }
    }
}
