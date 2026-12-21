use windows_sys::Win32::Foundation::RECT;

// All coordinates are fractions of the entire source, independent of DPI and
// window size. Width and height describe the selection at 100% zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub zoom: u16,
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl Default for Crop {
    fn default() -> Self {
        Self {
            zoom: 100,
            left: 0.0,
            top: 0.0,
            width: 1.0,
            height: 1.0,
        }
    }
}

const MIN_SPAN: f64 = 1.0 / 1024.0;

impl Crop {
    pub fn cropped(self) -> bool {
        self != Self::default()
    }

    /// Exact width/height before rounding the displayed rectangle to pixels.
    pub fn aspect(self, size: (i32, i32)) -> f64 {
        (self.width * f64::from(size.0.max(1))) / (self.height * f64::from(size.1.max(1)))
    }

    fn span(self) -> (f64, f64) {
        let scale = 100.0 / f64::from(self.zoom.clamp(100, 400));
        (self.width * scale, self.height * scale)
    }

    fn move_to(&mut self, left: f64, top: f64) {
        let (w, h) = self.span();
        self.left = left.clamp(0.0, 1.0 - w);
        self.top = top.clamp(0.0, 1.0 - h);
    }

    pub fn rect(self, size: (i32, i32)) -> RECT {
        // Round the size only once so panning cannot change the aspect ratio.
        fn axis(start: f64, span: f64, pixels: i32) -> (i32, i32) {
            if pixels <= 0 {
                return (0, 0);
            }
            let length = ((span * f64::from(pixels)).round() as i32).max(1);
            let first = ((start * f64::from(pixels)).round() as i32).clamp(0, pixels - length);
            (first, first + length)
        }
        let (w, h) = self.span();
        let (left, right) = axis(self.left, w, size.0);
        let (top, bottom) = axis(self.top, h, size.1);
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Keep the source point beneath the cursor stationary until we hit an edge.
    pub fn zoom_to(&mut self, zoom: u16, anchor: (f64, f64)) {
        if !anchor.0.is_finite() || !anchor.1.is_finite() {
            return;
        }
        let (old_w, old_h) = self.span();
        self.zoom = zoom.clamp(100, 400);
        let (w, h) = self.span();
        self.move_to(
            self.left + (old_w - w) * anchor.0.clamp(0.0, 1.0),
            self.top + (old_h - h) * anchor.1.clamp(0.0, 1.0),
        );
    }

    /// Dragging the picture to the right reveals content to its left.
    pub fn pan(&mut self, delta: (f64, f64)) {
        if delta.0.is_finite() && delta.1.is_finite() {
            let (w, h) = self.span();
            self.move_to(self.left - delta.0 * w, self.top - delta.1 * h);
        }
    }

    /// The new selection is relative to the currently visible picture.
    pub fn select(&mut self, start: (f64, f64), end: (f64, f64)) {
        let [x1, y1, x2, y2] = [start.0, start.1, end.0, end.1].map(|v| v.clamp(0.0, 1.0));
        let (w, h) = self.span();
        let width = w * (x2 - x1).abs();
        let height = h * (y2 - y1).abs();
        if !(MIN_SPAN..=1.0).contains(&width) || !(MIN_SPAN..=1.0).contains(&height) {
            return;
        }
        self.zoom = 100;
        self.width = width;
        self.height = height;
        self.move_to(self.left + w * x1.min(x2), self.top + h * y1.min(y2));
    }

    pub fn encode(self) -> String {
        format!(
            "{}:{}:{}:{}:{}",
            self.zoom, self.left, self.top, self.width, self.height
        )
    }

    pub fn decode(text: &str) -> Option<Self> {
        let mut fields = text.split(':');
        let crop = Self {
            zoom: fields.next()?.parse().ok()?,
            left: fields.next()?.parse().ok()?,
            top: fields.next()?.parse().ok()?,
            width: fields.next()?.parse().ok()?,
            height: fields.next()?.parse().ok()?,
        };
        let (w, h) = crop.span();
        (fields.next().is_none()
            && (100..=400).contains(&crop.zoom)
            && (MIN_SPAN..=1.0).contains(&crop.width)
            && (MIN_SPAN..=1.0).contains(&crop.height)
            && (0.0..=1.0 - w).contains(&crop.left)
            && (0.0..=1.0 - h).contains(&crop.top))
        .then_some(crop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges(crop: Crop, size: (i32, i32)) -> (i32, i32, i32, i32) {
        let r = crop.rect(size);
        (r.left, r.top, r.right, r.bottom)
    }

    #[test]
    fn anchored_zoom_and_reset() {
        let mut c = Crop::default();
        assert!(!c.cropped());
        c.zoom_to(200, (0.25, 0.75));
        assert!(c.cropped());
        assert_eq!(edges(c, (800, 400)), (100, 150, 500, 350));
        c.zoom_to(500, (0.25, 0.75));
        assert_eq!(c.zoom, 400);
        assert_eq!(edges(c, (800, 400)), (150, 225, 350, 325));
        c.zoom_to(0, (0.25, 0.75));
        assert_eq!(c, Crop::default());
    }

    #[test]
    fn reversed_selection_in_zoomed_view_can_pan_at_100_percent() {
        let mut c = Crop::default();
        c.zoom_to(200, (0.5, 0.5));
        c.select((0.75, 1.0), (0.25, 0.0));
        assert_eq!(c.zoom, 100);
        assert_eq!(edges(c, (800, 400)), (300, 100, 500, 300));
        c.pan((0.25, -0.25));
        assert_eq!(edges(c, (800, 400)), (250, 150, 450, 350));
        assert_eq!(edges(c, (1600, 800)), (500, 300, 900, 700));
        let aspect = c.aspect((801, 400));
        assert_eq!(aspect, 801.0 / 800.0);
        c.zoom_to(255, (0.35, 0.55));
        assert_eq!(c.aspect((801, 400)), aspect);
    }

    #[test]
    fn edge_pan_keeps_size_and_never_escapes_source() {
        let mut c = Crop::default();
        c.zoom_to(200, (0.0, 0.0));
        c.pan((-20.0, -2.0));
        assert_eq!(edges(c, (11, 7)), (5, 3, 11, 7));
        assert_eq!(edges(c, (1, 1)), (0, 0, 1, 1));
        c.pan((20.0, 2.0));
        assert_eq!(edges(c, (11, 7)), (0, 0, 6, 4));
    }

    #[test]
    fn empty_or_tiny_selection_leaves_view_unchanged() {
        let mut c = Crop::default();
        c.select((0.7, 0.0), (0.7, 1.0));
        c.select((0.0, 0.0), (0.00001, 0.9));
        c.select((0.0, f64::NAN), (1.0, 1.0));
        assert_eq!(c, Crop::default());
    }

    #[test]
    fn settings_round_trip_and_validate() {
        let mut c = Crop::default();
        c.select((0.12, 0.3), (1.0, 0.9));
        c.zoom_to(237, (0.7, 0.5));
        c.pan((-1.0, 0.2));
        assert_eq!(Crop::decode(&c.encode()), Some(c));
        for bad in [
            "",
            "99:0:0:1:1",
            "400:0:0:1:0",
            "100:NaN:0:1:1",
            "100:0.1:0:1:1",
            "100:0:0:1:1:extra",
        ] {
            assert_eq!(Crop::decode(bad), None);
        }
    }
}
