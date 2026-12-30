use super::{Desktop, Rect, SHORTCUTS, TITLE, Window, shortcut};
use potom_gui_toolkit::animation::{self, FRAME_INTERVAL, FULL};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(super) struct Motion {
    from: Rect,
    to: Rect,
    pub(super) frame: Rect,
    start: Instant,
    duration: Duration,
}

impl Motion {
    fn new(from: Rect, to: Rect, ms: u64) -> Self {
        Self {
            from,
            to,
            frame: from,
            start: Instant::now(),
            duration: Duration::from_millis(ms),
        }
    }
}

// A subtle lift on entry. Keep the title and all controls at their native size.
fn inset(r: Rect) -> Rect {
    let dx = r.width / 20;
    let dy = r.height / 16;
    Rect::new(r.x + dx, r.y + dy * 2, r.width - 2 * dx, r.height - 2 * dy)
}

pub(super) fn damage(r: Rect) -> Rect {
    Rect::new(
        r.x,
        r.y,
        r.width.saturating_add(5),
        r.height.saturating_add(6),
    )
}

impl Window {
    pub(super) fn frame(&self) -> Rect {
        self.motion.map_or(self.bounds, |m| m.frame)
    }

    pub(super) fn appear(&mut self) {
        self.motion = Some(Motion::new(inset(self.bounds), self.bounds, 150));
    }

    pub(super) fn depart(&mut self) {
        self.motion = Some(Motion::new(self.frame(), inset(self.bounds), 120));
    }

    pub(super) fn transition(&mut self, from: Rect, to: Rect) {
        self.motion = Some(Motion::new(from, to, 180));
    }

    pub(super) fn dock(&self, task: Rect) -> Rect {
        Rect::new(task.x, task.y, task.width, TITLE + 2)
    }

    fn advance(&mut self, now: Instant) -> Option<Rect> {
        let motion = self.motion.as_mut()?;
        let previous = motion.frame;
        let elapsed = now.saturating_duration_since(motion.start);
        let t = animation::ease(elapsed, motion.duration);
        motion.frame = animation::rect(motion.from, motion.to, t);
        let area = damage(previous).union(damage(motion.frame));
        if elapsed >= motion.duration {
            self.motion = None;
        }
        Some(area)
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Highlight {
    pub(super) value: u16,
    from: u16,
    target: u16,
    start: Option<Instant>,
}

impl Highlight {
    fn update(&mut self, hover: bool, now: Instant) -> bool {
        let target = if hover { FULL } else { 0 };
        if target != self.target {
            self.from = self.value;
            self.target = target;
            self.start = Some(now);
        }
        let Some(start) = self.start else {
            return false;
        };
        let t = animation::ease(now.duration_since(start), Duration::from_millis(120));
        let value = animation::mix(self.from, self.target, t);
        if t == FULL {
            self.start = None;
        }
        let changed = self.value != value;
        self.value = value;
        changed
    }
}

impl Desktop {
    pub(super) fn animate(&mut self, now: Instant) {
        if now.duration_since(self.last_frame) < FRAME_INTERVAL {
            return;
        }
        self.last_frame = now;
        let top = self
            .windows
            .iter()
            .rposition(|w| w.visible() && w.frame().contains(self.cursor.x, self.cursor.y));
        let hovered = self.shortcut_at(self.cursor.x, self.cursor.y);
        let hovered_task = self
            .windows
            .iter()
            .find(|w| self.task(w).contains(self.cursor.x, self.cursor.y))
            .map(Window::slot);
        for i in 0..SHORTCUTS.len() {
            if self.highlight[i].update(hovered == Some(i), now) {
                self.invalidate(shortcut(i, self.screen.height));
            }
        }
        for i in 0..self.windows.len() {
            let slot = self.windows[i].slot();
            if self.windows[i]
                .highlight
                .update(hovered_task == Some(slot), now)
            {
                self.invalidate(self.task(&self.windows[i]));
            }
            // Give new clients time to publish their first frame, but still
            // show the window controls if a client stalls during startup.
            if self.windows[i]
                .waiting_since
                .is_some_and(|start| now.duration_since(start) >= Duration::from_millis(250))
            {
                self.windows[i].waiting_since = None;
                if !self.windows[i].minimized {
                    self.windows[i].appear();
                }
            }
            if let Some(area) = self.windows[i].advance(now) {
                self.invalidate(area);
            }
            if !self.windows[i].minimized && self.windows[i].frame().width >= 200 {
                for button in 0..3 {
                    let rect = self.windows[i].button(button);
                    let hover = top == Some(i) && rect.contains(self.cursor.x, self.cursor.y);
                    if self.windows[i].controls[button as usize].update(hover, now) {
                        self.invalidate(rect);
                    }
                }
            }
        }
        if let Some(window) = &mut self.departing {
            let area = window.advance(now);
            if window.motion.is_none() {
                self.departing = None;
            }
            if let Some(area) = area {
                self.invalidate(area);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_reverses_from_displayed_color() {
        let now = Instant::now();
        let mut h = Highlight::default();
        h.update(true, now);
        h.update(true, now + Duration::from_millis(60));
        assert_eq!(h.value, 512);
        h.update(false, now + Duration::from_millis(61));
        assert_eq!(h.value, 512);
        h.update(false, now + Duration::from_millis(200));
        assert_eq!(h.value, 0);
        assert!(!h.update(false, now + Duration::from_millis(300)));
    }
}
