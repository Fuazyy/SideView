use crate::crop::Crop;
use windows_sys::Win32::Foundation::RECT;

pub const WIDTHS: [i32; 4] = [15, 20, 25, 30];
pub const CORNERS: [&str; 4] = ["Top left", "Top right", "Bottom right", "Bottom left"];

#[derive(Clone, Copy)]
pub struct Settings {
    pub corner: usize,
    pub size: usize,
    pub transparency: u8,
    // Fraction of the available travel, not a pixel coordinate. A move to
    // the right edge stays on that edge after a resize or resolution change.
    pub position: Option<(u16, u16)>,
    pub crop: Crop,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            corner: 1,
            size: 1,
            transparency: 0,
            position: None,
            crop: Crop::default(),
        }
    }
}

impl Settings {
    pub fn alpha(self) -> u8 {
        (((100 - self.transparency as u16) * 255 + 50) / 100) as u8
    }

    // Use physical pixels on the primary monitor. Bound portrait and unusually
    // wide sources on both axes to avoid covering the middle of the game.
    pub fn placement(self, display: RECT, source: (i32, i32)) -> RECT {
        let dw = display.right - display.left;
        let dh = display.bottom - display.top;
        let margin = (dh / 90).max(1);
        let max_w = (dw * WIDTHS[self.size] / 100).max(1);
        let max_h = (dh * 38 / 100).max(1);
        let aspect = self.crop.aspect(source);
        let w = (max_w as f64).min(max_h as f64 * aspect).round().max(1.) as i32;
        let h = (max_h as f64).min(max_w as f64 / aspect).round().max(1.) as i32;
        let (x, y) = if let Some((fx, fy)) = self.position {
            let offset = |value: u16, span: i32| {
                (value as f64 * span as f64 / u16::MAX as f64).round() as i32
            };
            (
                display.left + offset(fx, dw - w),
                display.top + offset(fy, dh - h),
            )
        } else {
            let x = if matches!(self.corner, 1 | 2) {
                display.right - margin - w
            } else {
                display.left + margin
            };
            let y = if self.corner >= 2 {
                display.bottom - margin - h
            } else {
                display.top + margin
            };
            (x, y)
        };
        RECT {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
    }

    pub fn move_to(&mut self, display: RECT, origin: (i32, i32), size: (i32, i32)) {
        let fraction = |distance: i32, span: i32| {
            ((distance as f64 / span.max(1) as f64).clamp(0., 1.) * u16::MAX as f64).round() as u16
        };
        self.position = Some((
            fraction(
                origin.0 - display.left,
                display.right - display.left - size.0,
            ),
            fraction(
                origin.1 - display.top,
                display.bottom - display.top - size.1,
            ),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: RECT = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    #[test]
    fn default_is_opaque_top_right() {
        let s = Settings::default();
        let r = s.placement(HD, (1280, 720));
        assert_eq!((r.left, r.top, r.right, r.bottom), (1524, 12, 1908, 228));
        assert_eq!(s.alpha(), 255);
    }

    #[test]
    fn custom_placement_tracks_the_pointer_and_clamps_on_resize() {
        let mut s = Settings::default();
        s.move_to(HD, (331, 257), (384, 216));
        let r = s.placement(HD, (1280, 720));
        assert_eq!((r.left, r.top), (331, 257));
        s.move_to(HD, (-200, 1200), (384, 216));
        s.size = 3;
        let r = s.placement(HD, (1920, 1080));
        assert_eq!((r.left, r.bottom), (0, 1080));
    }

    #[test]
    fn transparency_slider_has_101_distinct_steps() {
        let alpha = |transparency| {
            Settings {
                transparency,
                ..Default::default()
            }
            .alpha()
        };
        assert_eq!((alpha(0), alpha(50), alpha(100)), (255, 128, 0));
        for n in 1..=100 {
            assert!(alpha(n - 1) > alpha(n));
        }
    }

    #[test]
    fn corner_cycle_is_clockwise() {
        let screen = RECT {
            left: -1920,
            right: 0,
            ..HD
        };
        for (corner, xy) in [(-1908, 12), (-396, 12), (-396, 852), (-1908, 852)]
            .into_iter()
            .enumerate()
        {
            let r = Settings {
                corner,
                ..Default::default()
            }
            .placement(screen, (1920, 1080));
            assert_eq!((r.left, r.top), xy);
        }
    }

    #[test]
    fn preserve_aspect_and_bound_tall_windows() {
        for size in 0..4 {
            for (w, h) in [(9, 16), (16, 9), (7, 11), (32, 9), (1, 1)] {
                let r = Settings {
                    size,
                    ..Default::default()
                }
                .placement(HD, (w, h));
                let (dx, dy) = (r.right - r.left, r.bottom - r.top);
                assert!(dx <= 576 && dy <= 410);
                assert!((dx * h - dy * w).abs() <= w.max(h) / 2);
            }
        }
    }
}
