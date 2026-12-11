use alloc::string::String;

use crate::{Canvas, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Key {
        code: u16,
        pressed: bool,
        text: Option<char>,
    },
    Pointer {
        x: u16,
        y: u16,
        buttons: u8,
        wheel: i8,
    },
    Close,
}

pub trait Widget {
    fn paint(&self, canvas: &mut Canvas<'_>);
    fn event(&mut self, _event: Event) -> bool {
        false
    }
}

pub struct Label<'a> {
    pub bounds: Rect,
    pub text: &'a str,
    pub color: u32,
    pub scale: u16,
}

impl Widget for Label<'_> {
    fn paint(&self, canvas: &mut Canvas<'_>) {
        canvas.text(
            self.bounds.x,
            self.bounds.y,
            self.text,
            self.scale,
            self.color,
        );
    }
}

#[derive(Clone, Copy, Default)]
pub struct Activation {
    mouse: bool,
    keys: [bool; 2],
    hovered: bool,
}

impl Activation {
    fn update(&mut self, bounds: Rect, event: Event, focused: bool) -> bool {
        match event {
            Event::Pointer { x, y, buttons, .. } => {
                self.hovered = bounds.contains(x, y);
                let down = buttons & 1 != 0;
                let previous = core::mem::replace(&mut self.mouse, down);
                self.hovered && down && !previous
            }
            Event::Key {
                code: key @ (0x1c | 0x39),
                pressed,
                ..
            } => {
                let previous =
                    core::mem::replace(&mut self.keys[usize::from(key == 0x39)], pressed);
                focused && pressed && !previous
            }
            _ => false,
        }
    }
}

pub struct Button<'a> {
    pub bounds: Rect,
    pub label: &'a str,
    pub color: u32,
    pub focused: bool,
    pub activation: Activation,
}

impl Widget for Button<'_> {
    fn paint(&self, canvas: &mut Canvas<'_>) {
        let color = if self.activation.hovered {
            self.color | 0x181818
        } else {
            self.color
        };
        canvas.fill(self.bounds, color);
        canvas.text(
            self.bounds.x.saturating_add(6),
            self.bounds.y.saturating_add(7),
            self.label,
            1,
            0xffffff,
        );
    }

    fn event(&mut self, event: Event) -> bool {
        self.activation.update(self.bounds, event, self.focused)
    }
}

pub struct Checkbox<'a> {
    pub button: Button<'a>,
    pub checked: bool,
}

impl Widget for Checkbox<'_> {
    fn paint(&self, canvas: &mut Canvas<'_>) {
        self.button.paint(canvas);
        if self.checked {
            let rect = self.button.bounds;
            canvas.fill(
                Rect::new(
                    rect.x.saturating_add(rect.width.saturating_sub(8)),
                    rect.y.saturating_add(5),
                    4,
                    4,
                ),
                0xffffff,
            );
        }
    }

    fn event(&mut self, event: Event) -> bool {
        if self.button.event(event) {
            self.checked = !self.checked;
            return true;
        }
        false
    }
}

pub struct ProgressBar {
    pub bounds: Rect,
    pub value: u16,
    pub maximum: u16,
    pub accent: u32,
}

impl Widget for ProgressBar {
    fn paint(&self, canvas: &mut Canvas<'_>) {
        canvas.fill(self.bounds, 0x263545);
        let width = (u32::from(self.bounds.width) * u32::from(self.value.min(self.maximum))
            / u32::from(self.maximum.max(1))) as u16;
        canvas.fill(
            Rect {
                width,
                ..self.bounds
            },
            self.accent,
        );
    }
}

pub struct TextField {
    pub bounds: Rect,
    pub focused: bool,
    value: String,
    max_chars: usize,
}

impl TextField {
    pub fn new(bounds: Rect, max_chars: usize) -> Self {
        Self {
            bounds,
            focused: false,
            value: String::new(),
            max_chars,
        }
    }

    pub fn value(&self) -> &str {
        &self.value
    }
}

impl Widget for TextField {
    fn paint(&self, canvas: &mut Canvas<'_>) {
        canvas.fill(self.bounds, if self.focused { 0x23405a } else { 0x1d2b38 });
        let capacity = usize::from(self.bounds.width.saturating_sub(8) / 6);
        let start = self
            .value
            .char_indices()
            .rev()
            .nth(capacity.saturating_sub(1))
            .map_or(0, |(index, _)| index);
        if capacity != 0 {
            canvas.text(
                self.bounds.x.saturating_add(4),
                self.bounds.y.saturating_add(5),
                &self.value[start..],
                1,
                0xffffff,
            );
        }
    }

    fn event(&mut self, event: Event) -> bool {
        match event {
            Event::Pointer { x, y, buttons, .. } if buttons & 1 != 0 => {
                let focused = self.bounds.contains(x, y);
                core::mem::replace(&mut self.focused, focused) != focused
            }
            Event::Key {
                code: 0x0e,
                pressed: true,
                ..
            } if self.focused => self.value.pop().is_some(),
            Event::Key {
                pressed: true,
                text: Some(ch),
                ..
            } if self.focused
                && !ch.is_control()
                && self.value.chars().count() < self.max_chars =>
            {
                self.value.push(ch);
                true
            }
            _ => false,
        }
    }
}

pub struct Column {
    bounds: Rect,
    spacing: u16,
    offset: u16,
}

impl Column {
    pub fn new(bounds: Rect, spacing: u16) -> Self {
        Self {
            bounds,
            spacing,
            offset: 0,
        }
    }

    pub fn row(&mut self, height: u16) -> Option<Rect> {
        if height > self.bounds.height.saturating_sub(self.offset) {
            return None;
        }
        let y = self.bounds.y.checked_add(self.offset)?;
        self.offset = self
            .offset
            .saturating_add(height)
            .saturating_add(self.spacing);
        Some(Rect::new(self.bounds.x, y, self.bounds.width, height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backspace_removes_one_unicode_scalar() {
        let mut field = TextField::new(Rect::new(400, 480, 120, 20), 8);
        assert!(field.event(Event::Pointer {
            x: 401,
            y: 481,
            buttons: 1,
            wheel: 0
        }));
        for ch in ['A', 'я', '🙂'] {
            assert!(field.event(Event::Key {
                code: 0,
                pressed: true,
                text: Some(ch)
            }));
        }
        assert!(field.event(Event::Key {
            code: 0x0e,
            pressed: true,
            text: None
        }));
        assert_eq!(field.value(), "Aя");
    }

    #[test]
    fn clicking_past_the_old_byte_coordinate_uses_the_full_position() {
        let mut button = Button {
            bounds: Rect::new(500, 400, 40, 16),
            label: "OK",
            color: 0,
            focused: false,
            activation: Activation::default(),
        };
        let click = Event::Pointer {
            x: 510,
            y: 410,
            buttons: 1,
            wheel: 0,
        };
        assert!(button.event(click));
        assert!(!button.event(click));
    }
}
