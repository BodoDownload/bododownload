//! Software rasterizer for the Lime queue. All public geometry is in DIPs.
//! Top-down, opaque BGRA so Windows can present the backing bytes as-is.
#![allow(clippy::too_many_arguments)]
use ab_glyph::{point, Font, FontRef, GlyphId};
use std::collections::HashMap;
include!("draw_assets/icons.rs");

type Color = [u8; 4];
fn color(rgb: u32) -> Color {
    (rgb | 0xff00_0000).to_le_bytes()
}

#[inline]
fn blend(pixel: &mut Color, ink: Color, opacity: u8) {
    let a = opacity as u32;
    if a == 255 {
        *pixel = ink;
    } else if a != 0 {
        for i in 0..3 {
            pixel[i] = ((ink[i] as u32 * a + pixel[i] as u32 * (255 - a) + 127) / 255) as u8;
        }
    }
}

#[derive(Default)]
struct Stamp {
    x: i32,
    y: i32,
    width: usize,
    alpha: Vec<u8>,
}
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct Fallback {
    pub rect: [f32; 4],
    pub size: f32,
    pub weight: u16,
    pub ink: u32,
    pub text: Vec<u16>,
    pub exclude_count: usize,
}

/// Colors at equal stops on the CSS gradient line, and the translucent sheet.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Wall {
    pub angle: i16,
    pub stops: &'static [u32],
    pub pane: u32,
    pub opacity: u8,
}

// Adjacent scanlines of a linear gradient are translations of one another.
// Cache one strip and a per-row origin instead of a second full-size bitmap.
struct Background {
    wall: Wall,
    line: Vec<Color>,
    offsets: Vec<usize>,
    vertical: bool,
}
impl Background {
    fn new(wall: Wall, width: usize, height: usize) -> Self {
        let (dx, cos) = (wall.angle as f32).to_radians().sin_cos();
        let dy = -cos;
        let vertical = wall.angle % 180 == 0;
        let slope = if vertical { 0. } else { dy / dx };
        let travel = slope * (height.saturating_sub(1) as f32);
        let offsets = (0..height)
            .map(|y| {
                if vertical {
                    y
                } else {
                    (slope * y as f32 - travel.min(0.)).round() as usize
                }
            })
            .collect();
        let len = if vertical {
            height
        } else {
            width + travel.abs().ceil() as usize
        };
        let reverse = if vertical { dy < 0. } else { dx < 0. };
        let line = (0..len)
            .map(|i| {
                let t = (i as f32 + 0.5) / len as f32;
                let pos = (if reverse { 1. - t } else { t }) * (wall.stops.len() - 1) as f32;
                let lo = (pos as usize).min(wall.stops.len() - 2);
                let mut c = color(wall.stops[lo]);
                blend(
                    &mut c,
                    color(wall.stops[lo + 1]),
                    ((pos - lo as f32) * 255.).round() as u8,
                );
                c
            })
            .collect();
        Self {
            wall,
            line,
            offsets,
            vertical,
        }
    }
    fn copy(&self, bytes: &mut [u8], width: usize) {
        if width == 0 {
            return;
        }
        for (line, &start) in bytes
            .as_chunks_mut::<4>()
            .0
            .chunks_exact_mut(width)
            .zip(&self.offsets)
        {
            if self.vertical {
                line.fill(self.line[start]);
            } else {
                line.copy_from_slice(&self.line[start..start + width]);
            }
        }
    }
}

pub struct Canvas {
    background: Option<Background>,
    pub(crate) fallbacks: Vec<Fallback>,
    pub(crate) exclusions: Vec<[f32; 4]>,
    width: usize,
    height: usize,
    scale: f32,
    bytes: Vec<u8>,
    fonts: [FontRef<'static>; 4],
    cache: HashMap<(usize, GlyphId, i32, i32), Stamp>,
}

impl Canvas {
    pub fn new(width: u32, height: u32, scale: f32) -> Self {
        let fonts = [
            &include_bytes!("draw_assets/geist-500.ttf")[..],
            include_bytes!("draw_assets/geist-600.ttf"),
            include_bytes!("draw_assets/geist-700.ttf"),
            include_bytes!("draw_assets/geist-mono-600.ttf"),
        ]
        .map(|data| FontRef::try_from_slice(data).expect("Geist font"));
        let mut c = Self {
            background: None,
            fallbacks: Vec::new(),
            exclusions: Vec::new(),
            width: 0,
            height: 0,
            scale,
            bytes: Vec::new(),
            fonts,
            cache: HashMap::new(),
        };
        c.resize(width, height, scale);
        c
    }

    pub fn resize(&mut self, w: u32, h: u32, scale: f32) {
        if (self.scale - scale).abs() > 0.01 {
            self.cache.clear()
        }
        if (self.width, self.height) != (w as usize, h as usize) {
            self.background = None;
        }
        self.width = w as usize;
        self.height = h as usize;
        self.scale = scale.max(0.1);
        self.bytes.resize(self.width * self.height * 4, 255);
    }
    pub fn bgra(&self) -> &[u8] {
        &self.bytes
    }
    pub(crate) fn background(&mut self, rgb: u32, wall: Option<Wall>) {
        let Some(wall) = wall else {
            self.clear(rgb);
            return;
        };
        self.fallbacks.clear();
        self.exclusions.clear();
        if self.background.as_ref().map(|b| b.wall) != Some(wall) {
            self.background = None
        }
        self.background
            .get_or_insert_with(|| Background::new(wall, self.width, self.height))
            .copy(&mut self.bytes, self.width);
    }
    pub(crate) fn restore_header(&mut self, h: f32, rgb: u32) {
        let n = self.width * ((h * self.scale).round() as usize).min(self.height) * 4;
        let top = &mut self.bytes[..n];
        if let Some(bg) = &self.background {
            bg.copy(top, self.width)
        } else {
            top.as_chunks_mut::<4>().0.fill(color(rgb))
        }
    }
    pub fn clear(&mut self, rgb: u32) {
        self.background = None;
        self.fallbacks.clear();
        self.exclusions.clear();
        self.bytes.as_chunks_mut::<4>().0.fill(color(rgb));
    }

    pub(crate) fn fallback(
        &mut self,
        rect: [f32; 4],
        s: &str,
        size: f32,
        weight: u16,
        ink: u32,
    ) -> bool {
        if s.is_ascii()
            || !s
                .chars()
                .any(|ch| self.fonts[Self::face(weight)].glyph_id(ch).0 == 0)
        {
            return false;
        }
        self.fallbacks.push(Fallback {
            rect,
            size,
            weight,
            ink,
            text: s.encode_utf16().collect(),
            exclude_count: 0,
        });
        true
    }
    pub(crate) fn cover(&mut self, rect: [f32; 4]) {
        self.exclusions.push(rect);
        for run in &mut self.fallbacks {
            run.exclude_count = self.exclusions.len();
        }
    }
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, rgb: u32) {
        self.progress(x, y, w, h, r, 1., rgb, false)
    }

    pub fn progress(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        fraction: f32,
        rgb: u32,
        striped: bool,
    ) {
        self.shape(x, y, w, h, r, 0., fraction, rgb, striped, 1.)
    }

    pub fn outline(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, stroke: f32, rgb: u32) {
        if stroke > 0. {
            self.shape(x, y, w, h, r, stroke, 1., rgb, false, 1.);
        }
    }

    // Compute the rounded rectangle's horizontal interval at each pixel centre.
    // Large solid spans can be filled directly. Only boundary pixels need blending.
    pub(crate) fn translucent(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        rgb: u32,
        opacity: f32,
    ) {
        self.shape(x, y, w, h, r, 0., 1., rgb, false, opacity)
    }
    fn shape(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        stroke: f32,
        fraction: f32,
        rgb: u32,
        striped: bool,
        opacity: f32,
    ) {
        let [x, y, w, h, r, b] = [x, y, w, h, r, stroke].map(|v| v * self.scale);
        if w <= 0. || h <= 0. || fraction <= 0. {
            return;
        }
        let r = r.max(0.).min(w.min(h) * 0.5);
        let right = x + w * fraction.min(1.);
        let ink = color(rgb);
        let period = 12. * std::f32::consts::SQRT_2 * self.scale;
        let pixels = self.bytes.as_chunks_mut::<4>().0;
        for iy in y.floor() as usize..self.height.min((y + h).ceil() as usize) {
            let line = &mut pixels[iy * self.width..(iy + 1) * self.width];
            let v = iy as f32 + 0.5 - y;
            let edge = v.min(h - v);
            let corner = (r - edge).clamp(0., r);
            let dx = r - (r * r - corner * corner).max(0.).sqrt();
            let mut span = |left: f32, end: f32| {
                let l = left.max(0.);
                let u = end.min(right).min(line.len() as f32);
                if u <= l {
                    return;
                }
                let vertical = (edge + 0.5).min(1.) * opacity;
                if striped || vertical < 1. || u - l < 2. {
                    for (ix, pixel) in line
                        .iter_mut()
                        .enumerate()
                        .take(u.ceil() as usize)
                        .skip(l.floor() as usize)
                    {
                        let mut alpha = (u.min(ix as f32 + 1.) - l.max(ix as f32)) * vertical;
                        if striped {
                            let phase = (ix as f32 + 0.5 - x + v).rem_euclid(period);
                            alpha *=
                                (period * 0.25 + 0.5 - (phase - period * 0.25).abs()).clamp(0., 1.);
                        }
                        blend(pixel, ink, (255. * alpha) as u8);
                    }
                } else {
                    if l.fract() > 0. {
                        blend(&mut line[l as usize], ink, (255. * (1. - l.fract())) as u8)
                    }
                    line[l.ceil() as usize..u as usize].fill(ink);
                    if u.fract() > 0. {
                        blend(&mut line[u as usize], ink, (255. * u.fract()) as u8)
                    }
                }
            };
            if b > 0. && edge >= b && w > 2. * b {
                let inset = r.max(b) - ((r - b).max(0.).powi(2) - corner * corner).max(0.).sqrt();
                span(x + dx, x + inset);
                span(x + w - inset, x + w - dx);
            } else {
                span(x + dx, x + w - dx)
            }
        }
    }

    pub fn icon(&mut self, name: &str, x: f32, y: f32, size: f32, rgb: u32) {
        if let Some((n, mask)) = mask(name) {
            self.sprite(x, y, size, n, mask, color(rgb), false)
        }
    }
    pub fn logo(&mut self, x: f32, y: f32, size: f32) {
        self.logo_tinted(x, y, size, 0xc6f36d)
    }
    pub fn logo_tinted(&mut self, x: f32, y: f32, size: f32, bg: u32) {
        self.sprite(
            x,
            y,
            size,
            192,
            include_bytes!("draw_assets/mark"),
            color(bg),
            true,
        )
    }
    // The logo retains its pixel grid. Average icon coverage on a 2x2 subpixel grid.
    fn sprite(&mut self, x: f32, y: f32, size: f32, n: usize, src: &[u8], ink: Color, logo: bool) {
        let [x, y, sz] = [x, y, size].map(|v| (v * self.scale).round() as i32);
        if sz <= 0 {
            return;
        }
        let pal = include_bytes!("draw_assets/palette").as_chunks::<4>().0;
        let pixels = self.bytes.as_chunks_mut::<4>().0;
        let sample = |i: i32| (i as usize * n) / (sz as usize * 4);
        for iy in y.max(0)..(y + sz).min(self.height as i32) {
            let sy = (iy - y) * 4;
            for ix in x.max(0)..(x + sz).min(self.width as i32) {
                let sx = (ix - x) * 4;
                let pixel = &mut pixels[iy as usize * self.width + ix as usize];
                if logo {
                    let k = src[sample(sy + 2) * n + sample(sx + 2)] as usize;
                    let [r, g, b, a] = pal[k];
                    let c = if a < 255 || [r, g, b] == [198, 243, 108] {
                        ink
                    } else {
                        [b, g, r, 255]
                    };
                    blend(pixel, c, a)
                } else {
                    let (x1, x2) = (sample(sx + 1), sample(sx + 3));
                    let (y1, y2) = (sample(sy + 1) * n, sample(sy + 3) * n);
                    let a = (src[x1 + y1] as u16
                        + src[x1 + y2] as u16
                        + src[x2 + y1] as u16
                        + src[x2 + y2] as u16)
                        / 4;
                    blend(pixel, ink, a as u8)
                }
            }
        }
    }

    fn face(weight: u16) -> usize {
        match weight {
            650 => 3,
            700.. => 2,
            600.. => 1,
            _ => 0,
        }
    }
    // Match the app lockup, row and section-header tracking at the design sizes.
    fn tracking(size: f32, weight: u16) -> f32 {
        let em = match (size.round() as u32, weight) {
            (18, 500 | 700) => -0.025,
            (35, 500) => -0.02,
            (88, 600) => -0.045,
            (13, 600) => -0.005,
            (15, 600) => -0.01,
            (22, 600) => -0.03,
            _ => 0.,
        };
        em * size
    }
    pub fn measure(&self, s: &str, size: f32, weight: u16) -> f32 {
        let font = &self.fonts[Self::face(weight)];
        let mut prev = None;
        let mut total = 0.;
        for ch in s.chars() {
            let id = font.glyph_id(ch);
            if let Some(p) = prev {
                total += font.kern_unscaled(p, id)
            }
            total += font.h_advance_unscaled(id);
            prev = Some(id);
        }
        total * size / font.units_per_em().unwrap_or(1000.)
            + Self::tracking(size, weight) * s.chars().count() as f32
    }

    /// The y coordinate is the top of the CSS em box, not the baseline.
    pub fn text(&mut self, x: f32, y: f32, s: &str, size: f32, weight: u16, rgb: u32) {
        let face = Self::face(weight);
        let font = &self.fonts[face];
        let px = size * self.scale;
        let unit = px / font.units_per_em().unwrap_or(1000.);
        let tracking = Self::tracking(size, weight) * self.scale;
        let base = (y * self.scale
            + px * 0.5
            + (font.ascent_unscaled() + font.descent_unscaled()) * unit * 0.5)
            .round() as i32;
        let mut pen = x * self.scale;
        let mut prev = None;
        let color = color(rgb);
        let pixels = self.bytes.as_chunks_mut::<4>().0;
        if self.cache.len() > 2048 {
            self.cache.clear()
        }
        for ch in s.chars() {
            let id = font.glyph_id(ch);
            if let Some(p) = prev {
                pen += font.kern_unscaled(p, id) * unit
            }
            let left = pen.floor();
            let phase = ((pen - left) * 4.).round() as i32;
            let stamp = self
                .cache
                .entry((face, id, (px * 64.).round() as i32, phase))
                .or_insert_with(|| {
                    let spec = id.with_scale_and_position(
                        font.height_unscaled() * unit,
                        point(phase as f32 * 0.25, 0.),
                    );
                    let Some(outline) = font.outline_glyph(spec) else {
                        return Stamp::default();
                    };
                    let box_ = outline.px_bounds();
                    let w = box_.width() as usize;
                    let mut alpha = vec![0; w * box_.height() as usize];
                    outline.draw(|x, y, a| alpha[y as usize * w + x as usize] = (a * 255.) as u8);
                    Stamp {
                        x: box_.min.x as i32,
                        y: box_.min.y as i32,
                        width: w,
                        alpha,
                    }
                });
            let l = left as i32 + stamp.x;
            let t = base + stamp.y;
            for (iy, row) in stamp.alpha.chunks_exact(stamp.width.max(1)).enumerate() {
                let v = t + iy as i32;
                if !(0..self.height as i32).contains(&v) {
                    continue;
                }
                let first = (-l).max(0) as usize;
                let last = (self.width as i32 - l).clamp(0, row.len() as i32) as usize;
                if first >= last {
                    continue;
                }
                let start = v as usize * self.width + (l + first as i32) as usize;
                for (pixel, &a) in pixels[start..].iter_mut().zip(&row[first..last]) {
                    blend(pixel, color, a);
                }
            }
            prev = Some(id);
            pen += font.h_advance_unscaled(id) * unit + tracking;
        }
    }
}
