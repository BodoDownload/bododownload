//! Native queue and history. All coordinates and hit rectangles use device-independent pixels.
use crate::draw_queue::{Canvas, Wall};
use crate::native_view::{
    rate_label, units, Action, Kind, QueueView, ReadyOptions, ReadyView, Row, Section, SortKey,
};
type Rect = [f32; 4];

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Command {
    All,
    FullApp,
    Install(String),
    Later,
    Ready,
    PauseAll,
    ResumeAll,
    SelectAll,
    Settings,
    Add,
    More,
    Minus,
    Plus,
    Row(String, Action),
    Select(String),
    Details(String),
    Sort(SortKey),
    Filter(Kind),
    Clear,
    CancelSelected,
    PauseSelected,
    ResumeSelected,
    Deselect,
}
#[derive(Default)]
pub struct Ui {
    pub scroll: f32,
    pub dark: bool,
    pub theme: String,
    pub limit: usize,
    pub focused: bool,
    pub typed: bool,
    pub mouse: Option<(f32, f32)>,
    pub selected: Vec<String>,
    pub status: String,
    pub keyboard: Option<Command>,
    pub update: Option<(String, bool)>,
    pub dismissed: Option<String>,
    /// The drag-select box on screen while the mouse draws one.
    pub marquee: Option<Rect>,
}

impl Ui {
    pub fn offer_update(&mut self, version: Option<String>, staged: bool) {
        self.update = version
            .filter(|v| self.dismissed.as_ref() != Some(v))
            .map(|v| (v, staged));
    }
    pub fn dismiss_update(&mut self) {
        if let Some((version, _)) = self.update.take() {
            self.dismissed = Some(version);
        }
    }
}
#[derive(Debug, Clone)]
pub struct Hit {
    pub rect: Rect,
    pub command: Command,
    blocked: [Option<Rect>; 2],
}
impl Hit {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        inside(self.rect, x, y) && !self.blocked.iter().flatten().any(|b| inside(*b, x, y))
    }
}
fn inside([l, t, w, h]: Rect, x: f32, y: f32) -> bool {
    x >= l && x < l + w && y >= t && y < t + h
}
#[derive(Default)]
pub struct Layout {
    pub hits: Vec<Hit>,
    pub edit: Option<Rect>,
    pub max_scroll: f32,
}

#[derive(Clone, Copy)]
struct Palette {
    wall: Option<Wall>,
    bg: u32,
    ink: u32,
    surface: u32,
    mute: u32,
    accent: u32,
    on_accent: u32,
    danger: u32,
    danger_ink: u32,
    kinds: [u32; 8],
    dark: bool,
}
include!("draw_assets/themes.rs");
fn palette(theme: &str, dark: bool) -> Palette {
    THEMES
        .iter()
        .find(|t| t.0 == theme)
        .unwrap_or(&THEMES[usize::from(dark)])
        .1
}
#[cfg(windows)]
pub fn dark(theme: &str) -> bool {
    palette(theme, false).dark
}

pub fn input_colors(theme: &str, dark: bool) -> (u32, u32) {
    let p = palette(theme, dark);
    (p.surface, p.ink)
}
fn mix(a: u32, b: u32, percent: u32) -> u32 {
    let ch =
        |n: u32| (((a >> n & 255) * (100 - percent) + (b >> n & 255) * percent + 50) / 100) << n;
    ch(0) | ch(8) | ch(16)
}
impl Palette {
    fn soft(self) -> u32 {
        mix(self.bg, self.ink, 76)
    }
    fn chip(self) -> u32 {
        mix(self.bg, self.ink, 6)
    }
    fn border(self) -> u32 {
        mix(self.bg, self.ink, 10)
    }
    fn chrome(self) -> u32 {
        if self.dark {
            mix(self.bg, self.ink, 14)
        } else {
            self.ink
        }
    }
    fn on_chrome(self) -> u32 {
        if self.dark {
            self.ink
        } else {
            self.bg
        }
    }
    fn tile(self, k: Kind) -> (&'static str, u32) {
        let (icon, i) = match k {
            Kind::Video => ("movie", 0),
            Kind::Disk => ("disc", 1),
            Kind::Data => ("table", 2),
            Kind::Audio => ("music", 3),
            Kind::Document => ("file-text", 4),
            Kind::Archive => ("file-zip", 5),
            Kind::Image => ("photo", 6),
            Kind::Other => ("file", 7),
        };
        (icon, self.kinds[i])
    }
}

const PAUSE: &str = "player-pause-filled";
const PLAY: &str = "player-play-filled";
pub(crate) const TOP: f32 = 72.;
struct Screen<'a> {
    c: &'a mut Canvas,
    ui: &'a Ui,
    p: Palette,
    width: f32,
    height: f32,
    result: Layout,
}
impl Screen<'_> {
    fn hover(&self, b: Rect) -> bool {
        self.ui.mouse.is_some_and(|(x, y)| inside(b, x, y))
    }
    fn bind(&mut self, rect: Rect, command: Command) {
        let [x, y, w, h] = rect;
        if self.ui.keyboard.as_ref() == Some(&command) {
            self.c.outline(
                x - 2.,
                y - 2.,
                w + 4.,
                h + 4.,
                (h * 0.5 + 2.).min(22.),
                2.,
                self.p.ink,
            );
        }
        self.result.hits.push(Hit {
            rect,
            command,
            blocked: [None, None],
        })
    }
    fn button(&mut self, rect: Rect, name: &str, sz: f32, pair: (u32, u32), cmd: Command) {
        let [x, y, w, h] = rect;
        let (bg, ink) = pair;
        if bg != u32::MAX || self.hover(rect) {
            let color = if bg == u32::MAX {
                self.p.chip()
            } else if self.hover(rect) {
                mix(bg, ink, 12)
            } else {
                bg
            };
            self.c.rect(x, y, w, h, h / 2., color);
        }
        self.c
            .icon(name, x + (w - sz) * 0.5, y + (h - sz) * 0.5, sz, ink);
        self.bind(rect, cmd);
    }
    fn fitted(&mut self, rect: Rect, s: &str, size: f32, weight: u16, ink: u32) {
        let [x, y, width, h] = rect;
        if width < 8. || s.is_empty() {
            return;
        }
        if self.c.fallback(rect, s, size, weight, ink) {
            return;
        }
        let top = y + (h - size) * 0.5;
        if self.c.measure(s, size, weight) <= width {
            self.c.text(x, top, s, size, weight, ink);
            return;
        }
        let mut lo = 0;
        let mut hi = s.len();
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            let mut cut = mid;
            while !s.is_char_boundary(cut) {
                cut -= 1
            }
            if self.c.measure(&s[..cut], size, weight) + size <= width {
                lo = mid
            } else {
                hi = mid - 1
            }
        }
        while !s.is_char_boundary(lo) {
            lo -= 1
        }
        self.c
            .text(x, top, &format!("{}…", &s[..lo]), size, weight, ink)
    }
    fn centered(&mut self, [x, y, w, h]: Rect, s: &str, sz: f32, weight: u16, ink: u32) {
        let tw = self.c.measure(s, sz, weight);
        self.c
            .text(x + (w - tw) * 0.5, y + (h - sz) * 0.5, s, sz, weight, ink);
    }
    fn nav(&mut self, q: &QueueView, history: bool) {
        use Command::*;
        let p = self.p;
        self.c.restore_header(TOP, p.bg);
        let left = if self.width < 450. { 12. } else { 24. };
        let tab = (52. + self.c.measure(&q.count.to_string(), 14., 650)).max(61.);
        self.c.rect(left, 14., tab * 2. + 8., 44., 22., p.chip());
        for (i, icon, count, cmd) in [
            (0, "list", q.count, All),
            (1, "check", q.completed_count, Ready),
        ] {
            let x = left + 4. + i as f32 * tab;
            let b = [x, 18., tab, 36.];
            let on = (i == 1) == history;
            let color = if on { p.on_chrome() } else { p.soft() };
            if on || self.hover(b) {
                self.c.rect(
                    x,
                    18.,
                    tab,
                    36.,
                    18.,
                    if on { p.chrome() } else { p.border() },
                )
            }
            let n = count.to_string();
            let start = x + (tab - self.c.measure(&n, 14., 650) - 25.) * 0.5;
            self.c.icon(icon, start, 27.5, 17., color);
            self.c.text(start + 25., 29., &n, 14., 650, color);
            self.bind(b, cmd)
        }
        let mut right = self.width - left - 36.;
        let actions = [
            Some(("adjustments-horizontal", Settings)),
            (!history
                && q.sections
                    .iter()
                    .any(|g| g.section != Section::RecentlyDone))
            .then_some(("list-check", SelectAll)),
            if history {
                None
            } else if q.can_pause_all {
                Some((PAUSE, PauseAll))
            } else if q.can_resume_all {
                Some((PLAY, ResumeAll))
            } else {
                None
            },
        ];
        for (icon, cmd) in actions.into_iter().flatten() {
            if right < left + 2. * tab + 12. {
                break;
            }
            self.button([right, 18., 36., 36.], icon, 18., (p.chip(), p.ink), cmd);
            right -= 46.;
        }
        if let Some((version, staged)) = &self.ui.update {
            let verb = if *staged { "Restart" } else { "Update" };
            let label = format!("{verb} · {version}");
            let available = right + 36. - (left + 2. * tab + 18.);
            let text = if self.c.measure(&label, 13., 600) + 64. <= available {
                label.as_str()
            } else {
                verb
            };
            let w = self.c.measure(text, 13., 600) + 28.;
            let x = right + 36. - w - 38.;
            if available >= w + 38. {
                let rect = [x, 18., w, 36.];
                self.c.rect(x, 18., w, 36., 18., p.accent);
                self.centered(rect, text, 13., 600, p.on_accent);
                self.bind(rect, Install(version.clone()));
                self.button(
                    [x + w + 4., 19., 34., 34.],
                    "x",
                    16.,
                    (p.chip(), p.ink),
                    Later,
                );
            } else if available >= 36. {
                self.button(
                    [right, 18., 36., 36.],
                    if *staged { "refresh" } else { "arrow-down" },
                    18.,
                    (p.accent, p.on_accent),
                    Install(version.clone()),
                );
            }
        }
    }
    fn hero(&mut self, x: f32, y: f32, w: f32, q: &QueueView) -> f32 {
        let p = self.p;
        let small = w < 510.;
        let mark = if small { 72. } else { 96. };
        let tx = x + mark + if small { 14. } else { 20. };
        let name = if small { 14. } else { 18. };
        let top = y + mark;
        if y + mark >= TOP && y < self.height {
            self.c.logo(x, y, mark);
            self.bind([x, y, mark, mark], Command::FullApp);
            self.c
                .text(tx - 1., y - 0.14 * name, "Bodo", name, 700, p.ink);
            self.c.text(
                tx - 1. + self.c.measure("Bodo", name, 700),
                y - 0.14 * name,
                "Download",
                name,
                500,
                mix(p.bg, p.ink, 55),
            );
            let number = &q.hero.value;
            let sz = if small { 64. } else { 88. };
            let width =
                self.c.measure(number, sz, 600) + self.c.measure(q.hero.unit, sz * 0.4, 500);
            let font = sz * ((x + w - tx - 9.) / width.max(1.)).clamp(0.1, 1.);
            self.c.text(
                tx - font * 0.052,
                top - font * 0.855,
                number,
                font,
                600,
                p.ink,
            );
            if !q.hero.unit.is_empty() {
                self.c.text(
                    tx + self.c.measure(number, font, 600) + font * 0.055,
                    top - font * 0.342,
                    q.hero.unit,
                    font * 0.4,
                    500,
                    p.soft(),
                )
            }
        }
        let mut pos = if small { x } else { tx };
        let mut next = top;
        for (icon, label) in [
            ("clock", q.hero.clock.clone()),
            (
                "gauge",
                if q.totals.speed > 0 {
                    rate_label(q.totals.speed)
                } else {
                    String::new()
                },
            ),
            (
                "arrow-down",
                if q.totals.left > 0 {
                    units(q.totals.left)
                } else {
                    String::new()
                },
            ),
        ] {
            if label.is_empty() {
                continue;
            }
            if next == top {
                next += 40.
            }
            let tw = self.c.measure(&label, 14., 500);
            if pos + 22. + tw > x + w {
                pos = x;
                next += 24.
            }
            self.c.icon(icon, pos, next - 20., 16., p.soft());
            self.c
                .text(pos + 22., next - 19., &label, 14., 500, p.soft());
            pos += tw + 46.;
        }
        next + 28.
    }
    // A translucent pane over the stationary gradient has no detail to blur.
    // Use the same opaque surface as the native edit while Windows paints text.
    fn panel(&mut self, [x, y, w, h]: Rect, r: f32, back: u32, editing: bool) {
        let p = self.p;
        let stroke = if editing && self.ui.focused { 2. } else { 1. };
        let border = if stroke == 2. { p.ink } else { p.border() };
        if let Some(glass) = p
            .wall
            .filter(|_| !editing || (!self.ui.typed && !self.ui.focused))
        {
            self.c
                .translucent(x, y, w, h, r, glass.pane, glass.opacity as f32 / 100.);
            if back != p.surface {
                self.c.translucent(x, y, w, h, r, p.danger, 0.14);
            }
            self.c.outline(
                x - 1.,
                y - 1.,
                w + 2.,
                h + 2.,
                r + 1.,
                1.,
                mix(p.surface, p.ink, 10),
            );
        } else {
            self.c.rect(
                x - stroke,
                y - stroke,
                w + stroke * 2.,
                h + stroke * 2.,
                r + stroke,
                border,
            );
            self.c.rect(x, y, w, h, r, back);
        }
    }
    fn field(&mut self, x: f32, y: f32, w: f32, search: bool) {
        let p = self.p;
        let h = if search { 40. } else { 56. };
        let mid = y + h * 0.5;
        self.panel([x, y, w, h], h * 0.5, p.surface, true);
        let left = if search { 38. } else { 48. };
        self.c.icon(
            if search { "search" } else { "link" },
            x + left - 30.,
            mid - 9.,
            18.,
            p.mute,
        );
        let right = if search {
            if self.ui.typed {
                40.
            } else {
                14.
            }
        } else {
            110.
        };
        if !self.ui.typed && !self.ui.focused {
            self.fitted(
                [x + left, mid - 12., w - left - right, 24.],
                if search {
                    "Search files"
                } else {
                    "Paste a link"
                },
                15.,
                500,
                p.mute,
            );
        }
        if mid - 12. >= TOP && mid + 12. <= self.height {
            self.result.edit = Some([x + left, mid - 12., (w - left - right).max(1.), 24.]);
        }
        if search {
            if self.ui.typed {
                self.button(
                    [x + w - 36., mid - 16., 32., 32.],
                    "x",
                    16.,
                    (p.surface, p.mute),
                    Command::Clear,
                )
            }
        } else {
            self.button(
                [x + w - 98., mid - 18., 36., 36.],
                "dots",
                18.,
                (p.surface, p.ink),
                Command::More,
            );
            let pair = if self.ui.typed {
                (p.accent, p.on_accent)
            } else {
                (mix(p.surface, p.accent, 45), mix(p.surface, p.ink, 45))
            };
            self.button(
                [x + w - 50., mid - 22., 44., 44.],
                "arrow-down",
                20.,
                pair,
                Command::Add,
            );
        }
    }
    fn stepper(&mut self, x: f32, y: f32) {
        let p = self.p;
        self.c.rect(x, y, 161., 36., 18., p.chip());
        self.c
            .text(x + 12., y + 11.75, "At once", 12.5, 500, p.soft());
        self.button(
            [x + 60., y, 36., 36.],
            "minus",
            16.,
            (p.chip(), p.ink),
            Command::Minus,
        );
        let n = if self.ui.limit == 0 { 3 } else { self.ui.limit };
        self.centered([x + 96., y, 30., 36.], &n.to_string(), 16., 600, p.ink);
        self.button(
            [x + 126., y, 36., 36.],
            "plus",
            16.,
            (p.chip(), p.ink),
            Command::Plus,
        );
    }
    fn card(&mut self, x: f32, y: f32, w: f32, row: &Row, section: Section) {
        let p = self.p;
        let active = section == Section::Downloading;
        let failed = section == Section::NeedsYou;
        let selectable = section != Section::RecentlyDone;
        let selected = selectable && self.ui.selected.contains(&row.id);
        let small = w < 500.;
        let (icon, fill) = p.tile(row.kind);
        let back = if failed {
            mix(p.surface, p.danger, 14)
        } else {
            p.surface
        };
        let padx = if small { 12. } else { 18. };
        let tile = if small { 40. } else { 44. };
        let tile_x = x + padx;
        let tx = tile_x + tile + if small { 12. } else { 16. };
        let center = y + 36.;
        let mut end = x + w - if small { 10. } else { 14. };
        let pct = row.percent.unwrap_or(0) as f32 / 100.;
        self.panel([x, y, w, 72.], 20., back, false);
        if row.fill && pct > 0. {
            self.c.progress(
                x,
                y,
                w,
                72.,
                20.,
                pct,
                if row.striped {
                    mix(back, fill, 60)
                } else {
                    fill
                },
                row.striped,
            )
        }
        if selected {
            self.c.outline(x - 1., y - 1., w + 2., 74., 21., 2., p.ink)
        }
        let bounds = [x, y, w, 72.];
        self.bind(
            bounds,
            if !selectable || self.ui.selected.is_empty() {
                Command::Details(row.id.clone())
            } else {
                Command::Select(row.id.clone())
            },
        );
        let over = selectable && (!self.ui.selected.is_empty() || self.hover(bounds)) && !selected;
        let tile_color = if selected {
            p.chrome()
        } else if row.fill {
            mix(
                if w * pct > padx + tile * 0.5 {
                    fill
                } else {
                    back
                },
                p.surface,
                62,
            )
        } else {
            fill
        };
        let tile_y = center - tile / 2.;
        if row.fill && !selected {
            self.c
                .translucent(tile_x, tile_y, tile, tile, 12., p.surface, 0.62)
        } else {
            self.c.rect(tile_x, tile_y, tile, tile, 12., tile_color);
        }
        self.c.outline(
            tile_x,
            tile_y,
            tile,
            tile,
            12.,
            1.,
            mix(tile_color, p.ink, 10),
        );
        self.c.icon(
            if selected {
                "check"
            } else if over {
                "circle-check"
            } else {
                icon
            },
            tile_x + tile * 0.5 - 11.,
            center - 11.,
            22.,
            if selected { p.on_chrome() } else { p.ink },
        );
        if selectable {
            self.bind(
                [tile_x, tile_y, tile, tile],
                Command::Select(row.id.clone()),
            );
        }
        if let Some(a) = row.action {
            let (symbol, size) = match a {
                Action::Pause => (PAUSE, 36.),
                Action::Resume => (PLAY, 44.),
                Action::Retry => ("refresh", 44.),
                Action::FreshLink => ("link", 44.),
                Action::Reveal => ("folder", 36.),
            };
            let colors = if size == 44. {
                (p.chrome(), p.on_chrome())
            } else {
                (u32::MAX, p.ink)
            };
            self.button(
                [end - size, center - size / 2., size, size],
                symbol,
                if size == 44. { 20. } else { 18. },
                colors,
                Command::Row(row.id.clone(), a),
            );
            end -= size + if small { 10. } else { 16. };
        }
        if let Some(percent) = row.percent.filter(|_| active) {
            let n = format!("{percent}%");
            end -= self.c.measure(&n, 22., 600);
            self.c.text(end, center - 11., &n, 22., 600, p.ink);
            end -= 12.;
        }
        self.fitted([tx, y + 11., end - tx, 31.], &row.name, 15., 600, p.ink);
        let mut pos = tx;
        if failed {
            self.c.icon("alert-circle", pos, y + 40., 14., p.danger_ink);
            pos += 18.
        }
        let weight = if failed { 600 } else { 500 };
        let color = if failed { p.danger_ink } else { p.soft() };
        let meta = if small && !row.speed.is_empty() {
            ""
        } else {
            row.meta.as_str()
        };
        if !meta.is_empty() {
            self.fitted([pos, y + 37., end - pos, 20.], meta, 12.5, weight, color);
            pos += self.c.measure(meta, 12.5, weight) + 12.;
        }
        for (mark, s) in [("gauge", &row.speed), ("clock", &row.eta)] {
            if s.is_empty() || pos + 26. > end {
                continue;
            }
            self.c.icon(mark, pos, y + 40., 14., p.soft());
            self.fitted(
                [pos + 18., y + 37., end - pos - 18., 20.],
                s,
                12.5,
                500,
                p.soft(),
            );
            pos += self.c.measure(s, 12.5, 500) + 30.;
        }
    }
    fn queue(&mut self, q: &QueueView) -> f32 {
        use Section::*;
        let p = self.p;
        let w = (self.width - if self.width < 550. { 24. } else { 48. }).clamp(0., 832.);
        let x = (self.width - w) / 2.;
        let mut y = self.hero(x, 90. - self.ui.scroll, w, q);
        self.field(x, y, w, false);
        y += 84.;
        if q.count == 0 {
            self.c
                .icon("octopus", self.width / 2. - 32., y + 56., 64., p.soft());
            self.centered([x, y + 130., w, 26.], "Nothing here yet.", 22., 600, p.ink);
            self.centered(
                [x, y + 166., w, 22.],
                "Paste a link above and it shows up here.",
                15.,
                500,
                p.soft(),
            );
            y += 188.;
        }
        for group in &q.sections {
            let is_active = group.section == Downloading;
            let h = if is_active { 36. } else { 28. };
            let mid = y + h / 2.;
            let icon = match group.section {
                Downloading => "arrow-down",
                NeedsYou => "alert-circle",
                Paused => PAUSE,
                UpNext => "stack-2",
                RecentlyDone => "check",
            };
            if mid >= TOP - 14. && mid <= self.height + 14. {
                let name = group.section.label();
                self.c.icon(icon, x + 5., mid - 8., 16., p.soft());
                self.c.text(x + 29., mid - 6.5, name, 13., 600, p.soft());
                self.c.text(
                    x + 36. + self.c.measure(name, 13., 600),
                    mid - 6.5,
                    &group.count.to_string(),
                    13.,
                    600,
                    p.mute,
                );
                if is_active && w >= 317. {
                    self.stepper(x + w - 161., y);
                }
                if group.section == RecentlyDone && q.show_all {
                    self.c
                        .text(x + w - 74., mid - 6.5, "Show all", 13., 600, p.soft());
                    self.c
                        .icon("chevron-right", x + w - 18., mid - 8., 16., p.ink);
                    self.bind([x + w - 82., y, 82., h], Command::Ready);
                }
            }
            y += h + 10.;
            for row in &group.rows {
                if y + 73. >= TOP && y < self.height + 1. {
                    self.card(x, y, w, row, group.section)
                }
                y += 80.;
            }
            y += 20.;
        }
        y - 28.
    }
    fn history(&mut self, view: &ReadyView, opts: &ReadyOptions) -> f32 {
        use SortKey::*;
        let p = self.p;
        let w = (self.width - 48.).clamp(0., 1132.);
        let x = (self.width - w) / 2.;
        let mut y = 82. - self.ui.scroll;
        self.c.text(x, y, "Ready", 40., 600, p.ink);
        let count = view.count;
        let noun = if count == 1 { "file" } else { "files" };
        self.c.text(
            x,
            y + 48.,
            &format!("{count} {noun} · {}", units(view.total)),
            14.,
            500,
            p.soft(),
        );
        if w >= 490. {
            self.field(x + w - 240., y + 24., 240., true);
            y += 90.
        } else {
            self.field(x, y + 78., w, true);
            y += 140.
        }
        if view.kinds.len() > 1 {
            let mut pos = x;
            for item in std::iter::once(None).chain(view.kinds.iter().map(Some)) {
                let (txt, on, cmd) = if let Some((kind, n)) = item {
                    (
                        n.to_string(),
                        opts.kinds.contains(kind),
                        Command::Filter(*kind),
                    )
                } else {
                    (
                        format!("All {count}"),
                        opts.kinds.is_empty(),
                        Command::Clear,
                    )
                };
                let width = self.c.measure(&txt, 13., 600) + if item.is_some() { 50. } else { 24. };
                if pos + width > x + w {
                    y += 42.;
                    pos = x
                }
                let b = [pos, y, width, 34.];
                let ink = if on { p.on_chrome() } else { p.ink };
                self.c.rect(
                    pos,
                    y,
                    width,
                    34.,
                    17.,
                    if on {
                        p.chrome()
                    } else if self.hover(b) {
                        p.border()
                    } else {
                        p.chip()
                    },
                );
                if let Some((kind, _)) = item {
                    let (icon, col) = p.tile(*kind);
                    self.c.rect(pos + 10., y + 7., 20., 20., 6., col);
                    self.c.icon(icon, pos + 13.5, y + 10.5, 13., p.ink);
                }
                self.c.text(
                    pos + if item.is_some() { 38. } else { 12. },
                    y + 10.5,
                    &txt,
                    13.,
                    600,
                    ink,
                );
                self.bind(b, cmd);
                pos += width + 8.;
            }
            y += 60.;
        }
        let compact = self.width < 840.;
        let mut cols = Vec::new();
        let right = x + w - 14.;
        let mut end = right - if compact { 56. } else { 100. };
        for (key, title, width, show) in [
            (Finished, "Finished", 130., !compact),
            (From, "From", 170., w > 960.),
            (Size, "Size", if compact { 72. } else { 90. }, true),
            (Kind, "Kind", 110., w > 780.),
        ] {
            if show {
                end -= width + 12.;
                cols.push((key, title, end, width));
            }
        }
        cols.push((Name, "Name", x + 18., end - x - 30.));
        let table_h = 44. + 64. * view.rows.len().max(1) as f32;
        self.panel([x, y, w, table_h], 20., p.surface, false);
        for &(key, name, pos, width) in &cols {
            let on = key == opts.sort;
            self.c.text(
                pos,
                y + 16.,
                name,
                12.,
                600,
                if on { p.ink } else { p.mute },
            );
            if on {
                self.c.icon(
                    if opts.ascending {
                        "arrow-up-right"
                    } else {
                        "arrow-down"
                    },
                    pos + self.c.measure(name, 12., 600) + 4.,
                    y + 15.,
                    14.,
                    p.ink,
                )
            }
            self.bind([pos, y, width, 44.], Command::Sort(key));
        }
        y += 44.;
        if view.rows.is_empty() {
            self.centered(
                [x, y, w, 64.],
                if count == 0 {
                    "No finished files yet."
                } else {
                    "No matching files."
                },
                14.,
                500,
                p.mute,
            );
            y += 64.;
        }
        for row in &view.rows {
            if y + 64. >= TOP && y < self.height {
                let b = [x, y, w, 64.];
                if self.hover(b) {
                    self.c
                        .rect(x + 2., y, w - 4., 62., 10., mix(p.surface, p.ink, 5));
                }
                self.c.rect(x, y, w, 1., 0., p.border());
                self.bind(b, Command::Details(row.id.clone()));
                let (icon, color) = p.tile(row.kind);
                self.c.rect(x + 18., y + 13., 38., 38., 10., color);
                self.c.icon(icon, x + 26., y + 21., 22., p.ink);
                self.fitted(
                    [x + 70., y + 12., end - x - 82., 20.],
                    &row.name,
                    14.5,
                    600,
                    p.ink,
                );
                self.fitted(
                    [x + 70., y + 34., end - x - 82., 18.],
                    if compact { &row.host } else { &row.directory },
                    12.,
                    500,
                    p.mute,
                );
                for &(key, _, pos, width) in &cols {
                    let text = match key {
                        Kind => row.kind.label(),
                        Size => &row.size,
                        From => &row.host,
                        Finished => &row.finished,
                        Name => continue,
                    };
                    self.fitted([pos, y, width, 64.], text, 13.5, 500, p.soft());
                }
                self.button(
                    [right - 36., y + 14., 36., 36.],
                    "folder",
                    18.,
                    (p.chip(), p.ink),
                    Command::Row(row.id.clone(), Action::Reveal),
                );
                if !compact {
                    self.button(
                        [right - 78., y + 14., 36., 36.],
                        "dots",
                        18.,
                        (p.chip(), p.ink),
                        Command::Details(row.id.clone()),
                    );
                }
            }
            y += 64.;
        }
        y
    }
    fn overlay(&mut self, history: bool) {
        let p = self.p;
        let count = if history { 0 } else { self.ui.selected.len() };
        if count > 0 {
            let w = (self.width - 24.).min(334.);
            let x = (self.width - w) * 0.5;
            let y = self.height - 76.;
            for hit in &mut self.result.hits {
                hit.blocked[0] = Some([x, y, w, 58.]);
            }
            self.c.cover([x, y, w, 58.]);
            self.c.rect(x, y, w, 58., 29., p.chrome());
            self.fitted(
                [x + 20., y, w - 200., 58.],
                &format!("{count} selected"),
                14.,
                600,
                p.on_chrome(),
            );
            for (i, (icon, cmd)) in [
                (PAUSE, Command::PauseSelected),
                (PLAY, Command::ResumeSelected),
                ("trash", Command::CancelSelected),
                ("x", Command::Deselect),
            ]
            .into_iter()
            .enumerate()
            {
                self.button(
                    [x + w - 178. + i as f32 * 42., y + 10., 38., 38.],
                    icon,
                    18.,
                    (p.chrome(), p.on_chrome()),
                    cmd,
                );
            }
        }
        let msg = &self.ui.status;
        if !msg.is_empty() {
            let w = (self.width - 40.).min(self.c.measure(msg, 14., 500) + 42.);
            let x = (self.width - w) * 0.5;
            let y = self.height - if count > 0 { 132. } else { 68. };
            for hit in &mut self.result.hits {
                hit.blocked[1] = Some([x, y, w, 44.]);
            }
            self.c.cover([x, y, w, 44.]);
            self.c.rect(x, y, w, 44., 22., p.chrome());
            self.fitted([x + 20., y, w - 40., 44.], msg, 14., 500, p.on_chrome());
        }
    }
}
pub fn draw(
    c: &mut Canvas,
    width: f32,
    height: f32,
    queue: &QueueView,
    ready: Option<(&ReadyView, &ReadyOptions)>,
    ui: &Ui,
) -> Layout {
    let p = palette(&ui.theme, ui.dark);
    c.background(p.bg, p.wall);
    let mut screen = Screen {
        c,
        ui,
        p,
        width,
        height,
        result: Layout::default(),
    };
    let bottom = match ready {
        Some((view, opts)) => screen.history(view, opts),
        None => screen.queue(queue),
    };
    let max = (bottom + ui.scroll + 140. - height).max(0.);
    screen.result.max_scroll = max;
    screen.result.hits.retain_mut(|hit| {
        let [_, y, _, h] = hit.rect;
        hit.rect[1] = y.max(TOP);
        hit.rect[3] = (y + h).min(height) - hit.rect[1];
        hit.rect[3] > 0.
    });
    if let Some([x, y, w, h]) = ui.marquee {
        // Under the top bar, over the rows, like a file manager's selection box.
        let (top, bottom) = (y.max(TOP), (y + h).min(height));
        if w > 0. && bottom > top {
            screen
                .c
                .translucent(x, top, w, bottom - top, 6., p.accent, 0.14);
            screen.c.outline(x, top, w, bottom - top, 6., 1., p.accent);
        }
    }
    screen.nav(queue, ready.is_some());
    if max > 0. {
        let area = (height - TOP - 8.).max(0.);
        let thumb = (area * area / (area + max)).clamp(28., area.max(28.));
        let pos = TOP + 4. + (area - thumb) * (ui.scroll / max).clamp(0., 1.);
        if ui.scroll > 0. || ui.mouse.is_some_and(|(x, _)| x > width - 18.) {
            screen
                .c
                .rect(width - 8., pos, 4., thumb, 2., mix(p.bg, p.mute, 44));
        }
    }
    screen.overlay(ready.is_some());
    screen.result
}

/// Each selectable row on screen and its box in list coordinates (screen y plus `scroll`). A row
/// binds its whole body to Details or Select, so those hits outline it. Only rows with a select
/// box count: finished and history rows can't be selected by clicking, so a box skips them too.
pub(crate) fn row_rects(layout: &Layout, scroll: f32) -> Vec<(String, Rect)> {
    let selectable: Vec<&String> = layout
        .hits
        .iter()
        .filter_map(|hit| match &hit.command {
            Command::Select(id) => Some(id),
            _ => None,
        })
        .collect();
    let mut rows: Vec<(String, Rect)> = Vec::new();
    for hit in &layout.hits {
        let (Command::Details(id) | Command::Select(id)) = &hit.command else {
            continue;
        };
        if !selectable.contains(&id) {
            continue;
        }
        let [x, y, w, h] = hit.rect;
        let rect = [x, y + scroll, w, h];
        match rows.iter_mut().find(|(other, _)| other == id) {
            Some((_, seen)) => *seen = union(*seen, rect),
            None => rows.push((id.clone(), rect)),
        }
    }
    rows
}

/// Merges what a drag has seen so far with the rows on screen now, so rows that scrolled away
/// while the box grew stay in it.
pub(crate) fn remember_rows(seen: &mut Vec<(String, Rect)>, now: Vec<(String, Rect)>) {
    for (id, rect) in now {
        match seen.iter_mut().find(|(other, _)| *other == id) {
            Some((_, old)) => *old = union(*old, rect),
            None => seen.push((id, rect)),
        }
    }
}

/// The ids of the rows that the drag box touches, in list order.
pub(crate) fn marquee_hits(rows: &[(String, Rect)], [bx, by, bw, bh]: Rect) -> Vec<String> {
    let mut hit: Vec<&(String, Rect)> = rows
        .iter()
        .filter(|(_, [x, y, w, h])| *x < bx + bw && x + w > bx && *y < by + bh && y + h > by)
        .collect();
    hit.sort_by(|a, b| a.1[1].total_cmp(&b.1[1]));
    hit.into_iter().map(|(id, _)| id.clone()).collect()
}

fn union([ax, ay, aw, ah]: Rect, [bx, by, bw, bh]: Rect) -> Rect {
    let (left, top) = (ax.min(bx), ay.min(by));
    [
        left,
        top,
        (ax + aw).max(bx + bw) - left,
        (ay + ah).max(by + bh) - top,
    ]
}
