//! Time-based interpolation independent of the clock source and renderer.
use crate::Rect;
use core::time::Duration;

pub const FRAME_INTERVAL: Duration = Duration::from_micros(1_000_000 / 30);
pub const FULL: u16 = 1024;

pub fn mix(from: u16, to: u16, amount: u16) -> u16 {
    let t = u32::from(amount.min(FULL));
    ((u32::from(from) * (1024 - t) + u32::from(to) * t + 512) / 1024) as u16
}

pub fn color(from: u32, to: u32, amount: u16) -> u32 {
    let channel = |shift: u32| {
        let a = (from >> shift) & 255;
        let b = (to >> shift) & 255;
        u32::from(mix(a as u16, b as u16, amount)) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// Smoothstep with exact endpoints, even if the renderer skips frames.
pub fn ease(elapsed: Duration, duration: Duration) -> u16 {
    if elapsed >= duration {
        return FULL;
    }
    let t = (elapsed.as_nanos() * 1024 / duration.as_nanos()) as u32;
    ((t * t * (3072 - 2 * t) + 524288) >> 20) as u16
}

pub fn rect(from: Rect, to: Rect, amount: u16) -> Rect {
    Rect::new(
        mix(from.x, to.x, amount),
        mix(from.y, to.y, amount),
        mix(from.width, to.width, amount),
        mix(from.height, to.height, amount),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_is_monotonic_and_bounded() {
        let duration = Duration::from_millis(160);
        let sample = |ms| ease(Duration::from_millis(ms), duration);
        assert_eq!(sample(0), 0);
        assert_eq!(sample(80), 512);
        assert_eq!(sample(900), FULL);
        assert!((1..=160).all(|i| sample(i) >= sample(i - 1)));
        assert_eq!(ease(Duration::ZERO, Duration::ZERO), FULL);
    }

    #[test]
    fn interpolation_is_channel_wise_and_reversible() {
        assert_eq!(color(0xff0000, 0x0000ff, 512), 0x800080);
        let a = Rect::new(0, 65535, 600, 400);
        let b = Rect::new(65535, 0, 80, 28);
        assert!(rect(a, b, 0) == a && rect(a, b, FULL) == b);
        assert!(rect(a, b, 256) == rect(b, a, 768));
    }
}
