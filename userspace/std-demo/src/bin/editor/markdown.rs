//! Streaming Markdown preview. Layout uses document coordinates. Only the
//! visible lines reach the canvas, and no per-character layout tree is kept.
use potom_gui_toolkit::{Canvas, Rect};

const WHITE: u32 = 0xe6efff;
const MINT: u32 = 0x60ebc3;
const BLUE: u32 = 0x83bfff;
const GOLD: u32 = 0xffcf89;
const CODE: u32 = 0x203650;
const RIGHT: u16 = 302;
const LEFT: u16 = 16;
pub const TOP: u16 = 28;
pub const HEIGHT: usize = 144;

#[derive(Clone, Copy, Default)]
struct Style {
    bold: bool,
    italic: bool,
    code: bool,
    link: bool,
    strike: bool,
}

fn inline(mut line: &str, style: Style, depth: u8, write: &mut impl FnMut(&str, Style)) {
    // Limit nesting and the scan for a closing delimiter on malformed input.
    if depth == 4 {
        write(line, style);
        return;
    }
    while !line.is_empty() {
        let mut chars = line.chars();
        let ch = chars.next().unwrap();
        let rest = chars.as_str();
        let scan = &rest[..rest.floor_char_boundary(1024.min(rest.len()))];
        if ch == '\\'
            && let Some(next) = scan.as_bytes().first()
            && next.is_ascii_punctuation()
        {
            write(&rest[..1], style);
            line = &rest[1..];
            continue;
        }
        if ch == '['
            && let Some(end) = scan.find("](")
            && let Some(close) = scan[end + 2..].find(')')
        {
            inline(
                &rest[..end],
                Style {
                    link: true,
                    ..style
                },
                depth + 1,
                write,
            );
            line = &rest[end + 3 + close..];
            continue;
        }
        let mut marked = style;
        let marker = match ch {
            '~' if rest.starts_with('~') => {
                marked.strike = true;
                "~~"
            }
            '*' if rest.starts_with('*') => {
                marked.bold = true;
                "**"
            }
            '_' if rest.starts_with('_') => {
                marked.bold = true;
                "__"
            }
            '*' => {
                marked.italic = true;
                "*"
            }
            '_' => {
                marked.italic = true;
                "_"
            }
            '`' => {
                marked.code = true;
                "`"
            }
            _ => "",
        };
        if !marker.is_empty()
            && let Some(end) = scan[marker.len() - 1..].find(marker)
            && end > 0
        {
            let body = &line[marker.len()..marker.len() + end];
            if marked.code {
                write(body, marked);
            } else {
                inline(body, marked, depth + 1, write);
            }
            line = &line[2 * marker.len() + end..];
            continue;
        }
        // Keep punctuation inside ordinary words (e.g. file_name.txt).
        let len = rest
            .find(['\\', '[', '*', '`', '~', '_'])
            .unwrap_or(rest.len());
        write(&line[..ch.len_utf8() + len], style);
        line = &rest[len..];
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Block {
    Text,
    Heading,
    Quote,
    Code,
}

struct Layout<'a, 'b> {
    canvas: &'a mut Canvas<'b>,
    scroll: usize,
    y: usize,
    x: u16,
    margin: u16,
    scale: u16,
    block: Block,
    color: u32,
}
impl Layout<'_, '_> {
    fn screen_y(&self) -> Option<u16> {
        // Top and bottom bars are painted last to clip partial lines.
        let y = self
            .y
            .checked_add(usize::from(TOP))?
            .checked_sub(self.scroll)?;
        (y < HEIGHT + usize::from(TOP)).then_some(y as u16)
    }
    fn background(&mut self) {
        if let Some(y) = self.screen_y() {
            match self.block {
                Block::Quote => {
                    self.canvas.fill(Rect::new(LEFT, y, 282, 12), 0x172f45);
                    self.canvas.fill(Rect::new(LEFT, y, 2, 12), MINT);
                }
                Block::Code => self.canvas.fill(Rect::new(LEFT, y, 286, 12), 0x0b1729),
                _ => {}
            }
        }
    }
    fn next(&mut self) {
        self.y += usize::from(7 * self.scale + 5);
        self.x = self.margin;
    }
    fn span(&mut self, text: &str, style: Style) {
        let step = 6 * self.scale;
        let color = if style.code {
            GOLD
        } else if style.link {
            BLUE
        } else if style.bold {
            MINT
        } else {
            self.color
        };
        for word in text.split_inclusive([' ', '\t']) {
            let width = word.trim_end().chars().count() * usize::from(step);
            if self.x > self.margin && width + usize::from(self.x) > usize::from(RIGHT) {
                self.next();
                self.background();
            }
            for ch in word.chars() {
                if self.x + step > RIGHT {
                    self.next();
                    self.background();
                    if ch.is_whitespace() {
                        continue;
                    }
                }
                if ch == '\t' {
                    self.x += 4 * step;
                    continue;
                }
                if let Some(y) = self.screen_y() {
                    if style.code {
                        self.canvas
                            .fill(Rect::new(self.x, y, step, 7 * self.scale + 4), CODE);
                    }
                    self.canvas.styled_text(
                        self.x,
                        y + 2,
                        ch.encode_utf8(&mut [0; 4]),
                        self.scale,
                        color,
                        style.bold,
                        style.italic,
                    );
                    if style.link || style.strike {
                        let line = if style.link {
                            7 * self.scale + 3
                        } else {
                            3 * self.scale + 2
                        };
                        self.canvas
                            .fill(Rect::new(self.x, y + line, step, 1), color);
                    }
                }
                self.x += step;
            }
        }
    }
}

pub fn paint(text: &str, canvas: &mut Canvas<'_>, scroll: usize) -> usize {
    let mut l = Layout {
        canvas,
        scroll,
        y: 6,
        x: LEFT,
        margin: LEFT,
        scale: 1,
        block: Block::Text,
        color: WHITE,
    };
    let mut fence = None;
    for raw in text.lines() {
        let mut line = raw.trim_start();
        if let Some(marker) = fence {
            if line.starts_with(marker) {
                fence = None;
                l.y += 3;
                continue;
            }
            line = raw;
        } else if line.starts_with("```") || line.starts_with("~~~") {
            fence = Some(&line[..3]);
            l.y += 3;
            continue;
        } else if line.is_empty() {
            l.y += 6;
            continue;
        }
        l.margin = LEFT;
        l.color = WHITE;
        l.scale = 1;
        l.block = Block::Text;
        if fence.is_some() {
            l.block = Block::Code;
            l.color = GOLD;
            l.margin += 7;
        } else if line.len() >= 3
            && ['-', '*', '_']
                .iter()
                .any(|&c| line.chars().all(|v| v == c))
        {
            if let Some(y) = l.screen_y() {
                l.canvas.fill(Rect::new(LEFT, y + 4, 284, 1), 0x3d5670);
            }
            l.y += 9;
            continue;
        } else if let Some((hashes, title)) = line.split_once(' ')
            && (1..=6).contains(&hashes.len())
            && hashes.chars().all(|c| c == '#')
        {
            l.block = Block::Heading;
            l.y += 2;
            l.scale = if hashes.len() == 1 { 2 } else { 1 };
            l.color = if hashes.len() == 1 { MINT } else { BLUE };
            line = title;
        } else if let Some(quote) = line.strip_prefix('>') {
            l.block = Block::Quote;
            l.color = 0xbad5e6;
            l.margin += 9;
            line = quote.trim_start();
        } else if line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ") {
            line = &line[2..];
            let check = line.starts_with("[x] ") || line.starts_with("[X] ");
            let task = check || line.starts_with("[ ] ");
            let x = LEFT + (raw.len() - line.len() - 2).min(8) as u16 * 3;
            if let Some(y) = l.screen_y() {
                if task {
                    l.canvas.fill(
                        Rect::new(x, y + 2, 8, 8),
                        if check { MINT } else { 0x7892ab },
                    );
                    l.canvas.fill(Rect::new(x + 1, y + 3, 6, 6), 0x112035);
                    if check {
                        l.canvas.text(x + 2, y + 2, "x", 1, MINT);
                    }
                } else {
                    l.canvas.fill(Rect::new(x + 2, y + 4, 4, 4), MINT);
                }
            }
            if task {
                line = &line[4..];
            }
            l.margin = x + 13;
        } else if let Some((number, tail)) = line.split_once(". ")
            && (1..=5).contains(&number.len())
            && number.bytes().all(|c| c.is_ascii_digit())
        {
            if let Some(y) = l.screen_y() {
                l.canvas
                    .text(LEFT, y + 2, &line[..number.len() + 1], 1, MINT);
            }
            l.margin += 6 * (number.len() as u16 + 2);
            line = tail;
        }
        l.x = l.margin;
        l.background();
        if l.block == Block::Code {
            l.span(line, Style::default());
        } else {
            inline(line, Style::default(), 0, &mut |s, style| l.span(s, style));
        }
        l.next();
        if l.block == Block::Heading {
            if let Some(y) = l.screen_y() {
                l.canvas.fill(Rect::new(LEFT, y, 284, 1), 0x294963);
            }
            l.y += 4;
        }
    }
    l.y + 5
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline_markup() {
        let mut spans = Vec::new();
        inline(
            "**Жирный** *em* [Docs](/docs) `x` ~~delete~~ \\*",
            Style::default(),
            0,
            &mut |s, style| {
                if !s.trim().is_empty() {
                    spans.push((s.to_owned(), style));
                }
            },
        );
        assert_eq!(
            spans.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(),
            ["Жирный", "em", "Docs", "x", "delete", "*"]
        );
        assert!(
            spans[0].1.bold
                && spans[1].1.italic
                && spans[2].1.link
                && spans[3].1.code
                && spans[4].1.strike
        );
    }
    #[test]
    fn layout_wrap_and_scroll() {
        let mut pixels = vec![0; 320 * 192];
        let mut c = Canvas {
            area: Rect::new(0, 0, 320, 192),
            pixels: &mut pixels,
        };
        let s = format!(
            "# Test\n> quote\n- [x] item\n```\nlet a = 1;\n```\n{}\n\n---\n",
            "абвг".repeat(2000)
        );
        let h = paint(&s, &mut c, 0);
        assert!(h > HEIGHT && c.pixels.contains(&MINT) && c.pixels.contains(&GOLD));
        assert_eq!(paint(&s, &mut c, h - HEIGHT), h);
    }
}
