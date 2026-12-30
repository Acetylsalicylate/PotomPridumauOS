//! Byte offsets always lie on UTF-8 boundaries. A bounded edit log leaves
//! space for the framebuffer and for opening a second document on the 2 MiB heap.
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

pub const LIMIT: usize = 128 * 1024;
const HISTORY: usize = 96 * 1024;

struct Change {
    start: usize,
    removed: String,
    inserted: String,
}

#[derive(Default)]
pub struct Document {
    pub text: String,
    pub path: PathBuf,
    pub cursor: usize,
    pub anchor: usize,
    preferred_col: Option<usize>,
    saved: String,
    bom: bool,
    crlf: bool,
    undo: VecDeque<Change>,
    redo: Vec<Change>,
}

impl Document {
    pub fn load(path: &Path) -> io::Result<Self> {
        let mut bytes = Vec::new();
        File::open(path)?
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() > LIMIT {
            return Err(io::Error::other("File exceeds 128 KiB"));
        }
        if bytes.contains(&0) {
            return Err(io::Error::other("Binary file - use Preview in Files"));
        }
        let input =
            std::str::from_utf8(&bytes).map_err(|_| io::Error::other("Expected UTF-8 text"))?;
        let bom = input.starts_with('\u{feff}');
        let input = input.strip_prefix('\u{feff}').unwrap_or(input);
        let crlf =
            input.contains("\r\n") && input.matches('\n').count() == input.matches("\r\n").count();
        let text = if crlf {
            input.replace("\r\n", "\n")
        } else {
            input.into()
        };
        Ok(Self {
            path: path.into(),
            saved: text.clone(),
            text,
            bom,
            crlf,
            ..Self::default()
        })
    }

    pub fn dirty(&self) -> bool {
        self.text != self.saved
    }
    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }
    pub fn position(&self) -> (usize, usize) {
        let before = &self.text[..self.cursor];
        (
            before.matches('\n').count(),
            before.rsplit('\n').next().unwrap().chars().count(),
        )
    }
    pub fn offset(&self, row: usize, col: usize) -> usize {
        let start = if row == 0 {
            0
        } else {
            self.text
                .match_indices('\n')
                .nth(row - 1)
                .map_or(self.text.len(), |(i, _)| i + 1)
        };
        let line = self.text[start..].split('\n').next().unwrap();
        start + line.char_indices().nth(col).map_or(line.len(), |(i, _)| i)
    }
    pub fn move_to(&mut self, pos: usize, select: bool) {
        self.cursor = pos;
        if !select {
            self.anchor = pos;
        }
        self.preferred_col = None;
    }
    pub fn vertical(&mut self, rows: isize, select: bool) {
        let (row, col) = self.position();
        let col = self.preferred_col.unwrap_or(col);
        let target = row
            .saturating_add_signed(rows)
            .min(self.text.matches('\n').count());
        self.move_to(self.offset(target, col), select);
        self.preferred_col = Some(col);
    }
    pub fn adjacent(&self, forward: bool) -> usize {
        if forward {
            self.cursor
                + self.text[self.cursor..]
                    .chars()
                    .next()
                    .map_or(0, char::len_utf8)
        } else {
            self.text[..self.cursor]
                .char_indices()
                .next_back()
                .map_or(0, |(i, _)| i)
        }
    }
    pub fn horizontal(&mut self, forward: bool, select: bool) {
        let selection = self.selection();
        let next = if !select && !selection.is_empty() {
            if forward {
                selection.end
            } else {
                selection.start
            }
        } else {
            self.adjacent(forward)
        };
        self.move_to(next, select);
    }
    pub fn delete(&mut self, forward: bool) -> io::Result<()> {
        if self.anchor == self.cursor {
            self.anchor = self.adjacent(forward);
        }
        self.replace("")
    }
    pub fn replace(&mut self, inserted: &str) -> io::Result<()> {
        let range = self.selection();
        let new_size = self.text.len() - range.len() + inserted.len();
        if new_size > LIMIT {
            return Err(io::Error::other("Document limit is 128 KiB"));
        }
        if self.text[range.clone()] == *inserted {
            self.move_to(range.end, false);
            return Ok(());
        }
        self.redo.clear();
        let change = Change {
            start: range.start,
            removed: self.text[range.clone()].into(),
            inserted: inserted.into(),
        };
        self.text.replace_range(range, inserted);
        self.move_to(change.start + inserted.len(), false);
        self.undo.push_back(change);
        let mut bytes = self
            .undo
            .iter()
            .map(|c| c.removed.len() + c.inserted.len())
            .sum::<usize>();
        while self.undo.len() > 256 || (bytes > HISTORY && self.undo.len() > 1) {
            let c = self.undo.pop_front().unwrap();
            bytes -= c.removed.len() + c.inserted.len();
        }
        Ok(())
    }
    pub fn history(&mut self, redo: bool) {
        let Some(change) = (if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
        }) else {
            return;
        };
        let (from, to) = if redo {
            (&change.removed, &change.inserted)
        } else {
            (&change.inserted, &change.removed)
        };
        self.text
            .replace_range(change.start..change.start + from.len(), to);
        self.move_to(change.start + to.len(), false);
        if redo {
            self.undo.push_back(change);
        } else {
            self.redo.push(change);
        }
    }

    pub fn save(&mut self, path: &Path, overwrite: bool) -> io::Result<()> {
        let encoded = if self.crlf {
            self.text.replace('\n', "\r\n")
        } else {
            self.text.clone()
        };
        if encoded.len() + 3 * usize::from(self.bom) > LIMIT {
            return Err(io::Error::other("Encoded file exceeds 128 KiB"));
        }
        write_document(path, &encoded, self.bom, overwrite)?;
        self.saved.clone_from(&self.text);
        self.path = path.into();
        Ok(())
    }
}

// FAT rename cannot replace an existing entry. Fully write and sync the new
// data before moving the original aside. Never reuse a previous recovery file.
fn write_document(path: &Path, text: &str, bom: bool, overwrite: bool) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let existing = path.try_exists()?;
    if existing && (!overwrite || !path.is_file()) {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let (temp, backup, mut f) = (0..100)
        .find_map(|i| {
            let temp = parent.join(format!("edit{i:02}.tmp"));
            let backup = parent.join(format!("edit{i:02}.bak"));
            if temp == path || backup == path || backup.exists() {
                return None;
            }
            match File::create_new(&temp) {
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => None,
                result => Some(result.map(|f| (temp, backup, f))),
            }
        })
        .ok_or(io::ErrorKind::AlreadyExists)??;
    let result = (|| {
        if bom {
            f.write_all(b"\xef\xbb\xbf")?;
        }
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        if existing {
            fs::rename(path, &backup)?;
        }
        if let Err(err) = fs::rename(&temp, path) {
            if existing && fs::rename(&backup, path).is_err() {
                return Err(io::Error::other(format!(
                    "Original kept in {}",
                    backup.display()
                )));
            }
            return Err(err);
        }
        if existing {
            let _ = fs::remove_file(&backup);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf8_selection_history_and_vertical_column() {
        let mut doc = Document::default();
        doc.replace("Ёжик\nx\nпривет\n").unwrap();
        doc.move_to(doc.offset(0, 3), false);
        doc.vertical(1, false);
        assert_eq!(doc.position(), (1, 1));
        doc.vertical(1, false);
        assert_eq!(doc.position(), (2, 3));
        doc.horizontal(false, true);
        doc.replace("а").unwrap();
        assert!(doc.text.contains("правет"));
        doc.history(false);
        assert!(doc.text.contains("привет"));
        doc.history(true);
        doc.delete(false).unwrap();
        assert!(doc.text.ends_with("првет\n"));
        doc.move_to(0, false);
        doc.delete(false).unwrap();
        assert_eq!(doc.position(), (0, 0));
    }
    #[test]
    fn no_silent_overwrite_and_preserve_encoding() {
        let root = std::env::temp_dir().join(format!("potom-editor-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("test.md");
        let original = "\u{feff}# Текст\r\n";
        fs::write(&path, original).unwrap();
        let mut doc = Document::load(&path).unwrap();
        assert_eq!(doc.text, "# Текст\n");
        doc.replace("Hi\n").unwrap();
        assert!(doc.save(&path, false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        doc.save(&path, true).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "\u{feff}Hi\r\n# Текст\r\n"
        );
        assert!(!doc.dirty());
        assert!(doc.replace(&"a".repeat(LIMIT)).is_err());
        fs::write(&path, [0, 9]).unwrap();
        assert!(Document::load(&path).is_err());
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
