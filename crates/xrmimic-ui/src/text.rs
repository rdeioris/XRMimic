//! Text on any platform: the system's faces, shaped and laid out with swash
//! the way DirectWrite lays out the interface's text (the same faces on
//! Windows, the same metrics, wrapping and trimming), and rasterised into
//! coverage masks for the renderer's atlas. Icons are rasterised here too.

use crate::draw::{Align, Font, Icon, Rect};
use crate::ui::Measure;
use std::collections::HashMap;
use std::sync::Arc;
use swash::scale::{Render, ScaleContext, Source};
use swash::shape::ShapeContext;
use swash::zeno::{Format, Vector};
use swash::FontRef;

/// One face: a font file's bytes, and the weight to set where it is variable.
struct Face {
    data: Arc<Vec<u8>>,
    offset: u32,
    key: swash::CacheKey,
    wght: Option<f32>,
    /// Ascent, descent and gap, in ems.
    metrics: (f32, f32, f32),
}

impl Face {
    fn load(data: Arc<Vec<u8>>, index: usize, wght: Option<f32>) -> Option<Face> {
        let f = FontRef::from_index(&data, index)?;
        let variable = f.variations().any(|v| v.tag() == swash::tag_from_bytes(b"wght"));
        let wght = wght.filter(|_| variable);
        let vars: Vec<_> = wght.iter().map(|w| ("wght", *w)).collect();
        let m = f.metrics(&f.variations().normalized_coords(vars.iter().copied()).collect::<Vec<_>>());
        let em = m.units_per_em.max(1) as f32;
        let metrics = (m.ascent / em, m.descent / em, m.leading / em);
        let (offset, key) = (f.offset, f.key);
        Some(Face { data, offset, key, wght, metrics })
    }
    fn font(&self) -> FontRef<'_> {
        FontRef { data: &self.data, offset: self.offset, key: self.key }
    }
    fn vars(&self) -> Vec<(&'static str, f32)> {
        self.wght.iter().map(|w| ("wght", *w)).collect()
    }
    fn has(&self, c: char) -> bool {
        self.font().charmap().map(c) != 0
    }
}

/// The faces: the interface's (regular and semibold), the fixed width's, and
/// one for symbols the others lack.
struct Faces {
    list: Vec<Face>,
    /// [sans regular, sans strong, mono regular, mono strong]
    pick: [usize; 4],
    fallback: Option<usize>,
}

fn read(path: &std::path::Path) -> Option<Arc<Vec<u8>>> {
    std::fs::read(path).ok().map(Arc::new)
}

/// The first of `pairs` (regular, strong) in `dir`; without its strong file
/// the regular one is both.
#[cfg(any(windows, test))]
fn pair_in(dir: &std::path::Path, pairs: &[(&str, &str)]) -> Option<[std::path::PathBuf; 2]> {
    let (regular, strong) = pairs.iter().map(|(r, s)| (dir.join(r), dir.join(s))).find(|(r, _)| r.exists())?;
    Some([regular.clone(), if strong.exists() { strong } else { regular }])
}

impl Faces {
    #[cfg(windows)]
    fn find() -> Faces {
        let dir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into()).join("Fonts");
        let mut list = Vec::new();
        let mut pair = |variable: &str, pairs: &[(&str, &str)]| -> Option<[usize; 2]> {
            if let Some(d) = read(&dir.join(variable)) {
                let a = Face::load(d.clone(), 0, Some(400.0))?;
                let b = Face::load(d, 0, Some(600.0))?;
                list.extend([a, b]);
            } else {
                let [regular, strong] = pair_in(&dir, pairs)?;
                let a = Face::load(read(&regular)?, 0, None)?;
                let b = Face::load(read(&strong)?, 0, None)?;
                list.extend([a, b]);
            }
            Some([list.len() - 2, list.len() - 1])
        };
        // Windows' own, then what Proton and Wine ship.
        let sans = pair("SegUIVar.ttf", &[("segoeui.ttf", "seguisb.ttf"), ("arial.ttf", "arialbd.ttf"), ("tahoma.ttf", "tahomabd.ttf")]);
        let mono = pair("CascadiaMono.ttf", &[("consola.ttf", "consolab.ttf"), ("cour.ttf", "courbd.ttf"), ("lucon.ttf", "lucon.ttf")]);
        let fallback = read(&dir.join("seguisym.ttf")).and_then(|d| Face::load(d, 0, None)).map(|f| {
            list.push(f);
            list.len() - 1
        });
        Faces::from(list, sans, mono, fallback)
    }

    #[cfg(not(windows))]
    fn find() -> Faces {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        let mut list = Vec::new();
        let pair = |families: &[&str], generic: fontdb::Family, list: &mut Vec<Face>| -> Option<[usize; 2]> {
            let mut fam: Vec<fontdb::Family> = families.iter().map(|f| fontdb::Family::Name(f)).collect();
            fam.push(generic);
            let one = |weight: u16| -> Option<Face> {
                let id = db.query(&fontdb::Query { families: &fam, weight: fontdb::Weight(weight), ..Default::default() })?;
                let (src, index) = db.face_source(id)?;
                let data = match src {
                    fontdb::Source::File(p) => read(&p)?,
                    fontdb::Source::Binary(b) | fontdb::Source::SharedFile(_, b) => Arc::new(b.as_ref().as_ref().to_vec()),
                };
                Face::load(data, index as usize, Some(weight as f32))
            };
            let (a, b) = (one(400)?, one(600)?);
            list.push(a);
            list.push(b);
            Some([list.len() - 2, list.len() - 1])
        };
        let sans = pair(
            &["Segoe UI Variable", "Segoe UI", "Inter", "Cantarell", "Noto Sans", "DejaVu Sans", "Liberation Sans"],
            fontdb::Family::SansSerif,
            &mut list,
        );
        let mono = pair(
            &["Cascadia Mono", "JetBrains Mono", "Noto Sans Mono", "DejaVu Sans Mono", "Liberation Mono"],
            fontdb::Family::Monospace,
            &mut list,
        );
        // Symbols the faces above often lack (arrows, check marks).
        let fallback = ["DejaVu Sans", "Noto Sans Symbols 2", "Symbola"].iter().find_map(|f| {
            let id = db.query(&fontdb::Query { families: &[fontdb::Family::Name(f)], ..Default::default() })?;
            let (src, index) = db.face_source(id)?;
            let data = match src {
                fontdb::Source::File(p) => read(&p)?,
                fontdb::Source::Binary(b) | fontdb::Source::SharedFile(_, b) => Arc::new(b.as_ref().as_ref().to_vec()),
            };
            let f = Face::load(data, index as usize, None)?;
            list.push(f);
            Some(list.len() - 1)
        });
        Faces::from(list, sans, mono, fallback)
    }

    fn from(list: Vec<Face>, sans: Option<[usize; 2]>, mono: Option<[usize; 2]>, fallback: Option<usize>) -> Faces {
        let sans = sans.or(mono).unwrap_or([0, 0]);
        let mono = mono.unwrap_or(sans);
        Faces { list, pick: [sans[0], sans[1], mono[0], mono[1]], fallback }
    }

    fn of(&self, font: Font) -> usize {
        let (_, strong, mono) = font.spec();
        self.pick[mono as usize * 2 + strong as usize]
    }
}

/// A piece of shaped text that stays together: a character (or a few), its
/// glyphs and its advance, in ems.
#[derive(Clone, Debug)]
struct Cluster {
    glyphs: Vec<(u8, u16, f32, f32)>,
    advance: f32,
    space: bool,
    newline: bool,
}

/// A glyph laid out: face, glyph, and where its origin is, in logical pixels
/// from the layout box's corner (y: the baseline).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub face: u8,
    pub id: u16,
    pub x: f32,
    pub y: f32,
}

/// Text laid out in a box.
#[derive(Clone, Debug, Default)]
pub struct Laid {
    pub glyphs: Vec<Glyph>,
    /// The font size, in logical pixels.
    pub size: f32,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct LayoutKey {
    text: String,
    font: Font,
    w: u32,
    h: u32,
    align: Align,
    wrap: bool,
}

/// A rasterised glyph or icon: coverage, and where its corner goes from the
/// origin it was drawn for, in pixels.
pub struct Mask {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// The faces, and the text shaped and laid out lately.
pub struct Type {
    faces: Faces,
    shaper: ShapeContext,
    scaler: ScaleContext,
    shaped: HashMap<(String, Font), (Arc<Vec<Cluster>>, u64)>,
    layouts: HashMap<LayoutKey, (Arc<Laid>, u64)>,
    sizes: HashMap<(String, Font, u32), ((f32, f32), u64)>,
    ellipsis: HashMap<Font, Arc<Vec<Cluster>>>,
    tick: u64,
}

impl Default for Type {
    fn default() -> Self {
        Self::new()
    }
}

impl Type {
    pub fn new() -> Type {
        Type {
            faces: Faces::find(),
            shaper: ShapeContext::new(),
            scaler: ScaleContext::new(),
            shaped: HashMap::new(),
            layouts: HashMap::new(),
            sizes: HashMap::new(),
            ellipsis: HashMap::new(),
            tick: 0,
        }
    }

    /// Whether any face was found.
    pub fn usable(&self) -> bool {
        !self.faces.list.is_empty()
    }

    /// Forget what has not been used for a while (call once a frame).
    pub fn sweep(&mut self) {
        self.tick += 1;
        if self.tick.is_multiple_of(240) {
            let t = self.tick;
            self.layouts.retain(|_, (_, at)| t - *at < 240);
            self.sizes.retain(|_, (_, at)| t - *at < 240);
            self.shaped.retain(|_, (_, at)| t - *at < 240);
        }
    }

    /// The face's line: (ascent, descent, gap) in ems.
    fn line(&self, font: Font) -> (f32, f32, f32) {
        self.faces.list.get(self.faces.of(font)).map(|f| f.metrics).unwrap_or((0.9, 0.25, 0.0))
    }

    fn shape(&mut self, text: &str, font: Font) -> Arc<Vec<Cluster>> {
        if let Some(s) = self.shaped.get_mut(&(text.to_string(), font)) {
            s.1 = self.tick;
            return s.0.clone();
        }
        let main = self.faces.of(font);
        let mut out = Vec::new();
        if !self.faces.list.is_empty() {
            // Runs of one face: the font's own, or the fallback for what it lacks.
            let mut runs: Vec<(usize, usize, usize)> = Vec::new();
            for (i, c) in text.char_indices() {
                let face = match self.faces.fallback {
                    Some(f) if !c.is_whitespace() && !c.is_control() && !self.faces.list[main].has(c) && self.faces.list[f].has(c) => f,
                    _ => main,
                };
                match runs.last_mut() {
                    Some(r) if r.0 == face => r.2 = i + c.len_utf8(),
                    _ => runs.push((face, i, i + c.len_utf8())),
                }
            }
            for (face, from, to) in runs {
                let f = &self.faces.list[face];
                let vars = f.vars();
                let mut shaper = self.shaper.builder(f.font()).size(1.0).variations(vars.iter().copied()).build();
                let piece = &text[from..to];
                shaper.add_str(piece);
                shaper.shape_with(|c| {
                    let src = &piece[c.source.start as usize..c.source.end as usize];
                    out.push(Cluster {
                        glyphs: c.glyphs.iter().map(|g| (face as u8, g.id, g.x, g.y)).collect(),
                        advance: c.advance(),
                        space: src.chars().all(char::is_whitespace),
                        newline: src.contains('\n'),
                    });
                });
            }
        }
        let out = Arc::new(out);
        self.shaped.insert((text.to_string(), font), (out.clone(), self.tick));
        out
    }

    /// Lines: ranges of clusters, broken at spaces (inside words when one
    /// does not fit) where `wrap`, and at new lines.
    fn lines(clusters: &[Cluster], width: Option<f32>) -> Vec<(usize, usize)> {
        let mut lines = Vec::new();
        let (mut start, mut x, mut brk) = (0, 0.0, None::<usize>);
        let mut i = 0;
        while i < clusters.len() {
            let c = &clusters[i];
            if c.newline {
                lines.push((start, i));
                (start, x, brk) = (i + 1, 0.0, None);
                i += 1;
                continue;
            }
            if let Some(w) = width {
                if !c.space && x + c.advance > w && i > start {
                    match brk.filter(|b| *b > start && *b <= i) {
                        Some(b) => {
                            lines.push((start, b));
                            start = b;
                            x = clusters[b..i].iter().map(|c| c.advance).sum();
                        }
                        None => {
                            lines.push((start, i));
                            (start, x) = (i, 0.0);
                        }
                    }
                    brk = None;
                    if x + c.advance > w && i > start {
                        continue;
                    }
                }
            }
            x += c.advance;
            if c.space {
                brk = Some(i + 1);
            }
            i += 1;
        }
        lines.push((start, clusters.len()));
        lines
    }

    /// (width without the spaces at the end, width with them)
    fn widths(clusters: &[Cluster]) -> (f32, f32) {
        let all: f32 = clusters.iter().map(|c| c.advance).sum();
        let trail: f32 = clusters.iter().rev().take_while(|c| c.space).map(|c| c.advance).sum();
        (all - trail, all)
    }

    /// Lay `text` out in `r` (logical pixels; only its size counts): left,
    /// centred or right; wrapped and from the top, or on one line, centred
    /// up and down and cut short with an ellipsis.
    pub fn layout(&mut self, text: &str, font: Font, r: Rect, align: Align, wrap: bool) -> Arc<Laid> {
        // Half a pixel to spare, so text measured to fit is never cut.
        let (w, h) = (r.w + 0.5, r.h);
        let key = LayoutKey { text: text.to_string(), font, w: w.to_bits(), h: h.to_bits(), align, wrap };
        if let Some(l) = self.layouts.get_mut(&key) {
            l.1 = self.tick;
            return l.0.clone();
        }
        let size = font.spec().0;
        let clusters = self.shape(text, font);
        let (asc, desc, gap) = self.line(font);
        let lh = (asc + desc + gap) * size;
        let lines = Self::lines(&clusters, wrap.then_some(w / size));
        let top = if wrap { 0.0 } else { (h - lines.len() as f32 * lh) * 0.5 };
        let mut glyphs = Vec::new();
        for (n, (a, b)) in lines.into_iter().enumerate() {
            let mut line: Vec<Cluster> = clusters[a..b].to_vec();
            let (mut lw, _) = Self::widths(&line);
            if !wrap && lw * size > w {
                let ell = self.ellipsis(font);
                let ew: f32 = ell.iter().map(|c| c.advance).sum();
                let mut x = 0.0;
                let keep = line.iter().take_while(|c| {
                    x += c.advance;
                    (x + ew) * size <= w
                });
                let mut kept: Vec<Cluster> = keep.cloned().collect();
                while kept.last().is_some_and(|c| c.space) {
                    kept.pop();
                }
                kept.extend(ell.iter().cloned());
                line = kept;
                lw = Self::widths(&line).0;
            }
            let x0 = match align {
                Align::Left => 0.0,
                Align::Center => (w - lw * size) * 0.5,
                Align::Right => w - lw * size,
            };
            let base = top + n as f32 * lh + asc * size;
            let mut x = x0;
            for c in &line {
                for (face, id, gx, gy) in &c.glyphs {
                    glyphs.push(Glyph { face: *face, id: *id, x: x + gx * size, y: base - gy * size });
                }
                x += c.advance * size;
            }
        }
        let laid = Arc::new(Laid { glyphs, size });
        self.layouts.insert(key, (laid.clone(), self.tick));
        laid
    }

    fn ellipsis(&mut self, font: Font) -> Arc<Vec<Cluster>> {
        if let Some(e) = self.ellipsis.get(&font) {
            return e.clone();
        }
        let e = self.shape("\u{2026}", font);
        self.ellipsis.insert(font, e.clone());
        e
    }

    /// A glyph at `px` pixels to the em, its origin `dx` (0..1) of a pixel
    /// to the right of a whole one.
    pub fn glyph(&mut self, face: u8, id: u16, px: f32, dx: f32) -> Option<Mask> {
        let f = self.faces.list.get(face as usize)?;
        let vars = f.vars();
        let mut scaler = self.scaler.builder(f.font()).size(px).hint(false).variations(vars.iter().copied()).build();
        let img = Render::new(&[Source::Outline]).format(Format::Alpha).offset(Vector::new(dx, 0.0)).render(&mut scaler, id)?;
        let p = img.placement;
        Some(Mask { left: p.left, top: -p.top, width: p.width, height: p.height, data: img.data })
    }
}

/// An icon `w` pixels wide, its corner at (`dx`, `dy`) (0..1) of a pixel.
pub fn icon(icon: Icon, w: f32, dx: f32, dy: f32) -> Mask {
    use zeno::{Cap, Join, Stroke, Transform};
    let (path, width) = icon.path();
    let k = w / icon.viewbox().0;
    let mut stroke = Stroke::new(width);
    stroke.cap(Cap::Round).join(Join::Round);
    let mut m = zeno::Mask::new(path);
    if width > 0.0 {
        m.style(stroke);
    }
    m.transform(Some(Transform::scale(k, k).then_translate(dx, dy)));
    let (data, p) = m.render();
    Mask { left: p.left, top: p.top, width: p.width, height: p.height, data }
}

impl Measure for Type {
    fn text(&mut self, text: &str, font: Font, max_w: Option<f32>) -> (f32, f32) {
        let key = (text.to_string(), font, max_w.unwrap_or(0.0).to_bits());
        if let Some(s) = self.sizes.get_mut(&key) {
            s.1 = self.tick;
            return s.0;
        }
        let size = font.spec().0;
        let clusters = self.shape(text, font);
        let (asc, desc, gap) = self.line(font);
        let lines = Self::lines(&clusters, max_w.map(|w| w / size));
        let w = lines.iter().map(|(a, b)| Self::widths(&clusters[*a..*b]).1).fold(0.0, f32::max) * size;
        let s = (w, lines.len() as f32 * (asc + desc + gap) * size);
        self.sizes.insert(key, (s, self.tick));
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faces_fall_back_to_what_proton_ships() {
        let dir = std::env::temp_dir().join(format!("xrmimic-fonts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pairs = [("segoeui.ttf", "seguisb.ttf"), ("arial.ttf", "arialbd.ttf")];
        assert_eq!(pair_in(&dir, &pairs), None);
        std::fs::write(dir.join("arial.ttf"), "").unwrap();
        assert_eq!(pair_in(&dir, &pairs), Some([dir.join("arial.ttf"), dir.join("arial.ttf")]));
        std::fs::write(dir.join("arialbd.ttf"), "").unwrap();
        assert_eq!(pair_in(&dir, &pairs), Some([dir.join("arial.ttf"), dir.join("arialbd.ttf")]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn breaks_at_spaces_then_inside_words() {
        let c = |a: f32, space: bool| Cluster { glyphs: vec![], advance: a, space, newline: false };
        // "aa bb": 1 each, width 2.5: "aa " then "bb"
        let t = [c(1.0, false), c(1.0, false), c(1.0, true), c(1.0, false), c(1.0, false)];
        assert_eq!(Type::lines(&t, Some(2.5)), vec![(0, 3), (3, 5)]);
        // a word longer than the line is cut
        let t = [c(1.0, false), c(1.0, false), c(1.0, false)];
        assert_eq!(Type::lines(&t, Some(1.5)), vec![(0, 1), (1, 2), (2, 3)]);
        assert_eq!(Type::lines(&t, None), vec![(0, 3)]);
    }
}
