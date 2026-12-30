//! Desktop text editor. Opening another document is a request to this client,
//! so the compositor never has to decide what to do with unsaved edits.
use potom_gui_toolkit::{Canvas, Rect, widgets::Event};
use std::io;
use std::path::{Path, PathBuf};
use std_demo::desktop::{Client, FILES, LARGE_HEIGHT, LARGE_WIDTH, Message, request, request_file};

#[path = "editor/document.rs"]
mod document;
#[path = "editor/markdown.rs"]
mod markdown;
#[path = "editor/view.rs"]
mod view;
use document::Document;
use view::{Button, COLS, LINE_HEIGHT, ROWS, START_X, START_Y};

enum Next {
    New,
    Open(PathBuf),
    Close,
}
enum Dialog {
    Changes,
    SaveAs { name: String, cursor: usize },
    Replace(PathBuf),
}

#[derive(Default)]
struct Editor {
    doc: Document,
    preview: bool,
    scroll: usize,
    preview_limit: usize,
    first: usize,
    left: usize,
    shift: bool,
    ctrl: bool,
    pressed: bool,
    selecting: bool,
    hover: Option<Button>,
    dialog: Option<Dialog>,
    after_save: Option<Next>,
    clipboard: String,
    notice: String,
    error: bool,
    exit: bool,
}

fn markdown_file(path: &Path) -> bool {
    path.extension()
        .and_then(|v| v.to_str())
        .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "md" | "mdown" | "markdown"))
}

fn save_path(name: &str) -> io::Result<PathBuf> {
    if !name.starts_with("/data/")
        || name.len() > 4094
        || name[6..].split('/').any(|part| {
            part.trim().is_empty()
                || part.len() > 255
                || part.ends_with(['.', ' '])
                || part
                    .chars()
                    .any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
        })
    {
        return Err(io::Error::other("Use /data/name.txt or /data/name.md"));
    }
    Ok(name.into())
}

impl Editor {
    fn keep_visible(&mut self) {
        let (row, col) = self.doc.position();
        self.first = self.first.min(row).max((row + 1).saturating_sub(ROWS));
        self.left = self.left.min(col).max((col + 1).saturating_sub(COLS));
    }
    fn proceed(&mut self, next: Next) -> io::Result<()> {
        self.dialog = None;
        self.after_save = None;
        match next {
            Next::Close => {
                self.exit = true;
                return Ok(());
            }
            Next::New => self.doc = Document::default(),
            Next::Open(path) => {
                self.doc = Document::load(&path)?;
                println!("editor: opened {}", path.display());
            }
        }
        self.preview = markdown_file(&self.doc.path);
        self.scroll = 0;
        self.first = 0;
        self.left = 0;
        Ok(())
    }
    fn change(&mut self, next: Next) -> io::Result<()> {
        if let Next::Open(ref path) = next
            && *path == self.doc.path
            && self.doc.dirty()
        {
            self.notice = "Already open with unsaved changes".into();
            return Ok(());
        }
        if self.doc.dirty() {
            self.dialog = Some(Dialog::Changes);
            self.after_save = Some(next);
            Ok(())
        } else {
            self.proceed(next)
        }
    }
    fn save(&mut self, as_copy: bool) -> io::Result<()> {
        let path = &self.doc.path;
        if as_copy || !path.starts_with("/data") {
            let name = if path.starts_with("/data") {
                path.display().to_string()
            } else {
                format!(
                    "/data/{}",
                    path.file_name().and_then(|n| n.to_str()).unwrap_or("")
                )
            };
            self.dialog = Some(Dialog::SaveAs {
                cursor: name.len(),
                name,
            });
            Ok(())
        } else {
            self.write(path.clone(), true)
        }
    }
    fn write(&mut self, path: PathBuf, overwrite: bool) -> io::Result<()> {
        self.doc.save(&path, overwrite)?;
        println!("editor: saved {}", path.display());
        let _ = request_file(FILES, &path);
        self.dialog = None;
        self.notice = "Saved".into();
        if let Some(next) = self.after_save.take() {
            self.proceed(next)?;
        }
        Ok(())
    }
    fn action(&mut self, button: Button) -> io::Result<()> {
        match button {
            Button::New => self.change(Next::New)?,
            Button::Open => request(&[6, FILES])?,
            Button::Save => self.save(false)?,
            Button::SaveAs => self.save(true)?,
            Button::Source => {
                self.preview = false;
                self.keep_visible();
            }
            Button::Preview => self.preview = true,
            Button::Cancel => {
                self.dialog = None;
                self.after_save = None;
            }
            Button::Discard => {
                if let Some(next) = self.after_save.take() {
                    self.proceed(next)?;
                }
            }
            Button::Confirm => match &self.dialog {
                Some(Dialog::Changes) => self.save(false)?,
                Some(Dialog::SaveAs { name, .. }) => {
                    let path = save_path(name)?;
                    if path.try_exists()? {
                        if !path.is_file() {
                            return Err(io::Error::other("Choose a file name"));
                        }
                        self.dialog = Some(Dialog::Replace(path));
                    } else {
                        self.write(path, false)?;
                    }
                }
                Some(Dialog::Replace(path)) => self.write(path.clone(), true)?,
                None => {}
            },
        }
        self.hover = None;
        Ok(())
    }
    fn modal_key(&mut self, code: u16, text: Option<char>) -> io::Result<()> {
        match code {
            1 => return self.action(Button::Cancel),
            0x1c | 0x11c => return self.action(Button::Confirm),
            0x20 if matches!(self.dialog, Some(Dialog::Changes)) => {
                return self.action(Button::Discard);
            }
            _ => {}
        }
        if let Some(Dialog::SaveAs { name, cursor }) = &mut self.dialog {
            match code {
                0x147 => *cursor = 0,
                0x14f => *cursor = name.len(),
                0x14b if *cursor > 0 => *cursor = name.floor_char_boundary(*cursor - 1),
                0x14d if *cursor < name.len() => *cursor = name.ceil_char_boundary(*cursor + 1),
                0x0e if *cursor > 0 => {
                    *cursor = name.floor_char_boundary(*cursor - 1);
                    name.remove(*cursor);
                }
                0x153 if *cursor < name.len() => {
                    name.remove(*cursor);
                }
                _ if self.ctrl && code == 0x1e => {
                    *name = "/data/".into();
                    *cursor = name.len();
                }
                _ => {
                    if let Some(ch) = text
                        && !ch.is_control()
                        && name.len() + ch.len_utf8() <= 4094
                    {
                        name.insert(*cursor, ch);
                        *cursor += ch.len_utf8();
                    }
                }
            }
        }
        Ok(())
    }
    fn scroll_by(&mut self, rows: isize) {
        if self.preview {
            self.scroll = self
                .scroll
                .saturating_add_signed(rows * 12)
                .min(self.preview_limit);
        } else {
            self.first = self
                .first
                .saturating_add_signed(rows)
                .min((1 + self.doc.text.matches('\n').count()).saturating_sub(ROWS));
        }
    }
    fn key(&mut self, code: u16, text: Option<char>) -> io::Result<()> {
        if self.dialog.is_some() {
            return self.modal_key(code, text);
        }
        if code == 1 {
            return self.change(Next::Close);
        }
        if self.ctrl {
            match code {
                0x1f => return self.save(self.shift),
                0x18 => return self.action(Button::Open),
                0x31 => return self.change(Next::New),
                0x19 => {
                    return self.action(if self.preview {
                        Button::Source
                    } else {
                        Button::Preview
                    });
                }
                0x11 => return self.change(Next::Close),
                _ => {}
            }
        }
        if self.preview {
            match code {
                0x148 => self.scroll_by(-1),
                0x150 | 0x1c | 0x11c => self.scroll_by(1),
                0x149 => self.scroll_by(-11),
                0x151 | 0x39 => self.scroll_by(11),
                0x147 => self.scroll = 0,
                0x14f => self.scroll = self.preview_limit,
                _ => {}
            }
            return Ok(());
        }
        let doc = &mut self.doc;
        if self.ctrl {
            match code {
                0x1e => {
                    doc.anchor = 0;
                    doc.move_to(doc.text.len(), true);
                }
                0x2e | 0x2d => {
                    let range = doc.selection();
                    if !range.is_empty() {
                        self.clipboard = doc.text[range].into();
                        if code == 0x2d {
                            doc.replace("")?;
                        }
                    }
                }
                0x2f => {
                    if !self.clipboard.is_empty() {
                        doc.replace(&self.clipboard)?;
                    }
                }
                0x2c | 0x15 => doc.history(code == 0x15 || self.shift),
                0x147 => doc.move_to(0, self.shift),
                0x14f => doc.move_to(doc.text.len(), self.shift),
                _ => return Ok(()),
            }
        } else {
            match code {
                0x1c | 0x11c => doc.replace("\n")?,
                0x0e | 0x153 => doc.delete(code == 0x153)?,
                0x14b | 0x14d => doc.horizontal(code == 0x14d, self.shift),
                0x148 | 0x150 => doc.vertical(if code == 0x148 { -1 } else { 1 }, self.shift),
                0x149 | 0x151 => doc.vertical(if code == 0x149 { -12 } else { 12 }, self.shift),
                0x147 | 0x14f => doc.move_to(
                    doc.offset(doc.position().0, if code == 0x147 { 0 } else { usize::MAX }),
                    self.shift,
                ),
                _ => {
                    if let Some(ch) = text
                        && !ch.is_control()
                    {
                        doc.replace(ch.encode_utf8(&mut [0; 4]))?;
                    } else {
                        return Ok(());
                    }
                }
            }
        }
        self.scroll = 0;
        self.keep_visible();
        Ok(())
    }
    fn event(&mut self, msg: Message) -> io::Result<bool> {
        match msg {
            Message::Event(Event::Key {
                code,
                pressed,
                text,
            }) => {
                match code {
                    0x1d | 0x11d => {
                        self.ctrl = pressed;
                        return Ok(false);
                    }
                    0x2a | 0x36 => {
                        self.shift = pressed;
                        return Ok(false);
                    }
                    _ if !pressed => return Ok(false),
                    _ => {}
                }
                self.notice.clear();
                self.error = false;
                self.key(code, text)?;
            }
            Message::Event(Event::Close) => self.change(Next::Close)?,
            Message::Open(path) => {
                self.notice.clear();
                self.error = false;
                self.change(Next::Open(path))?;
            }
            Message::Event(Event::Pointer {
                x,
                y,
                buttons,
                wheel,
            }) => {
                let target = view::button(self, x, y);
                let down = buttons & 1 != 0;
                let press = down && !self.pressed;
                self.pressed = down;
                let changed = self.hover != target;
                self.hover = target;
                if press {
                    self.notice.clear();
                    self.error = false;
                    self.selecting = target.is_none()
                        && self.dialog.is_none()
                        && !self.preview
                        && (28..172).contains(&y);
                    if let Some(b) = target {
                        self.action(b)?;
                        return Ok(true);
                    }
                }
                if !down {
                    self.selecting = false;
                }
                if wheel != 0 && self.dialog.is_none() {
                    self.scroll_by(-isize::from(wheel) * 3);
                } else if self.selecting && x < LARGE_WIDTH && y < LARGE_HEIGHT {
                    let row = self.first + usize::from(y.saturating_sub(START_Y - 2) / LINE_HEIGHT);
                    let col = self.left + usize::from((x.saturating_sub(START_X) + 3) / 6);
                    self.doc
                        .move_to(self.doc.offset(row, col), self.shift || !press);
                    self.keep_visible();
                } else {
                    return Ok(changed || press);
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn handle(&mut self, msg: Message) -> bool {
        match self.event(msg) {
            Ok(changed) => changed,
            Err(err) => {
                self.notice = err.to_string();
                self.error = true;
                true
            }
        }
    }
}

fn main() -> io::Result<()> {
    let client = Client::with_size(LARGE_WIDTH, LARGE_HEIGHT)?;
    let mut pixels = vec![0; usize::from(LARGE_WIDTH) * usize::from(LARGE_HEIGHT)];
    let mut editor = Editor::default();
    if let Some(path) = std::env::args_os().nth(1) {
        editor.handle(Message::Open(path.into()));
    }
    let mut dirty = true;
    println!("editor: ready");
    while !editor.exit {
        if dirty {
            view::paint(
                &mut editor,
                &mut Canvas {
                    area: Rect::new(0, 0, LARGE_WIDTH, LARGE_HEIGHT),
                    pixels: &mut pixels,
                },
            );
            client.draw(&pixels)?;
            dirty = false;
        }
        for _ in 0..32 {
            let Some(msg) = client.message(!dirty)? else {
                break;
            };
            dirty |= editor.handle(msg);
            if editor.exit {
                break;
            }
        }
    }
    Ok(())
}
