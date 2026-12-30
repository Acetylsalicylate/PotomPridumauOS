use super::*;

const INK: u32 = 0x112035;
const BAR: u32 = 0x162a41;
const DARK: u32 = 0x0d1c2f;
const EDGE: u32 = 0x2a425c;
const WHITE: u32 = 0xf4f8ff;
const MUTED: u32 = 0xa3bbd1;
const MINT: u32 = 0x60ebc3;
const GOLD: u32 = 0xffce85;
pub(super) const START_X: u16 = 39;
pub(super) const START_Y: u16 = 31;
pub(super) const LINE_HEIGHT: u16 = 12;
pub(super) const ROWS: usize = 12;
pub(super) const COLS: usize = 45;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Button {
    New,
    Open,
    Save,
    SaveAs,
    Source,
    Preview,
    Cancel,
    Confirm,
    Discard,
}
use Button::*;

const TOOLS: [(Button, Rect, &str); 6] = [
    (New, Rect::new(5, 5, 30, 18), "New"),
    (Open, Rect::new(37, 5, 34, 18), "Open"),
    (Save, Rect::new(73, 5, 34, 18), "Save"),
    (SaveAs, Rect::new(109, 5, 54, 18), "Save as"),
    (Source, Rect::new(201, 5, 51, 18), "Source"),
    (Preview, Rect::new(252, 5, 62, 18), "Preview"),
];
const MODAL: [(Button, Rect); 3] = [
    (Discard, Rect::new(43, 109, 64, 17)),
    (Cancel, Rect::new(159, 109, 54, 17)),
    (Confirm, Rect::new(217, 109, 60, 17)),
];
pub(super) fn button(app: &Editor, x: u16, y: u16) -> Option<Button> {
    if let Some(dialog) = &app.dialog {
        MODAL
            .iter()
            .find(|(b, r)| r.contains(x, y) && (*b != Discard || matches!(dialog, Dialog::Changes)))
            .map(|t| t.0)
    } else {
        TOOLS.iter().find(|(_, r, _)| r.contains(x, y)).map(|t| t.0)
    }
}
fn paint_button(app: &Editor, c: &mut Canvas<'_>, b: Button, r: Rect, name: &str, active: bool) {
    let hover = app.hover == Some(b);
    let (bg, fg) = if active {
        (if hover { 0x9cffe3 } else { MINT }, INK)
    } else if hover {
        (0x365777, WHITE)
    } else if b == Discard {
        (0x492f41, 0xffb6ac)
    } else if matches!(b, Source | Preview) {
        (DARK, MUTED)
    } else {
        (0x223d58, if b == Save { MINT } else { WHITE })
    };
    c.fill(r, bg);
    c.text(
        r.x + (r.width - name.len() as u16 * 6) / 2,
        r.y + (r.height - 7) / 2,
        name,
        1,
        fg,
    );
}
fn truncate(text: &str, n: usize) -> String {
    let count = text.chars().count();
    if count <= n {
        text.into()
    } else {
        format!(
            "...{}",
            text.chars().skip(count - n + 3).collect::<String>()
        )
    }
}
fn source(app: &Editor, c: &mut Canvas<'_>) {
    let doc = &app.doc;
    let (row, col) = doc.position();
    c.fill(Rect::new(0, 28, 33, 144), DARK);
    c.fill(Rect::new(33, 28, 1, 144), EDGE);
    let start = doc.offset(app.first, 0);
    let mut offset = start;
    let selection = doc.selection();
    for (i, line) in doc.text[start..].split('\n').take(ROWS).enumerate() {
        let index = app.first + i;
        let y = START_Y + i as u16 * LINE_HEIGHT;
        let current = index == row;
        if current {
            c.fill(Rect::new(34, y - 3, 279, 12), 0x19334b);
            c.fill(Rect::new(0, y - 3, 2, 12), MINT);
        }
        let number = format!("{:>5}", index + 1);
        c.text(1, y, &number, 1, if current { MINT } else { 0x7494ad });
        let color = if line.starts_with('#') {
            0x86c4ff
        } else if line.starts_with('>') {
            MINT
        } else {
            WHITE
        };
        for (cell, (byte, ch)) in line.char_indices().skip(app.left).take(COLS).enumerate() {
            let x = START_X + cell as u16 * 6;
            if selection.contains(&(offset + byte)) {
                c.fill(Rect::new(x, y - 2, 6, 11), 0x315b85);
            }
            if ch == '\t' {
                c.text(x, y, ">", 1, MUTED);
            } else if ch != '\r' {
                c.text(x, y, ch.encode_utf8(&mut [0; 4]), 1, color);
            }
        }
        if current && (app.left..app.left + COLS).contains(&col) {
            let x = START_X + (col - app.left) as u16 * 6;
            c.fill(Rect::new(x - 1, y - 2, 1, 11), MINT);
        }
        offset += line.len() + 1;
    }
}
fn modal(app: &Editor, c: &mut Canvas<'_>, dialog: &Dialog) {
    c.fill(Rect::new(38, 61, 250, 76), 0x081522);
    c.fill(Rect::new(35, 57, 250, 76), 0x567494);
    c.fill(Rect::new(36, 58, 248, 74), BAR);
    let title = match dialog {
        Dialog::Changes => "Save changes before continuing?",
        Dialog::SaveAs { .. } => "Save as   /data",
        Dialog::Replace(_) => "Replace existing file?",
    };
    c.text(44, 66, title, 1, WHITE);
    let mut cursor = None;
    let line = match dialog {
        Dialog::Changes => "D to discard, Esc to keep editing".to_owned(),
        Dialog::Replace(path) => truncate(&path.display().to_string(), 37),
        Dialog::SaveAs { name, cursor: at } => {
            let n = name[..*at].chars().count();
            let shift = n.saturating_sub(36);
            cursor = Some(47 + 6 * (n - shift) as u16);
            name.chars().skip(shift).take(37).collect()
        }
    };
    c.fill(Rect::new(43, 81, 234, 19), DARK);
    c.text(
        48,
        87,
        &line,
        1,
        if cursor.is_some() { WHITE } else { MUTED },
    );
    if let Some(x) = cursor {
        c.fill(Rect::new(x, 85, 1, 11), MINT);
    }
    for (b, r) in MODAL {
        let text = match b {
            Discard if matches!(dialog, Dialog::Changes) => "Discard",
            Cancel => "Cancel",
            Confirm if matches!(dialog, Dialog::Replace(_)) => "Replace",
            Confirm => "Save",
            _ => continue,
        };
        paint_button(app, c, b, r, text, b == Confirm);
    }
}
pub(super) fn paint(app: &mut Editor, c: &mut Canvas<'_>) {
    c.fill(c.area, INK);
    let (top, count, page) = if app.preview {
        let height = markdown::paint(&app.doc.text, c, app.scroll);
        app.preview_limit = height.saturating_sub(markdown::HEIGHT);
        if app.scroll > app.preview_limit {
            app.scroll = app.preview_limit;
            c.fill(c.area, INK);
            markdown::paint(&app.doc.text, c, app.scroll);
        }
        (app.scroll, height, markdown::HEIGHT)
    } else {
        source(app, c);
        (app.first, app.doc.text.matches('\n').count() + 1, ROWS)
    };
    if count > page {
        let h = (136 * page / count).max(8);
        let y = 32 + (136 - h) * top / (count - page);
        c.fill(Rect::new(314, 32, 2, 136), EDGE);
        c.fill(Rect::new(314, y as u16, 2, h as u16), 0x648daf);
    }
    c.fill(Rect::new(0, 0, 320, 28), BAR);
    c.fill(Rect::new(0, 27, 320, 1), EDGE);
    for (b, r, label) in TOOLS {
        let active = matches!(b, Source) && !app.preview || b == Preview && app.preview;
        paint_button(app, c, b, r, label, active);
    }
    c.fill(Rect::new(0, 172, 320, 20), DARK);
    c.fill(Rect::new(0, 172, 320, 1), EDGE);
    if app.error {
        c.text(7, 179, &truncate(&app.notice, 51), 1, 0xffab96);
    } else {
        let name = if app.doc.path.as_os_str().is_empty() {
            "Untitled".into()
        } else {
            app.doc.path.display().to_string()
        };
        let detail = if !app.notice.is_empty() {
            app.notice.clone()
        } else if app.preview {
            format!(
                "Markdown   {}%",
                if app.preview_limit == 0 {
                    100
                } else {
                    100 * app.scroll / app.preview_limit
                }
            )
        } else {
            let (r, col) = app.doc.position();
            format!("Ln {}  Col {}", r + 1, col + 1)
        };
        let x = 314 - 6 * detail.len() as u16;
        c.text(x, 179, &detail, 1, MUTED);
        let dirty = app.doc.dirty();
        c.text(
            6,
            179,
            if dirty { "*" } else { ">" },
            1,
            if dirty { GOLD } else { MINT },
        );
        c.text(
            16,
            179,
            &truncate(&name, usize::from(x - 26) / 6),
            1,
            if dirty { GOLD } else { MINT },
        );
    }
    if let Some(dialog) = &app.dialog {
        modal(app, c, dialog);
    }
}
