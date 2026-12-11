//! What the interface is made of: rectangles, colours, shapes and ink, in
//! logical pixels (96 to the inch; the renderer scales them).

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub const EVERYWHERE: Rect = Rect::new(-1e5, -1e5, 2e5, 2e5);
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }
    pub fn contains(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.1 >= self.y && p.0 < self.right() && p.1 < self.bottom()
    }
    pub fn inset(&self, d: f32) -> Rect {
        self.inset_xy(d, d)
    }
    pub fn inset_xy(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, (self.w - 2.0 * dx).max(0.0), (self.h - 2.0 * dy).max(0.0))
    }
    pub fn shifted(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
    pub fn intersect(&self, o: Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Rect::new(x, y, (self.right().min(o.right()) - x).max(0.0), (self.bottom().min(o.bottom()) - y).max(0.0))
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }
    /// A rectangle of this size in the middle of this one.
    pub fn middle(&self, w: f32, h: f32) -> Rect {
        Rect::new(self.x + (self.w - w) * 0.5, self.y + (self.h - h) * 0.5, w, h)
    }
    /// Take `h` off the top (and `gap` more), returning what was taken.
    pub fn cut_top(&mut self, h: f32, gap: f32) -> Rect {
        let r = Rect::new(self.x, self.y, self.w, h);
        self.y += h + gap;
        self.h = (self.h - h - gap).max(0.0);
        r
    }
    pub fn cut_bottom(&mut self, h: f32, gap: f32) -> Rect {
        let r = Rect::new(self.x, self.bottom() - h, self.w, h);
        self.h = (self.h - h - gap).max(0.0);
        r
    }
    pub fn cut_left(&mut self, w: f32, gap: f32) -> Rect {
        let r = Rect::new(self.x, self.y, w, self.h);
        self.x += w + gap;
        self.w = (self.w - w - gap).max(0.0);
        r
    }
    pub fn cut_right(&mut self, w: f32, gap: f32) -> Rect {
        let r = Rect::new(self.right() - w, self.y, w, self.h);
        self.w = (self.w - w - gap).max(0.0);
        r
    }
    /// `n` equal columns, `gap` apart.
    pub fn columns(&self, n: usize, gap: f32) -> Vec<Rect> {
        let w = (self.w - gap * (n as f32 - 1.0)) / n as f32;
        (0..n).map(|i| Rect::new(self.x + i as f32 * (w + gap), self.y, w, self.h)).collect()
    }
}

/// A colour: sRGB red, green, blue, and alpha (not premultiplied).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color(pub [f32; 4]);

pub const fn rgb(v: u32) -> Color {
    rgba(v, 1.0)
}

pub const fn rgba(v: u32, a: f32) -> Color {
    Color([((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0, a])
}

impl Color {
    pub fn alpha(self, a: f32) -> Color {
        Color([self.0[0], self.0[1], self.0[2], a])
    }
    /// Fainter by `k`.
    pub fn faded(self, k: f32) -> Color {
        self.alpha(self.0[3] * k)
    }
    pub fn mix(self, o: Color, t: f32) -> Color {
        let mut c = [0.0; 4];
        for (i, c) in c.iter_mut().enumerate() {
            *c = self.0[i] + (o.0[i] - self.0[i]) * t;
        }
        Color(c)
    }
    /// This colour laid over an opaque one.
    pub fn over(self, o: Color) -> Color {
        let a = self.0[3];
        let m = |i: usize| self.0[i] * a + o.0[i] * (1.0 - a);
        Color([m(0), m(1), m(2), 1.0])
    }
}

/// The faces and sizes text comes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Font {
    /// 13, the interface's text.
    Body,
    Strong,
    /// 12.
    Small,
    SmallStrong,
    /// 11.
    Caption,
    CaptionStrong,
    /// 15, a row's name.
    Large,
    /// 22, headings.
    Title,
    /// 26, a page's heading.
    Hero,
    /// Fixed width, 11.
    Mono,
    MonoStrong,
}

impl Font {
    /// (size, semibold, fixed width)
    pub fn spec(self) -> (f32, bool, bool) {
        match self {
            Font::Body => (13.0, false, false),
            Font::Strong => (13.0, true, false),
            Font::Small => (12.0, false, false),
            Font::SmallStrong => (12.0, true, false),
            Font::Caption => (11.0, false, false),
            Font::CaptionStrong => (11.0, true, false),
            Font::Large => (15.0, true, false),
            Font::Title => (22.0, true, false),
            Font::Hero => (26.0, true, false),
            Font::Mono => (11.0, false, true),
            Font::MonoStrong => (11.0, true, true),
        }
    }
    /// The height a line of it takes.
    pub fn line(self) -> f32 {
        (self.spec().0 * 1.36).round()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Icons: strokes (or a fill) in a 24 by 24 square, as SVG path data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    ChevronDown,
    ChevronRight,
    Reproject,
    Lens,
    Headset,
    Sidebar,
    Help,
    Close,
    Check,
    Warning,
    Copy,
    Folder,
    Play,
    Stop,
    Rename,
    Trash,
    Search,
    Globe,
    Keyboard,
    /// XRMimic's mark (116 by 56 rather than square).
    Mark,
    MarkEyes,
}

impl Icon {
    /// (SVG path data, stroke width; 0: filled)
    pub fn path(self) -> (&'static str, f32) {
        match self {
            Icon::ChevronDown => ("M6 9l6 6 6-6", 2.0),
            Icon::ChevronRight => ("M9 6l6 6-6 6", 2.0),
            Icon::Reproject => ("M20 12a8 8 0 0 1-14.3 4.9M4 12a8 8 0 0 1 14.3-4.9M18.5 3v4.5H14M5.5 21v-4.5H10", 1.8),
            Icon::Lens => ("M3.5 12a8.5 8.5 0 1 1 17 0a8.5 8.5 0 1 1-17 0z M8 12a4 4 0 1 1 8 0a4 4 0 1 1-8 0z", 1.8),
            Icon::Headset => {
                ("M5 7h14a3 3 0 0 1 3 3v4a3 3 0 0 1-3 3h-3.5l-1.6-2h-3.8l-1.6 2H5a3 3 0 0 1-3-3v-4a3 3 0 0 1 3-3z", 1.8)
            }
            Icon::Sidebar => {
                ("M6 4.5h12a3 3 0 0 1 3 3v9a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3v-9a3 3 0 0 1 3-3z M14.5 4.5v15", 1.8)
            }
            Icon::Help => {
                ("M3 12a9 9 0 1 1 18 0a9 9 0 1 1-18 0z M9.6 9.4a2.5 2.5 0 1 1 3.6 2.3c-.8.4-1.2 1-1.2 1.8M12 16.9v.1", 1.8)
            }
            Icon::Close => ("M6 6l12 12M18 6L6 18", 2.0),
            Icon::Check => ("M5 12.5l4.5 4.5L19 7.5", 2.2),
            Icon::Warning => ("M12 4l9 15.5H3zM12 10v4.5M12 17.2v.1", 2.0),
            Icon::Copy => (
                "M11 8.5h6a2.5 2.5 0 0 1 2.5 2.5v6a2.5 2.5 0 0 1-2.5 2.5h-6a2.5 2.5 0 0 1-2.5-2.5v-6a2.5 2.5 0 0 1 2.5-2.5z \
                 M15.5 8.5V6.5a2 2 0 0 0-2-2h-7a2 2 0 0 0-2 2v7a2 2 0 0 0 2 2h2",
                1.8,
            ),
            Icon::Folder => ("M3.5 7.5a2 2 0 0 1 2-2h4l2 2.5h7a2 2 0 0 1 2 2v7.5a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z", 1.8),
            Icon::Play => ("M8 5.5v13l10.5-6.5z", 0.0),
            Icon::Stop => {
                ("M8.5 6h7a2.5 2.5 0 0 1 2.5 2.5v7a2.5 2.5 0 0 1-2.5 2.5h-7a2.5 2.5 0 0 1-2.5-2.5v-7a2.5 2.5 0 0 1 2.5-2.5z", 0.0)
            }
            Icon::Rename => ("M4 20l1-4.5L16.5 4a2 2 0 0 1 3 3L8 18.5z", 1.8),
            Icon::Trash => ("M5 7h14M10 7V4.5h4V7M7 7l1 12.5h8L17 7", 1.8),
            Icon::Search => ("M4 10.5a6.5 6.5 0 1 1 13 0a6.5 6.5 0 1 1-13 0z M15.5 15.5L20 20", 1.8),
            Icon::Globe => (
                "M3 12a9 9 0 1 1 18 0a9 9 0 1 1-18 0z M3.5 12h17 M12 3a13 13 0 0 1 0 18 M12 3a13 13 0 0 0 0 18",
                1.8,
            ),
            Icon::Keyboard => (
                "M5 6.5h14a2.5 2.5 0 0 1 2.5 2.5v6a2.5 2.5 0 0 1-2.5 2.5H5a2.5 2.5 0 0 1-2.5-2.5v-6A2.5 2.5 0 0 1 5 6.5z \
                 M6.5 10.2v.1M10 10.2v.1M13.8 10.2v.1M17.5 10.2v.1M8 14h8",
                1.8,
            ),
            Icon::Mark => (
                "M56 16H236a40 40 0 0 1 40 40v30a40 40 0 0 1-40 40h-48l-20-26h-44l-20 26h-48a40 40 0 0 1-40-40v-30a40 40 0 0 1 40-40z",
                14.0,
            ),
            Icon::MarkEyes => (
                "M92 81a16 16 0 1 1 32 0a16 16 0 1 1-32 0z M188 81a16 16 0 1 1 32 0a16 16 0 1 1-32 0z",
                0.0,
            ),
        }
    }
    /// The size its path is drawn in.
    pub fn viewbox(self) -> (f32, f32) {
        match self {
            Icon::Mark | Icon::MarkEyes => (292.0, 142.0),
            _ => (24.0, 24.0),
        }
    }
}

/// A rounded rectangle: optionally glass, then a fill, a light along its top
/// edge, a line around it and a shadow under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub rect: Rect,
    pub radius: f32,
    /// Continuous ("squircle") corners rather than arcs of circles.
    pub smooth: bool,
    /// Fill from `fill[0]` to `fill[1]`: downwards, or from corner to corner.
    pub fill: [Color; 2],
    pub diagonal: bool,
    /// Under the fill: the blurred picture behind, saturated, with this tint.
    pub glass: Option<(f32, f32, Color)>,
    pub line: Color,
    pub line_w: f32,
    pub light: Color,
    /// (blur, down, strength)
    pub shadow: (f32, f32, f32),
    pub clip: Rect,
}

impl Shape {
    pub fn fill(rect: Rect, radius: f32, c: Color) -> Shape {
        Shape {
            rect,
            radius,
            smooth: false,
            fill: [c, c],
            diagonal: false,
            glass: None,
            line: Color::default(),
            line_w: 0.0,
            light: Color::default(),
            shadow: (0.0, 0.0, 0.0),
            clip: Rect::EVERYWHERE,
        }
    }
}

/// Text or an icon.
#[derive(Clone, Debug, PartialEq)]
pub enum Ink {
    Text { text: String, rect: Rect, font: Font, color: Color, align: Align, wrap: bool, clip: Rect },
    Icon { icon: Icon, rect: Rect, color: Color, clip: Rect },
}

/// Shapes, and the ink on them; layers go over one another.
#[derive(Clone, Debug, Default)]
pub struct Layer {
    pub shapes: Vec<Shape>,
    pub ink: Vec<Ink>,
    /// How much of it shows (0..1) and how far it is moved, while it comes in.
    pub alpha: f32,
    pub offset: (f32, f32),
}

impl Layer {
    pub fn new() -> Layer {
        Layer { alpha: 1.0, ..Default::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cutting_leaves_the_rest() {
        let mut r = Rect::new(10.0, 10.0, 100.0, 50.0);
        assert_eq!(r.cut_top(20.0, 5.0), Rect::new(10.0, 10.0, 100.0, 20.0));
        assert_eq!(r, Rect::new(10.0, 35.0, 100.0, 25.0));
        assert_eq!(r.cut_right(30.0, 10.0), Rect::new(80.0, 35.0, 30.0, 25.0));
        assert_eq!(r.w, 60.0);
        let c = Rect::new(0.0, 0.0, 100.0, 10.0).columns(2, 10.0);
        assert_eq!(c[1], Rect::new(55.0, 0.0, 45.0, 10.0));
    }
}
