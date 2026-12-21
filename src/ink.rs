//! A local or remote drawing. Only normalized pointer events travel over the
//! network along with the sender's relative time for each event.
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Tool {
    Pen,
    Highlighter,
    Line,
    Arrow,
    Rect,
    Ellipse,
    Eraser,
}

const TOOLS: [Tool; 7] = [
    Tool::Pen,
    Tool::Highlighter,
    Tool::Line,
    Tool::Arrow,
    Tool::Rect,
    Tool::Ellipse,
    Tool::Eraser,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    pub tool: Tool,
    pub color: u32,
    pub width: u8,
    pub square: bool,
    pub opacity: u8,
    pub fade_ms: u32,
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            tool: Tool::Pen,
            color: 0xff4c63,
            width: 5,
            square: false,
            opacity: 100,
            fade_ms: 0,
        }
    }
}

impl Brush {
    fn valid(self) -> bool {
        self.color <= 0xffffff
            && (1..=64).contains(&self.width)
            && (1..=100).contains(&self.opacity)
            && (self.fade_ms == 0 || (250..=30_000).contains(&self.fade_ms))
    }

    fn bytes(self) -> [u8; 9] {
        let [_, r, g, b] = self.color.to_be_bytes();
        let [hi, lo] = (self.fade_ms as u16).to_be_bytes();
        [
            self.tool as u8,
            r,
            g,
            b,
            self.width,
            self.square as u8,
            self.opacity,
            hi,
            lo,
        ]
    }

    fn from_bytes(bytes: [u8; 9]) -> Option<Self> {
        let [tool, r, g, b, width, square, opacity, hi, lo] = bytes;
        let brush = Self {
            tool: *TOOLS.get(tool as usize)?,
            color: u32::from_be_bytes([0, r, g, b]),
            width,
            square: match square {
                0 => false,
                1 => true,
                _ => return None,
            },
            opacity,
            fade_ms: u16::from_be_bytes([hi, lo]).into(),
        };
        brush.valid().then_some(brush)
    }

    pub fn encode(self) -> String {
        use std::fmt::Write;
        let mut value = String::with_capacity(18);
        for byte in self.bytes() {
            let _ = write!(value, "{byte:02x}");
        }
        value
    }

    pub fn decode(value: &str) -> Option<Self> {
        if value.len() != 18 || !value.is_ascii() {
            return None;
        }
        let mut bytes = [0; 9];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).ok()?;
        }
        Self::from_bytes(bytes)
    }

    fn freehand(self) -> bool {
        matches!(self.tool, Tool::Pen | Tool::Highlighter | Tool::Eraser)
    }

    fn thickness(self, height: u32) -> f32 {
        let factor = if self.tool == Tool::Highlighter {
            2.0
        } else {
            1.0
        };
        (self.width as f32 * factor * height as f32 / 1080.0).max(1.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Begin(Brush, f32, f32),
    Point(f32, f32),
    End,
    Undo,
    Redo,
    Clear,
}

fn valid_point(x: f32, y: f32) -> bool {
    (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)
}

impl Event {
    pub fn packet(self, time: u64) -> Vec<u8> {
        let mut data = self.encode();
        data.extend(time.to_be_bytes());
        data
    }

    pub fn from_packet(bytes: &[u8]) -> Option<(Self, u64)> {
        let (body, time) = bytes.split_last_chunk::<8>()?;
        Some((Self::decode(body)?, u64::from_be_bytes(*time)))
    }

    pub fn encode(self) -> Vec<u8> {
        let mut data = Vec::with_capacity(18);
        match self {
            Self::Begin(b, _, _) => {
                data.push(1);
                data.extend(b.bytes());
            }
            Self::Point(..) => data.push(2),
            Self::End => data.push(3),
            Self::Undo => data.push(4),
            Self::Redo => data.push(5),
            Self::Clear => data.push(6),
        }
        if let Self::Begin(_, x, y) | Self::Point(x, y) = self {
            data.extend(x.to_be_bytes());
            data.extend(y.to_be_bytes());
        }
        data
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        match data {
            [3] => Some(Self::End),
            [4] => Some(Self::Undo),
            [5] => Some(Self::Redo),
            [6] => Some(Self::Clear),
            [1, ..] if data.len() == 18 => {
                let brush = Brush::from_bytes(data[1..10].try_into().ok()?)?;
                let (x, y) = Self::coordinates(&data[10..])?;
                Some(Self::Begin(brush, x, y))
            }
            [2, xy @ ..] if xy.len() == 8 => {
                let (x, y) = Self::coordinates(xy)?;
                Some(Self::Point(x, y))
            }
            _ => None,
        }
    }

    fn coordinates(bytes: &[u8]) -> Option<(f32, f32)> {
        let x = f32::from_be_bytes(bytes[..4].try_into().ok()?);
        let y = f32::from_be_bytes(bytes[4..].try_into().ok()?);
        valid_point(x, y).then_some((x, y))
    }
}

const MAX_HISTORY: usize = 192;
const MAX_POINTS: usize = 16_384;
// Bound the work for long, rapidly zig-zagging strokes independently of DPI.
const MAX_TRAVEL: f32 = 48.0;

#[derive(Clone, Copy)]
struct Sample {
    x: f32,
    y: f32,
    time: u64,
}

impl Sample {
    fn travel(self, other: Self) -> f32 {
        (self.x - other.x).abs() + (self.y - other.y).abs()
    }
}

struct Stroke {
    brush: Brush,
    points: VecDeque<Sample>,
    resume: Option<Sample>,
    travel: f32,
}

impl Stroke {
    fn new(mut brush: Brush, sample: Sample) -> Self {
        // Eraser operations are masks on earlier marks. Expiring a mask by
        // itself would bring those erased marks back.
        if brush.tool == Tool::Eraser {
            brush.fade_ms = 0;
        }
        Self {
            brush,
            points: VecDeque::from([sample]),
            resume: None,
            travel: 0.0,
        }
    }

    fn remove_first(&mut self) {
        if let Some(old) = self.points.pop_front()
            && let Some(first) = self.points.front()
        {
            self.travel = (self.travel - old.travel(*first)).max(0.0);
        } else {
            self.travel = 0.0;
        }
    }

    fn push(&mut self, sample: Sample) {
        // A paused drag can outlive its last visible mark. Preserve the
        // shape's original anchor or the freehand tail's timestamp.
        if let Some(prev) = self.resume.take() {
            self.points.push_back(prev);
        }
        if !self.brush.freehand() && self.points.len() == 2 {
            self.points.pop_back();
            self.travel = 0.0;
        }
        if let Some(prev) = self.points.back() {
            if prev.x == sample.x && prev.y == sample.y {
                return;
            }
            self.travel += sample.travel(*prev);
        }
        self.points.push_back(sample);
        while self.points.len() > MAX_POINTS || self.travel > MAX_TRAVEL {
            self.remove_first();
        }
    }

    fn expire(&mut self, now: u64) {
        let duration = u64::from(self.brush.fade_ms);
        if duration == 0 {
            return;
        }
        let expired = |s: &Sample| now.saturating_sub(s.time) >= duration;
        if self.points.back().is_some_and(expired) {
            self.resume = if self.brush.freehand() {
                self.points.back().copied()
            } else {
                self.points.front().copied()
            };
            self.points.clear();
            self.travel = 0.0;
        } else if self.brush.freehand() {
            // Keep one sample before the cutoff so we can interpolate the tail.
            while self.points.get(1).is_some_and(expired) {
                self.remove_first();
            }
        }
    }
}

enum Action {
    Draw(Stroke),
    Clear,
}

impl Action {
    fn keep(&mut self, now: u64) -> bool {
        if let Self::Draw(s) = self {
            s.expire(now);
            !s.points.is_empty()
        } else {
            true
        }
    }
}

#[derive(Default)]
pub struct Canvas {
    history: VecDeque<Action>,
    redo: Vec<Action>,
    live: Option<Stroke>,
}

impl Canvas {
    fn visible(&self) -> impl Iterator<Item = &Stroke> {
        let start = self
            .history
            .iter()
            .rposition(|a| matches!(a, Action::Clear))
            .map_or(0, |i| i + 1);
        self.history
            .range(start..)
            .filter_map(|a| match a {
                Action::Draw(s) => Some(s),
                Action::Clear => None,
            })
            .chain(self.live.iter())
            .filter(|s| !s.points.is_empty())
    }

    fn finish(&mut self) {
        if let Some(s) = self.live.take()
            && !s.points.is_empty()
        {
            self.history.push_back(Action::Draw(s));
        }
    }

    fn bound(&mut self) {
        let mut vertices = 0;
        let mut travel = 0.0;
        let mut keep = 0;
        for action in self.history.iter().rev().take(MAX_HISTORY) {
            if let Action::Draw(s) = action {
                vertices += s.points.len();
                travel += s.travel;
                if vertices > MAX_POINTS || travel > MAX_TRAVEL {
                    break;
                }
            }
            keep += 1;
        }
        self.history.drain(..self.history.len() - keep);
    }

    pub fn apply(&mut self, e: Event, now: u64) {
        if let Event::Point(x, y) = e {
            if valid_point(x, y)
                && let Some(live) = self.live.as_mut()
            {
                live.expire(now);
                live.push(Sample { x, y, time: now });
            }
            return;
        }
        self.tick(now);
        match e {
            Event::Begin(brush, x, y) if brush.valid() && valid_point(x, y) => {
                self.finish();
                self.redo.clear();
                self.live = Some(Stroke::new(brush, Sample { x, y, time: now }));
            }
            Event::End => self.finish(),
            Event::Clear => {
                self.finish();
                self.redo.clear();
                if !self.is_empty() {
                    self.history.push_back(Action::Clear);
                }
            }
            Event::Undo => {
                self.finish();
                if let Some(action) = self.history.pop_back() {
                    self.redo.push(action);
                }
            }
            Event::Redo => {
                if self.live.is_none()
                    && let Some(action) = self.redo.pop()
                {
                    self.history.push_back(action);
                }
            }
            _ => return,
        }
        self.bound();
    }

    pub fn is_empty(&self) -> bool {
        !self.visible().any(|s| s.brush.tool != Tool::Eraser)
    }

    pub fn needs_tick(&self) -> bool {
        self.visible().any(|s| s.brush.fade_ms != 0)
    }

    // Project the visible state between network events without mutating undo
    // history. Only sender timestamps are authoritative for removing actions.
    pub fn frame_state(&self, time: u64) -> Option<bool> {
        let mut still = None;
        for s in self.visible().filter(|s| s.brush.tool != Tool::Eraser) {
            if s.brush.fade_ms == 0 {
                still = Some(false);
            } else if s
                .points
                .back()
                .is_some_and(|p| time.saturating_sub(p.time) < u64::from(s.brush.fade_ms))
            {
                return Some(true);
            }
        }
        still
    }

    pub fn tick(&mut self, now: u64) -> bool {
        let redraw = self.needs_tick();
        self.history.retain_mut(|a| a.keep(now));
        self.redo.retain_mut(|a| a.keep(now));
        if let Some(s) = self.live.as_mut() {
            s.expire(now);
        }
        redraw
    }

    pub fn visible_bounds(&self, width: u32, height: u32) -> Option<(i32, i32, i32, i32)> {
        if width == 0 || height == 0 || width > 65_535 || height > 65_535 {
            return None;
        }
        let (mut left, mut top, mut right, mut bottom) = (width as i32, height as i32, 0, 0);
        for stroke in self.visible().filter(|s| s.brush.tool != Tool::Eraser) {
            let size = stroke.brush.thickness(height);
            let extra = if stroke.brush.tool == Tool::Arrow {
                arrow_size(size, height) * 1.2
            } else {
                0.0
            };
            let pad = (size * 0.5 + extra).ceil() as i32 + 2;
            for p in &stroke.points {
                let (x, y) = ((p.x * width as f32) as i32, (p.y * height as f32) as i32);
                left = left.min(x - pad);
                top = top.min(y - pad);
                right = right.max(x + pad);
                bottom = bottom.max(y + pad);
            }
        }
        (left < right && top < bottom).then_some((
            left.max(0),
            top.max(0),
            right.min(width as i32),
            bottom.min(height as i32),
        ))
    }

    /// Draw into a cleared, tightly packed, premultiplied BGRA region.
    /// The region uses physical pixels and an exclusive right/bottom edge.
    pub fn render_region(
        &self,
        bgra: &mut [u8],
        width: u32,
        height: u32,
        now: u64,
        rect: (i32, i32, i32, i32),
    ) {
        let (left, top, right, bottom) = rect;
        if left < 0
            || top < 0
            || right <= left
            || bottom <= top
            || right as u32 > width
            || bottom as u32 > height
            || width > 65_535
            || height > 65_535
        {
            return;
        }
        let (w, h) = (right - left, bottom - top);
        if bgra.len() / 4 < w as usize * h as usize {
            return;
        }
        let mut mask = Mask::new(w, h);
        for stroke in self.visible() {
            let brush = stroke.brush;
            let size = brush.thickness(height);
            let node = |sample: &Sample| {
                let age = now.saturating_sub(sample.time);
                Vertex {
                    x: (sample.x * width as f32).min((width - 1) as f32) - left as f32,
                    y: (sample.y * height as f32).min((height - 1) as f32) - top as f32,
                    life: if brush.fade_ms == 0 {
                        1.0
                    } else {
                        1.0 - age as f32 / brush.fade_ms as f32
                    },
                }
            };
            let mut start = node(&stroke.points[0]);
            let end = node(stroke.points.back().unwrap());
            if end.life <= 0.0 {
                continue;
            }
            if brush.freehand() {
                let mut prior = None;
                if stroke.points.len() == 1 {
                    mask.segment(start, start, size * 0.5, brush.square, None, false);
                }
                let mut points = stroke.points.iter().skip(1);
                while let Some(p) = points.next() {
                    let next = node(p);
                    if next.life > 0.0 {
                        prior = Some(mask.segment(
                            start,
                            next,
                            size * 0.5,
                            brush.square,
                            prior,
                            points.len() != 0,
                        ));
                    }
                    start = next;
                }
            } else {
                // Geometric tools are one object whose shape tracks the pointer.
                let mut line = |a, b| {
                    mask.segment(a, b, size * 0.5, brush.square, None, false);
                };
                start.life = end.life;
                let (dx, dy) = (end.x - start.x, end.y - start.y);
                match brush.tool {
                    Tool::Rect if dx != 0.0 && dy != 0.0 => {
                        let b = Vertex { x: end.x, ..start };
                        let d = Vertex { y: end.y, ..start };
                        line(start, b);
                        line(b, end);
                        line(end, d);
                        line(d, start);
                    }
                    Tool::Ellipse if dx != 0.0 && dy != 0.0 => {
                        // Adaptive tessellation keeps the chord error subpixel.
                        let steps =
                            ((dx.abs().max(dy.abs()) * 10.0).sqrt().ceil() as i32).clamp(12, 768);
                        let mut prev = Vertex {
                            x: end.x,
                            y: start.y + dy * 0.5,
                            ..end
                        };
                        for i in 1..=steps {
                            let (sin, cos) =
                                (std::f32::consts::TAU * i as f32 / steps as f32).sin_cos();
                            let p = Vertex {
                                x: start.x + dx * 0.5 * (1.0 + cos),
                                y: start.y + dy * 0.5 * (1.0 + sin),
                                ..end
                            };
                            line(prev, p);
                            prev = p;
                        }
                    }
                    Tool::Arrow if dx != 0.0 || dy != 0.0 => {
                        line(start, end);
                        let length = (dx * dx + dy * dy).sqrt();
                        let ratio = (arrow_size(size, height) / length).min(0.6);
                        let (ax, ay) = (dx * ratio, dy * ratio);
                        for side in [-0.48, 0.48] {
                            line(
                                end,
                                Vertex {
                                    x: end.x - ax + side * ay,
                                    y: end.y - ay - side * ax,
                                    ..end
                                },
                            );
                        }
                    }
                    _ => line(start, end),
                }
            }
            mask.blend(bgra, brush);
        }
    }
}

fn arrow_size(size: f32, height: u32) -> f32 {
    (size * 3.0).max(height as f32 * 0.015)
}

#[derive(Clone, Copy)]
struct Vertex {
    x: f32,
    y: f32,
    life: f32,
}

// A plane through an endpoint cuts off the repeated brush tip at each
// intermediate sample. Return the part of this scanline forward of the cut.
#[derive(Clone, Copy)]
struct Direction(f32, f32);

impl Direction {
    fn forward(self, point: Vertex, y: f32, left: f32, right: f32) -> (f32, f32) {
        let dot = (y - point.y) * self.1;
        if self.0 > 0.0 {
            (left.max(point.x - dot / self.0), right)
        } else if self.0 < 0.0 {
            (left, right.min(point.x - dot / self.0))
        } else if dot < 0.0 {
            (f32::INFINITY, f32::NEG_INFINITY)
        } else {
            (left, right)
        }
    }
}

// Merge coverage of adjacent segments *before* blending a stroke. This avoids
// dark dots at every sample in a transparent marker line. Only allocate tiles
// touched by ink, not an additional screen-sized image for each layer.
const TILE: usize = 16;
struct Block {
    index: usize,
    pixels: [u8; TILE * TILE],
}
struct Mask {
    slots: Vec<usize>,
    blocks: Vec<Block>,
    stride: usize,
    width: i32,
    height: i32,
}

impl Mask {
    fn new(width: i32, height: i32) -> Self {
        let stride = (width as usize).div_ceil(TILE);
        Self {
            slots: vec![0; stride * (height as usize).div_ceil(TILE)],
            blocks: Vec::new(),
            stride,
            width,
            height,
        }
    }

    fn cover(&mut self, x: usize, y: usize, alpha: u8) {
        let index = (y / TILE) * self.stride + x / TILE;
        let slot = &mut self.slots[index];
        if *slot == 0 {
            self.blocks.push(Block {
                index,
                pixels: [0; TILE * TILE],
            });
            *slot = self.blocks.len();
        }
        let pixel = &mut self.blocks[*slot - 1].pixels[(y % TILE) * TILE + x % TILE];
        *pixel = (*pixel).max(alpha);
    }

    fn segment(
        &mut self,
        a: Vertex,
        b: Vertex,
        radius: f32,
        square: bool,
        prior: Option<Direction>,
        trim_end: bool,
    ) -> Direction {
        let pad = radius + 0.5;
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        // A square nib uses the nearest point in the max norm, with cuts
        // through its corners instead of perpendicular to the path.
        let sign = |v: f32| if v == 0.0 { 0.0 } else { v.signum() };
        let dir = if square {
            Direction(sign(dx), sign(dy))
        } else {
            Direction(dx, dy)
        };
        let length2 = dx * dx + dy * dy;
        let inv = if length2 > 0.0 { length2.recip() } else { 0.0 };
        let inv_sum = if length2 > 0.0 {
            (dx.abs() + dy.abs()).recip()
        } else {
            0.0
        };
        let (min_x, max_x) = (a.x.min(b.x), a.x.max(b.x));
        let (min_y, max_y) = (a.y.min(b.y), a.y.max(b.y));
        if min_x - pad >= self.width as f32 || max_x + pad < 0.0 {
            return dir;
        }
        let y0 = ((min_y - pad).ceil() as i32).max(0);
        let y1 = ((max_y + pad) as i32).min(self.height - 1);
        for y in y0..=y1 {
            // Narrow the scanline to the brush's sweep rather than walking
            // the entire bounding box of a long diagonal.
            let yf = y as f32;
            let v = yf - a.y;
            let (left, right) = if dy.abs() > f32::EPSILON {
                let x0 = a.x + dx * ((v - pad) / dy).clamp(0.0, 1.0);
                let x1 = a.x + dx * ((v + pad) / dy).clamp(0.0, 1.0);
                (x0.min(x1), x0.max(x1))
            } else {
                (min_x, max_x)
            };
            let (mut lo, mut hi) = (left - pad, right + pad);
            if let Some(previous) = prior {
                // Include the turn's outside corner between the two cuts.
                let (lo1, hi1) = dir.forward(a, yf, lo, hi);
                let (lo2, hi2) = previous.forward(a, yf, lo, hi);
                lo = lo1.min(lo2);
                hi = hi1.max(hi2);
            }
            if trim_end {
                (lo, hi) = Direction(-dir.0, -dir.1).forward(b, yf, lo, hi);
            }
            let x0 = (lo.ceil() as i32).max(0);
            let x1 = (hi.floor() as i32).min(self.width - 1);
            for x in x0..=x1 {
                let xf = x as f32;
                let u = xf - a.x;
                let t =
                    ((u * dir.0 + v * dir.1) * if square { inv_sum } else { inv }).clamp(0.0, 1.0);
                let distance = if square {
                    // Distance to a segment swept by an axis-aligned square nib.
                    ((u * dy - v * dx).abs() * inv_sum)
                        .max(min_x - xf)
                        .max(xf - max_x)
                        .max(min_y - yf)
                        .max(yf - max_y)
                } else {
                    let (rx, ry) = (u - t * dx, v - t * dy);
                    (rx * rx + ry * ry).sqrt()
                };
                let life = a.life + (b.life - a.life) * t;
                if distance < pad && life > 0.0 {
                    let coverage = (pad - distance).min(1.0) * life;
                    self.cover(x as usize, y as usize, (coverage * 255.0 + 0.5) as u8);
                }
            }
        }
        dir
    }

    fn blend(&mut self, bgra: &mut [u8], brush: Brush) {
        let [_, r, g, b] = brush.color.to_be_bytes();
        let (opacity, color) = match brush.tool {
            Tool::Eraser => (255, [0; 4]),
            Tool::Highlighter => (u32::from(brush.opacity), [b, g, r, 255]),
            _ => ((u32::from(brush.opacity) * 255 + 50) / 100, [b, g, r, 255]),
        };
        for block in self.blocks.drain(..) {
            self.slots[block.index] = 0;
            let ox = (block.index % self.stride) * TILE;
            let oy = (block.index / self.stride) * TILE;
            for (i, &value) in block.pixels.iter().enumerate() {
                if value == 0 {
                    continue;
                }
                let x = ox + i % TILE;
                let y = oy + i / TILE;
                let offset = (y * self.width as usize + x) * 4;
                let alpha = (u32::from(value) * opacity + 127) / 255;
                for (out, src) in bgra[offset..offset + 4].iter_mut().zip(color) {
                    *out = ((u32::from(src) * alpha + u32::from(*out) * (255 - alpha) + 127) / 255)
                        as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Event::*;

    fn brush(tool: Tool) -> Brush {
        Brush {
            tool,
            color: 0xff8000,
            width: 40,
            ..Brush::default()
        }
    }

    fn render(canvas: &Canvas, now: u64) -> Vec<u8> {
        let mut image = vec![0; 100 * 108 * 4];
        canvas.render_region(&mut image, 100, 108, now, (0, 0, 100, 108));
        image
    }

    fn pixel(image: &[u8], x: usize, y: usize) -> &[u8] {
        let i = (y * 100 + x) * 4;
        &image[i..i + 4]
    }

    #[test]
    fn wire_and_preferences_round_trip() {
        for tool in TOOLS {
            let brush = Brush {
                color: 0x01fe2a,
                square: true,
                width: 64,
                opacity: 1,
                fade_ms: 30_000,
                ..brush(tool)
            };
            assert_eq!(Brush::decode(&brush.encode()), Some(brush));
            for event in [
                Begin(brush, 1.0, 0.0),
                Point(0.3, 0.8),
                End,
                Undo,
                Redo,
                Clear,
            ] {
                let mut data = event.encode();
                assert_eq!(Event::decode(&data), Some(event));
                for n in 0..data.len() {
                    assert_eq!(Event::decode(&data[..n]), None);
                }
                data.push(0);
                assert_eq!(Event::decode(&data), None);
            }
        }
    }

    #[test]
    fn malformed_events_cannot_create_invalid_strokes() {
        assert_eq!(Brush::decode("ああああああ"), None);
        assert_eq!(Brush::decode("ff0000000100640000"), None);
        let pen = Brush::default();
        let mut c = Canvas::default();
        for v in [-0.1, 1.1, f32::NAN, f32::INFINITY] {
            for e in [Begin(pen, v, 0.5), Point(0.5, v)] {
                c.apply(e, 0);
                assert_eq!(Event::decode(&e.encode()), None);
            }
        }
        assert!(c.is_empty());
        for (index, value) in [
            (0, 8),
            (1, 7),
            (5, 0),
            (5, 65),
            (6, 2),
            (7, 0),
            (7, 101),
            (8, 255),
            (9, 249),
        ] {
            let mut data = Begin(pen, 0.0, 0.0).encode();
            data[index] = value;
            assert_eq!(Event::decode(&data), None);
        }
    }

    #[test]
    fn alpha_is_premultiplied_and_one_stroke_cannot_darken_itself() {
        let mut c = Canvas::default();
        let pen = Brush {
            opacity: 50,
            ..brush(Tool::Pen)
        };
        for e in [Begin(pen, 0.1, 0.5), Point(0.9, 0.5), Point(0.1, 0.5), End] {
            c.apply(e, 0);
        }
        assert_eq!(pixel(&render(&c, 0), 50, 54), &[0, 64, 128, 128]);
        c.apply(Begin(pen, 0.5, 0.5), 0);
        assert_eq!(pixel(&render(&c, 0), 50, 54), &[0, 96, 192, 192]);
        let mut highlight = Canvas::default();
        highlight.apply(Begin(brush(Tool::Highlighter), 0.5, 0.5), 0);
        assert_eq!(pixel(&render(&highlight, 0), 53, 54)[3], 100);
    }

    #[test]
    fn nib_shape_and_pixel_size_follow_the_output() {
        for square in [false, true] {
            let mut c = Canvas::default();
            let pen = Brush {
                width: 60,
                square,
                ..brush(Tool::Pen)
            };
            c.apply(Begin(pen, 0.5, 0.5), 0);
            let small = render(&c, 0);
            assert_eq!(pixel(&small, 53, 57)[3] != 0, square);
            assert_eq!(pixel(&small, 54, 54)[3], 0);
            let mut large = [0; 8 * 4];
            c.render_region(&mut large, 200, 216, 0, (100, 108, 108, 109));
            assert_eq!(large[4 * 4 + 3], 255);
            assert_eq!(large[7 * 4 + 3], 0);
        }
    }

    #[test]
    fn eraser_really_clears_alpha_and_undo_restores_original_color() {
        let mut c = Canvas::default();
        c.apply(Begin(brush(Tool::Pen), 0.1, 0.5), 0);
        c.apply(Point(0.9, 0.5), 0);
        c.apply(End, 0);
        let original = render(&c, 0);
        let eraser = Brush {
            fade_ms: 500,
            opacity: 10,
            ..brush(Tool::Eraser)
        };
        c.apply(Begin(eraser, 0.5, 0.4), 1);
        c.apply(Point(0.5, 0.6), 1);
        c.apply(End, 1);
        assert!(!c.tick(700));
        let erased = render(&c, 700);
        assert_eq!(pixel(&erased, 50, 54), &[0; 4]);
        assert_eq!(pixel(&erased, 30, 54), pixel(&original, 30, 54));
        c.apply(Undo, 701);
        assert_eq!(render(&c, 701), original);
        c.apply(Redo, 702);
        assert_eq!(render(&c, 702), erased);
    }

    #[test]
    fn clear_can_be_undone_and_a_new_stroke_cancels_redo() {
        let mut c = Canvas::default();
        c.apply(Begin(Brush::default(), 0.5, 0.5), 0);
        c.apply(Clear, 1);
        assert!(c.is_empty());
        assert!(c.visible_bounds(100, 108).is_none());
        c.apply(Undo, 2);
        assert!(!c.is_empty());
        c.apply(Redo, 3);
        assert!(c.is_empty());
        c.apply(Undo, 4);
        c.apply(Begin(Brush::default(), 0.1, 0.9), 5);
        c.apply(End, 5);
        c.apply(Redo, 5);
        assert_eq!(c.visible().count(), 2);
        for _ in 0..(MAX_HISTORY + 1) {
            c.apply(Begin(Brush::default(), 0.0, 0.0), 5);
            c.apply(End, 5);
        }
        assert_eq!(c.history.len(), MAX_HISTORY);
    }

    #[test]
    fn fade_travels_along_live_and_completed_ink_then_stops_redrawing() {
        let mut c = Canvas::default();
        let pen = Brush {
            fade_ms: 2000,
            ..brush(Tool::Pen)
        };
        c.apply(Begin(pen, 0.1, 0.5), 1000);
        c.apply(Point(0.5, 0.5), 1750);
        c.apply(Point(0.9, 0.5), 2500);
        assert!(c.tick(2600));
        let image = render(&c, 2600);
        let alpha = |x| pixel(&image, x, 54)[3];
        assert!(alpha(10) < alpha(20) && alpha(20) < alpha(50) && alpha(50) < alpha(90));
        assert_eq!(alpha(10), 51);
        assert_eq!(alpha(90), 242);
        assert!(c.tick(3100));
        let tail = render(&c, 3100);
        assert_eq!(pixel(&tail, 10, 54)[3], 0);
        assert!(pixel(&tail, 20, 54)[3] > 0);
        c.apply(End, 3200);
        assert!(c.tick(3800));
        assert_eq!(pixel(&render(&c, 3800), 50, 54)[3], 0);
        assert!(!c.is_empty());
        assert!(c.tick(4500));
        assert!(c.is_empty());
        assert!(!c.needs_tick());
        assert!(!c.tick(4600));
    }

    #[test]
    fn geometric_tools_only_use_origin_and_latest_position() {
        for tool in [Tool::Rect, Tool::Ellipse, Tool::Line, Tool::Arrow] {
            let mut c = Canvas::default();
            c.apply(Begin(brush(tool), 0.2, 0.25), 0);
            c.apply(Point(0.5, 1.0), 1);
            c.apply(Point(0.8, 0.75), 2);
            let image = render(&c, 2);
            let ink = |x, y| pixel(&image, x, y)[3] != 0;
            assert!(!ink(50, 107));
            assert_eq!(ink(50, 54), matches!(tool, Tool::Line | Tool::Arrow));
            assert_eq!(ink(50, 27), matches!(tool, Tool::Rect | Tool::Ellipse));
            assert_eq!(ink(20, 27), tool != Tool::Ellipse);
            assert_eq!(ink(70, 78), tool == Tool::Arrow);
        }
    }

    #[test]
    fn paused_drag_keeps_its_anchor_when_ink_fades() {
        for tool in [Tool::Pen, Tool::Line] {
            let mut c = Canvas::default();
            let brush = Brush {
                fade_ms: 1000,
                ..brush(tool)
            };
            c.apply(Begin(brush, 0.1, 0.5), 1000);
            assert!(c.tick(2000));
            assert!(c.is_empty());
            assert!(!c.needs_tick());
            c.apply(Point(0.9, 0.5), 2000);
            let image = render(&c, 2000);
            let expected = if tool == Tool::Line { 255 } else { 128 };
            assert_eq!(pixel(&image, 50, 54)[3], expected);
        }
    }

    #[test]
    fn trimming_overlapping_nibs_does_not_cut_holes_at_turns() {
        let points = [
            (2.0, 2.0),
            (8.2, 8.5),
            (8.2, 8.7),
            (8.2, 19.6),
            (20.0, 19.6),
            (13.3, 4.7),
            (13.3, 4.7),
            (4.0, -1.0),
            (10.0, 12.0),
            (8.0, 20.0),
            (11.0, 18.0),
            (3.0, 12.0),
            (5.0, 2.0),
            (11.2, 4.6),
            (13.1, 4.6),
        ]
        .map(|(x, y)| Vertex { x, y, life: 1.0 });
        for square in [true, false] {
            for path in points.windows(3) {
                let raster = |trim| {
                    let mut image = vec![0; 24 * 24 * 4];
                    let mut mask = Mask::new(24, 24);
                    let dir = mask.segment(path[0], path[1], 5.1, square, None, trim);
                    mask.segment(path[1], path[2], 5.1, square, trim.then_some(dir), false);
                    mask.blend(&mut image, brush(Tool::Pen));
                    image
                };
                for (x, y) in raster(true).iter().zip(raster(false)) {
                    assert!(x.abs_diff(y) <= 1);
                }
            }
        }
    }

    #[test]
    fn cropped_render_matches_full_surface_and_bad_rectangles_are_ignored() {
        let mut c = Canvas::default();
        c.apply(Begin(brush(Tool::Arrow), 0.2, 0.4), 0);
        c.apply(Point(0.65, 0.5), 0);
        c.apply(End, 0);
        let full = render(&c, 0);
        let rect @ (l, t, r, b) = c.visible_bounds(100, 108).unwrap();
        let mut crop = vec![0; ((r - l) * (b - t) * 4) as usize];
        c.render_region(&mut crop, 100, 108, 0, rect);
        for y in 0..108 {
            for x in 0..100 {
                let actual = pixel(&full, x as usize, y as usize);
                if (l..r).contains(&x) && (t..b).contains(&y) {
                    let i = (((y - t) * (r - l) + x - l) * 4) as usize;
                    assert_eq!(actual, &crop[i..i + 4]);
                } else {
                    assert_eq!(actual, &[0; 4]);
                }
            }
        }
        let mut tiny = [22; 4];
        for rect in [
            (0, 0, 100, 108),
            (-1, 0, 0, 1),
            (100, 0, 101, 1),
            (2, 1, 0, 0),
        ] {
            c.render_region(&mut tiny, 100, 108, 0, rect);
            assert_eq!(tiny, [22; 4]);
        }
    }
}
