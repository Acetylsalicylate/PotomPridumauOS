//! Layout and painting share the same hit regions, in client coordinates.
use super::*;
use std::collections::BTreeMap;

const SIDEBAR: u16 = 78;
const MAIN: u16 = 82;
const FOOT: u16 = 173;
const BASE: u32 = 0x0e1d30;
const RAIL: u32 = 0x162a41;
const LINE: u32 = 0x2a425c;
const ACTIVE: u32 = 0x214461;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Control {
    Back,
    Forward,
    Up,
    Reload,
    Grid,
    List,
    Confirm,
    Cancel,
    Place(usize),
    Action(usize),
    Crumb(usize),
    Entry(usize),
}

const TOOLS: [(Control, Rect); 6] = [
    (Control::Back, Rect::new(4, 5, 19, 18)),
    (Control::Forward, Rect::new(25, 5, 19, 18)),
    (Control::Up, Rect::new(46, 5, 19, 18)),
    (Control::Reload, Rect::new(237, 5, 21, 18)),
    (Control::Grid, Rect::new(267, 5, 23, 18)),
    (Control::List, Rect::new(291, 5, 23, 18)),
];

const LIBRARY: [(&str, &str); 2] = [("Music", "/music"), ("Videos", "/video")];

pub(super) fn place_path(i: usize) -> &'static str {
    if i < PLACES.len() {
        PLACES[i].1
    } else {
        LIBRARY[i - PLACES.len()].1
    }
}
fn place(i: usize) -> Rect {
    Rect::new(
        4,
        if i < 4 {
            42 + i as u16 * 18
        } else {
            133 + (i - 4) as u16 * 18
        },
        70,
        17,
    )
}
fn action(i: usize) -> Rect {
    Rect::new(4, 117 + i as u16 * 18, 70, 17)
}
fn cell(list: bool, index: usize) -> Rect {
    if list {
        Rect::new(MAIN, ROW_Y + index as u16 * ROW_H, 230, ROW_H)
    } else {
        Rect::new(
            MAIN + 58 * (index % 4) as u16,
            31 + 70 * (index / 4) as u16,
            56,
            68,
        )
    }
}

fn enabled(app: &Files, id: Control) -> bool {
    match id {
        Control::Back => app.preview.is_some() || !app.back.is_empty(),
        Control::Forward => app.preview.is_none() && !app.forward.is_empty(),
        Control::Up => app.preview.is_some() || app.path.parent().is_some(),
        Control::List | Control::Grid => app.preview.is_none(),
        Control::Action(i) => {
            app.writable() && app.preview.is_none() && (i == 0 || !app.entries.is_empty())
        }
        _ => true,
    }
}

// Keep the last path components visible. Each carries its real ancestor index.
fn crumbs(app: &Files) -> Vec<(usize, Rect, String)> {
    let mut parts = Vec::new();
    let mut width = 0;
    for (i, path) in app.path.ancestors().enumerate() {
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("Root");
        let label = short(name, 23);
        let w = label.chars().count() as u16 * 6 + 7;
        if width + w > 160 {
            break;
        }
        parts.push((i, Rect::new(0, 6, w, 16), label));
        width += w + 8;
    }
    let mut x = 72;
    parts.reverse();
    for (_, r, _) in &mut parts {
        r.x = x;
        x += r.width + 8;
    }
    parts
}

pub(super) fn control(app: &Files, view: &View, x: u16, y: u16) -> Option<Control> {
    if app.dialog.is_some() {
        return if OK.contains(x, y) {
            Some(Control::Confirm)
        } else if CANCEL.contains(x, y) {
            Some(Control::Cancel)
        } else {
            None
        };
    }
    if y < 28 {
        for (id, r) in TOOLS {
            if r.contains(x, y) && enabled(app, id) {
                return Some(id);
            }
        }
        return crumbs(app)
            .into_iter()
            .find(|(_, r, _)| r.contains(x, y))
            .map(|(i, _, _)| Control::Crumb(i));
    }
    if x < SIDEBAR {
        for i in 0..if app.writable() { 4 } else { 6 } {
            if place(i).contains(x, y) {
                return Some(Control::Place(i));
            }
        }
        for i in 0..ACTIONS.len() {
            if action(i).contains(x, y) && enabled(app, Control::Action(i)) {
                return Some(Control::Action(i));
            }
        }
    }
    if app.preview.is_none() {
        if app.list {
            if (MAIN..MAIN + 230).contains(&x) && (ROW_Y..ROW_Y + ROWS as u16 * ROW_H).contains(&y)
            {
                let index = (view.display_top + usize::from(y - ROW_Y)) / usize::from(ROW_H);
                return (index < app.entries.len()).then_some(Control::Entry(index));
            }
            return None;
        }
        for i in 0..ROWS.min(app.entries.len().saturating_sub(app.first)) {
            if cell(false, i).contains(x, y) {
                return Some(Control::Entry(app.first + i));
            }
        }
    }
    None
}

const PLACES_ICONS: [&str; 6] = ["root", "drive", "programs", "examples", "music", "video"];
const ACTION_ICONS: [&str; 3] = ["add-folder", "pencil", "trash"];

type Icons = BTreeMap<&'static str, Icon>;
pub(super) struct Assets {
    small: Icons,
    medium: Icons,
}

fn file_icon(name: &str) -> &'static str {
    match name {
        "desktop-files" => "files",
        "desktop-clock" => "clock",
        "desktop-counter" => "counter",
        "ctm" => "tasks",
        "std-demo" | "desktop" => "terminal",
        "bad-apple" | "desktop-player" | "ffplay" => "video",
        "desktop-editor" => "editor",
        _ if name.ends_with(".pav") => "video",
        _ if name.ends_with(".rgba") => "pictures",
        _ => match kind(name) {
            Kind::Markdown => "editor",
            Kind::Audio => "music",
            Kind::Video => "video",
            _ => "document",
        },
    }
}

fn folder_badge(name: &str) -> Option<&'static str> {
    Some(match name {
        "bin" => "programs",
        "data" => "drive",
        "examples" => "examples",
        "icons" => "pictures",
        "music" => "music",
        "video" => "video",
        "licenses" => "licenses",
        _ => return None,
    })
}

impl Assets {
    pub(super) fn load() -> Self {
        let entries = [
            "files", "document", "terminal", "clock", "counter", "video", "tasks", "music",
            "pictures", "editor",
        ];
        let medium = entries
            .into_iter()
            .map(|name| (name, Icon::medium(name)))
            .collect();
        let mut small = Icons::new();
        for name in entries
            .into_iter()
            .chain(PLACES_ICONS)
            .chain(ACTION_ICONS)
            .chain(["licenses", "lock", "refresh"])
        {
            small.entry(name).or_insert_with(|| Icon::small(name));
        }
        Self { small, medium }
    }

    fn entry(&self, c: &mut Canvas<'_>, entry: &Entry, x: u16, y: u16, list: bool) {
        let icon = if entry.folder {
            "files"
        } else {
            file_icon(&entry.name)
        };
        if list {
            self.small[icon].paint(c, x, y);
            return;
        }
        self.medium[icon].paint(c, x, y);
        if entry.folder
            && let Some(badge) = folder_badge(&entry.name)
        {
            rounded(c, Rect::new(x + 25, y + 23, 19, 19), 4, 0x0a1626);
            rounded(c, Rect::new(x + 26, y + 24, 17, 17), 3, 0x274562);
            self.small[badge].paint(c, x + 28, y + 26);
        }
    }
}

fn rounded(c: &mut Canvas<'_>, r: Rect, radius: u16, color: u32) {
    c.fill(
        Rect::new(r.x, r.y + radius, r.width, r.height - 2 * radius),
        color,
    );
    for i in 0..radius {
        let inset = if i == 0 { radius } else { 1 };
        for y in [r.y + i, r.y + r.height - 1 - i] {
            c.fill(Rect::new(r.x + inset, y, r.width - 2 * inset, 1), color);
        }
    }
}
fn inner(r: Rect) -> Rect {
    Rect::new(r.x + 1, r.y + 1, r.width - 2, r.height - 2)
}
fn label(c: &mut Canvas<'_>, r: Rect, s: &str, color: u32) {
    let w = s.chars().count() as u16 * 6;
    c.text(
        r.x + (r.width + 1).saturating_sub(w) / 2,
        r.y + (r.height - 7) / 2,
        s,
        1,
        color,
    );
}

fn grid_label(c: &mut Canvas<'_>, r: Rect, name: &str, color: u32) {
    let Some((end, _)) = name.char_indices().nth(9) else {
        label(c, Rect::new(r.x, r.y + 51, r.width, 11), name, color);
        return;
    };
    // Preserve the beginning and extension of long names. Prefer a word
    // boundary if the remaining name fits on the second line.
    let cut = name[..end]
        .rfind(' ')
        .filter(|&i| i > 0 && name[i..].trim_start().chars().count() <= 9)
        .unwrap_or(end);
    label(
        c,
        Rect::new(r.x, r.y + 46, r.width, 10),
        name[..cut].trim_end(),
        color,
    );
    label(
        c,
        Rect::new(r.x, r.y + 56, r.width, 10),
        &short(name[cut..].trim_start(), 9),
        color,
    );
}

fn toolbar(app: &Files, c: &mut Canvas<'_>, assets: &Assets) {
    c.fill(Rect::new(0, 0, 320, 28), PANEL);
    c.fill(Rect::new(0, 27, 320, 1), BORDER);
    rounded(c, Rect::new(69, 4, 190, 20), 3, BORDER);
    rounded(c, Rect::new(70, 5, 188, 18), 2, BASE);
    rounded(c, Rect::new(266, 4, 49, 20), 3, BASE);
    for (id, r) in TOOLS {
        let active = app.preview.is_none()
            && (id == Control::List && app.list || id == Control::Grid && !app.list);
        let hovered = app.hover == Some(id);
        let fg = if !enabled(app, id) {
            BORDER
        } else if active {
            MINT
        } else if hovered {
            WHITE
        } else {
            MUTED
        };
        if hovered || active {
            rounded(c, r, 3, if hovered { 0x395775 } else { 0x225065 });
        }
        let x = r.x + r.width / 2;
        let y = r.y + 9;
        match id {
            Control::Reload => assets.small["refresh"].paint(c, x - 6, y - 6),
            Control::Grid => {
                for dx in [x - 5, x + 1] {
                    for dy in [y - 5, y + 1] {
                        c.fill(Rect::new(dx, dy, 4, 4), fg);
                    }
                }
            }
            Control::List => {
                for dy in [y - 5, y - 1, y + 3] {
                    c.fill(Rect::new(x - 6, dy, 2, 2), fg);
                    c.fill(Rect::new(x - 2, dy, 8, 2), fg);
                }
            }
            Control::Up => {
                c.fill(Rect::new(x - 1, y - 4, 2, 9), fg);
                for i in 0..5 {
                    for dx in [x - 1 - i, x - 1 + i] {
                        c.fill(Rect::new(dx, y - 5 + i, 2, 2), fg);
                    }
                }
            }
            _ => {
                c.fill(Rect::new(x - 5, y - 1, 10, 2), fg);
                for i in 0..5 {
                    let dx = if id == Control::Back {
                        x - 5 + i
                    } else {
                        x + 3 - i
                    };
                    for dy in [y - 1 - i, y - 1 + i] {
                        c.fill(Rect::new(dx, dy, 2, 2), fg);
                    }
                }
            }
        }
    }
    for (i, r, text) in crumbs(app) {
        if app.hover == Some(Control::Crumb(i)) {
            rounded(c, r, 2, ACTIVE);
        }
        label(c, r, &text, if i == 0 { MINT } else { MUTED });
        if i != 0 {
            c.text(r.x + r.width + 1, 10, ">", 1, BORDER);
        }
    }
}

fn sidebar(app: &Files, c: &mut Canvas<'_>, assets: &Assets) {
    c.fill(Rect::new(0, 28, SIDEBAR, FOOT - 28), RAIL);
    c.fill(Rect::new(SIDEBAR - 1, 28, 1, FOOT - 28), LINE);
    c.text(9, 32, "PLACES", 1, MUTED);
    for (i, (name, path)) in PLACES.iter().chain(LIBRARY.iter()).enumerate() {
        if i >= 4 && app.writable() {
            break;
        }
        let r = place(i);
        let selected = app.path == Path::new(path) || (*path != "/" && app.path.starts_with(path));
        if selected || app.hover == Some(Control::Place(i)) {
            rounded(c, r, 3, if selected { 0x28516a } else { LINE });
            if selected {
                c.fill(Rect::new(r.x, r.y + 3, 2, 11), MINT);
            }
        }
        assets.small[PLACES_ICONS[i]].paint(c, 9, r.y + 2);
        c.text(25, r.y + 5, name, 1, if selected { MINT } else { WHITE });
    }
    if !app.writable() {
        c.fill(Rect::new(8, 117, 61, 1), LINE);
        c.text(9, 122, "LIBRARY", 1, MUTED);
    } else if app.preview.is_none() {
        for (i, (_, name)) in ACTIONS.iter().enumerate() {
            let id = Control::Action(i);
            let r = action(i);
            if !enabled(app, id) {
                continue;
            }
            if app.hover == Some(id) {
                rounded(c, r, 3, if i == 2 { 0x743947 } else { LINE });
            }
            assets.small[ACTION_ICONS[i]].paint(c, 8, r.y + 2);
            c.text(
                24,
                r.y + 5,
                if i == 0 { "+ Folder" } else { name },
                1,
                if i == 2 { 0xffa8b9 } else { WHITE },
            );
        }
    }
}

#[derive(Default)]
pub(super) struct View {
    // Hit-test against the pixels last drawn, including a partially visible row.
    display_top: usize,
    selected: Option<Rect>,
    moving: Option<(Instant, Rect, Rect)>,
    first: usize,
    scrolling: Option<(Instant, i32)>,
    path: PathBuf,
    list: bool,
    preview: bool,
}

impl View {
    pub(super) fn active(&self) -> bool {
        self.moving.is_some() || self.scrolling.is_some()
    }

    fn update(&mut self, app: &Files, now: Instant) -> i32 {
        let preview = app.preview.is_some();
        let changed = self.path != app.path || self.list != app.list || self.preview != preview;
        if changed {
            self.path.clone_from(&app.path);
            self.list = app.list;
            self.preview = preview;
            self.moving = None;
            self.scrolling = None;
            self.selected = None;
        }
        if !changed && self.first != app.first && (app.list || preview) {
            let previous = self.scroll_offset(now);
            let delta = (app.first as i32 - self.first as i32) * i32::from(ROW_H) + previous;
            self.scrolling = (delta.abs() < ROWS as i32 * i32::from(ROW_H)).then_some((now, delta));
        }
        self.first = app.first;
        if !preview && !app.entries.is_empty() {
            let dest = cell(app.list, app.selected - app.first);
            if let Some(r) = self.selected
                && self.moving.map_or(r, |(_, _, end)| end) != dest
            {
                self.moving = Some((now, r, dest));
            }
            self.selected = Some(dest);
            if let Some((start, from, to)) = self.moving {
                let t = animation::ease(now.duration_since(start), Duration::from_millis(110));
                self.selected = Some(animation::rect(from, to, t));
                if t == animation::FULL {
                    self.moving = None;
                }
            }
        } else {
            self.selected = None;
            self.moving = None;
        }
        self.scroll_offset(now)
    }

    fn scroll_offset(&mut self, now: Instant) -> i32 {
        if let Some((start, offset)) = self.scrolling {
            let t = animation::ease(now.duration_since(start), Duration::from_millis(135));
            if t == animation::FULL {
                self.scrolling = None;
            }
            return offset * (1024 - i32::from(t)) / 1024;
        }
        0
    }

    pub(super) fn paint(&mut self, app: &Files, c: &mut Canvas<'_>, assets: &Assets, now: Instant) {
        let offset = self.update(app, now);
        c.fill(c.area, INK);
        if let Some(r) = self.selected {
            rounded(c, r, 3, 0x488b9a);
            rounded(c, inner(r), 2, ACTIVE);
            if app.list {
                c.fill(Rect::new(r.x, r.y + 2, 2, r.height - 4), MINT);
            }
        }
        let count = app.preview.as_ref().map_or(app.entries.len(), Vec::len);
        if count == 0 {
            assets.medium["files"].paint(c, 177, 62);
            label(c, Rect::new(MAIN, 112, 230, 13), "Empty folder", WHITE);
            if app.writable() {
                label(c, Rect::new(MAIN, 128, 230, 13), "N  Create folder", MUTED);
            }
        }
        if app.list || app.preview.is_some() {
            // Paint the scrolling body first. The fixed header and footer mask partial rows.
            let top = (app.first as i32 * i32::from(ROW_H) - offset).max(0);
            self.display_top = top as usize;
            let start = self.display_top / usize::from(ROW_H);
            for i in start..count.min(start + ROWS + 1) {
                let y = (i32::from(ROW_Y) + i as i32 * i32::from(ROW_H) - top) as u16;
                if let Some(lines) = &app.preview {
                    c.text(MAIN + 1, y + 4, &lines[i], 1, WHITE);
                    continue;
                }
                let entry = &app.entries[i];
                if app.hover == Some(Control::Entry(i)) && app.selected != i {
                    rounded(c, Rect::new(MAIN, y, 230, 16), 2, LINE);
                }
                assets.entry(c, entry, MAIN + 5, y + 1, true);
                c.text(MAIN + 22, y + 5, &short(&entry.name, 25), 1, WHITE);
                let value = if entry.folder {
                    "Folder".into()
                } else {
                    size(entry.size)
                };
                c.text(308 - value.len() as u16 * 6, y + 5, &value, 1, MUTED);
            }
            c.fill(Rect::new(SIDEBAR, 28, 320 - SIDEBAR, 16), BASE);
            if app.preview.is_some() {
                c.text(84, 32, &short(&app.entries[app.selected].name, 37), 1, MINT);
            } else {
                c.text(88, 32, "NAME", 1, MUTED);
                c.text(284, 32, "SIZE", 1, MUTED);
            }
        } else {
            for (i, entry) in app.entries.iter().enumerate().skip(app.first).take(ROWS) {
                let r = cell(false, i - app.first);
                if app.hover == Some(Control::Entry(i)) && app.selected != i {
                    rounded(c, r, 3, LINE);
                }
                assets.entry(c, entry, r.x + 8, r.y + 6, false);
                let name = if app.path == Path::new("/bin") {
                    entry.name.strip_prefix("desktop-").unwrap_or(&entry.name)
                } else {
                    &entry.name
                };
                grid_label(c, r, name, if i == app.selected { MINT } else { WHITE });
            }
        }
        if count > ROWS {
            let y = if app.list || app.preview.is_some() {
                ROW_Y
            } else {
                31
            };
            let track = usize::from(FOOT - y - 2);
            let thumb = (track * ROWS / count).max(6);
            let pos = app.first * (track - thumb) / (count - ROWS);
            c.fill(Rect::new(316, y, 2, track as u16), LINE);
            c.fill(
                Rect::new(316, y + pos.min(track - thumb) as u16, 2, thumb as u16),
                MUTED,
            );
        }
        sidebar(app, c, assets);
        toolbar(app, c, assets);
        footer(app, c, assets, count);
        if let Some(dialog) = &app.dialog {
            modal(app, c, assets, dialog);
        }
    }
}

fn footer(app: &Files, c: &mut Canvas<'_>, assets: &Assets, count: usize) {
    c.fill(Rect::new(0, FOOT, 320, 19), BASE);
    c.fill(Rect::new(0, FOOT, 320, 1), LINE);
    if !app.error.is_empty() {
        c.text(7, 179, &short(&app.error, 50), 1, 0xffad94);
        return;
    }
    let status = if app.preview.is_some() {
        "Preview".into()
    } else {
        format!(
            "{}{} {}",
            count,
            if app.limited { "+" } else { "" },
            if count == 1 { "item" } else { "items" }
        )
    };
    c.text(8, 179, &status, 1, MINT);
    c.fill(Rect::new(77, 177, 1, 11), LINE);
    let hint = match app.hover {
        Some(Control::Up) => Some("Parent folder"),
        Some(Control::Back) => Some("Back"),
        Some(Control::Forward) => Some("Forward"),
        Some(Control::Reload) => Some("Refresh"),
        Some(Control::Grid) => Some("Grid view    V"),
        Some(Control::List) => Some("List view    V"),
        Some(Control::Action(i)) => Some(["New folder    N", "Rename    R", "Delete    Del"][i]),
        _ => None,
    };
    if let Some(text) = hint {
        c.text(85, 179, text, 1, WHITE);
    } else if let Some(entry) = app.entries.get(app.selected) {
        c.text(85, 179, &short(&entry.name, 25), 1, WHITE);
        let detail = if entry.folder {
            "Folder".into()
        } else {
            size(entry.size)
        };
        c.text(296 - detail.len() as u16 * 6, 179, &detail, 1, MUTED);
    }
    assets.small[if app.writable() { "drive" } else { "lock" }].paint(c, 301, 176);
}

fn modal(app: &Files, c: &mut Canvas<'_>, assets: &Assets, d: &Dialog) {
    for pixel in c.pixels.iter_mut() {
        *pixel = (*pixel >> 1) & 0x7f7f7f;
    }
    rounded(c, Rect::new(34, 62, 258, 72), 5, 0x081423);
    let box_rect = Rect::new(31, 59, 258, 72);
    rounded(c, box_rect, 5, BORDER);
    rounded(c, inner(box_rect), 4, PANEL);
    let delete = d.action == Action::Delete;
    let (title, index) = match d.action {
        Action::New => ("New folder", "add-folder"),
        Action::Rename => ("Rename", "pencil"),
        Action::Delete => ("Delete permanently?", "trash"),
    };
    assets.small[index].paint(c, 44, 66);
    c.text(62, 69, title, 1, if delete { 0xffa8b9 } else { MINT });
    rounded(c, Rect::new(44, 82, 230, 17), 2, BASE);
    let cursor = if delete { "" } else { "_" };
    c.text(48, 87, &format!("{}{cursor}", short(&d.name, 35)), 1, WHITE);
    for (r, id, text, fill) in [
        (
            OK,
            Control::Confirm,
            if delete { "Delete" } else { "OK" },
            if delete { 0xa43f50 } else { 0x28695f },
        ),
        (CANCEL, Control::Cancel, "Cancel", BORDER),
    ] {
        rounded(
            c,
            r,
            3,
            if app.hover == Some(id) {
                animation::color(fill, WHITE, 175)
            } else {
                fill
            },
        );
        label(c, r, text, WHITE);
    }
    if !app.error.is_empty() {
        c.text(7, 179, &short(&app.error, 50), 1, 0xffad94);
    }
}
