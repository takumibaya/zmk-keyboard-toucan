//! The touchpad figure of the gesture screen: what the fingers do, the action name plates, and the
//! mouse shortcuts (plate, then corner, then edge).

use super::palette::{col, pal};
use super::widgets::stroke_open;
use crate::ext_model::{GDir, GItem};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::cell::Cell;
use std::f32::consts::{PI, TAU};
use std::rc::Rc;

/// The height of the pad for a given width (the pad is 43 × 40).
pub fn pad_height(width: f32) -> f32 {
    width * 40.0 / 43.0
}

const PLATE_H: f32 = 28.0;
/// Corner radius of the square pad, as a share of its width.
const RADIUS: f32 = 0.06;
/// A plate is at most this share of the figure's width.
const PLATE_MAX: f32 = 0.36;

/// One action name plate on the figure.
pub struct Plate {
    pub dir: GDir,
    pub text: SharedString,
    pub draft: bool,
    pub selected: bool,
}

pub struct PadFigure {
    pub item: GItem,
    pub width: f32,
    /// The first Toucan's pad is round.
    pub round: bool,
    /// ThreeFingerMove set to drag instead of swipe.
    pub drag: bool,
    pub plates: Vec<Plate>,
    /// Corner zone as a share of the width, when a corner gesture is on.
    pub corner: Option<f32>,
    /// Edge band as a share of the width, when an edge gesture is on.
    pub edge: Option<f32>,
    /// How much wider these zones are on the right side, as a share of the width.
    pub right: f32,
    /// The direction whose arrow is drawn in the accent colour.
    pub selected: Option<GDir>,
}

/// What a click on the figure means.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PadHit {
    Plate(GDir),
    Corner,
    Edge(GDir),
}

/// Where a direction's plate sits, as a share of the pad's width and height.
pub fn plate_anchor(dir: GDir) -> (f32, f32) {
    match dir {
        GDir::Up => (0.50, 0.12),
        GDir::Down => (0.50, 0.89),
        // Above the sideways arrows and fingers, so that neither is covered.
        GDir::Left => (0.19, 0.30),
        GDir::Right => (0.81, 0.30),
        GDir::Spread => (0.25, 0.15),
        GDir::Pinch => (0.75, 0.85),
        GDir::CounterClockwise => (0.20, 0.15),
        GDir::Clockwise => (0.80, 0.15),
        GDir::TopLeft => (0.20, 0.08),
        GDir::TopRight => (0.80, 0.08),
        GDir::BottomLeft => (0.20, 0.92),
        GDir::BottomRight => (0.80, 0.92),
        GDir::EdgeTopLeft => (0.28, 0.18),
        GDir::EdgeTopRight => (0.72, 0.18),
        GDir::EdgeBottomLeft => (0.28, 0.82),
        GDir::EdgeBottomRight => (0.72, 0.82),
        GDir::EdgeLeftUp => (0.22, 0.36),
        GDir::EdgeLeftDown => (0.22, 0.64),
        GDir::EdgeRightUp => (0.78, 0.36),
        GDir::EdgeRightDown => (0.78, 0.64),
    }
}

/// The text size of a plate and the box it takes (pixels from the pad's top-left corner).
fn plate_rect(plate: &Plate, width: f32) -> (f32, f32, f32, f32) {
    let (fx, fy) = plate_anchor(plate.dir);
    let w = (crate::model::tile_text_width_pub(&plate.text, 12.0) + 18.0).min(width * PLATE_MAX);
    // Plates of the side edges stay inside the vertical arrows.
    let (lowest, highest) = match plate.dir {
        GDir::EdgeLeftUp | GDir::EdgeLeftDown => (0.12 * width, width - w),
        GDir::EdgeRightUp | GDir::EdgeRightDown => (0.0, 0.88 * width - w),
        _ => (0.0, width - w),
    };
    let left = (fx * width - w / 2.0).clamp(lowest, highest);
    (left, fy * pad_height(width) - PLATE_H / 2.0, w, PLATE_H)
}

/// The edge direction under a point of the edge band: which side, and which half of it.
fn edge_dir(x: f32, y: f32, w: f32, h: f32, band: f32, right: f32) -> Option<GDir> {
    let near = [(y, 0), (h - y, 1), (x, 2), ((w - x - right).max(0.0), 3)];
    let (distance, side) = near.into_iter().min_by(|a, b| a.0.total_cmp(&b.0))?;
    if distance > band || distance < 0.0 {
        return None;
    }
    Some(match side {
        0 if x < w / 2.0 => GDir::EdgeTopLeft,
        0 => GDir::EdgeTopRight,
        1 if x < w / 2.0 => GDir::EdgeBottomLeft,
        1 => GDir::EdgeBottomRight,
        2 if y < h / 2.0 => GDir::EdgeLeftUp,
        2 => GDir::EdgeLeftDown,
        _ if y < h / 2.0 => GDir::EdgeRightUp,
        _ => GDir::EdgeRightDown,
    })
}

/// Plates first, then the corners, then the edges. `x` / `y` are pixels from the pad's top-left corner.
pub fn pad_hit(x: f32, y: f32, width: f32, plates: &[(GDir, (f32, f32, f32, f32))], corner: Option<f32>, edge: Option<f32>, right: f32) -> Option<PadHit> {
    let height = pad_height(width);
    if let Some(&(dir, _)) = plates.iter().find(|(_, (l, t, w, h))| x >= *l && x <= l + w && y >= *t && y <= t + h) {
        return Some(PadHit::Plate(dir));
    }
    if x < 0.0 || y < 0.0 || x > width || y > height {
        return None;
    }
    if let Some(corner) = corner.map(|c| c * width)
        && x.min(width - x - right * width) <= corner
        && y.min(height - y) <= corner
    {
        return Some(PadHit::Corner);
    }
    edge_dir(x, y, width, height, edge? * width, right * width).map(PadHit::Edge)
}

/// Painting in pad coordinates.
struct Brush<'a> {
    window: &'a mut Window,
    origin: Point<Pixels>,
    w: f32,
    h: f32,
}

impl Brush<'_> {
    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        point(self.origin.x + px(x), self.origin.y + px(y))
    }

    fn line(&mut self, pts: &[(f32, f32)], width: f32, color: Hsla) {
        let pts: Vec<_> = pts.iter().map(|&(x, y)| self.at(x, y)).collect();
        stroke_open(self.window, &pts, width, color, false);
    }

    fn arc(&mut self, cx: f32, cy: f32, r: f32, from: f32, to: f32, width: f32, color: Hsla) -> (f32, f32) {
        let pts: Vec<(f32, f32)> = (0..=32)
            .map(|i| {
                let a = from + (to - from) * i as f32 / 32.0;
                (cx + r * a.cos(), cy + r * a.sin())
            })
            .collect();
        self.line(&pts, width, color);
        pts[32]
    }

    fn head(&mut self, tip: (f32, f32), angle: f32, color: Hsla) {
        let wing = |d: f32| (tip.0 - 8.0 * (angle + d).cos(), tip.1 - 8.0 * (angle + d).sin());
        let (a, b) = (wing(0.6), wing(-0.6));
        self.line(&[a, tip, b], 3.0, color);
    }

    fn arrow(&mut self, from: (f32, f32), to: (f32, f32), color: Hsla) {
        self.line(&[from, to], 3.0, color);
        self.head(to, (to.1 - from.1).atan2(to.0 - from.0), color);
    }

    fn double_arrow(&mut self, from: (f32, f32), to: (f32, f32), color: Hsla) {
        self.arrow(from, to, color);
        self.head(from, (from.1 - to.1).atan2(from.0 - to.0), color);
    }

    fn disc(&mut self, x: f32, y: f32, r: f32, fill: Hsla) {
        let center = self.at(x, y);
        let bounds = Bounds::new(point(center.x - px(r), center.y - px(r)), size(px(2.0 * r), px(2.0 * r)));
        self.window.paint_quad(quad(bounds, px(r), fill, px(0.), fill, BorderStyle::default()));
    }

    /// A finger at a share of the pad; `held` is the one that stays down.
    fn finger(&mut self, fx: f32, fy: f32, held: bool) -> (f32, f32) {
        let (x, y, r) = (fx * self.w, fy * self.h, 0.065 * self.w);
        let accent = col(pal().accent);
        self.disc(x, y, r, accent.opacity(if held { 0.45 } else { 0.18 }));
        self.arc(x, y, r, 0.0, TAU, 2.0, accent);
        (x, y)
    }

    fn ripple(&mut self, fx: f32, fy: f32) {
        let (x, y) = (fx * self.w, fy * self.h);
        let accent = col(pal().accent);
        for (r, alpha) in [(0.095, 0.55), (0.125, 0.28)] {
            self.arc(x, y, r * self.w, 0.0, TAU, 1.5, accent.opacity(alpha));
        }
    }

    fn corners(&mut self, mut f: impl FnMut(&mut Self, f32, f32)) {
        for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            f(self, x, y);
        }
    }
}

fn paint(figure: &Painted, brush: &mut Brush) {
    let p = pal();
    let (w, h) = (brush.w, brush.h);
    let grey = col(p.strong);
    let tone = |dir: GDir| if figure.selected == Some(dir) { col(p.accent) } else { grey };
    let len = 0.14 * w;
    // Enabled corner and edge zones are always faintly visible, inside the pad's rounded outline.
    let outline = Bounds::new(brush.origin, size(px(w), px(h)));
    let radius = px(w * RADIUS);
    let right = figure.right * w;
    if let Some(band) = figure.edge.map(|e| e * w) {
        let ring = quad(outline, radius, transparent_black(), px(band), col(p.accent).opacity(0.05), BorderStyle::default());
        brush.window.paint_quad(ring);
        let strip = Bounds::new(brush.at(w - band - right, band), size(px(right), px(h - 2.0 * band)));
        brush.window.paint_quad(gpui_kit::fill(strip, col(p.accent).opacity(0.05)));
    }
    if let Some(side) = figure.corner.map(|c| c * w) {
        let fill = col(p.accent).opacity(0.08);
        brush.corners(|b, fx, fy| {
            // The whole pad shape, seen through the corner's square.
            let wide = side + fx * right;
            let square = Bounds::new(b.at(fx * (w - wide), fy * (h - side)), size(px(wide), px(side)));
            b.window.with_content_mask(Some(ContentMask { bounds: square }), |window| window.paint_quad(gpui_kit::fill(outline, fill).corner_radii(radius)));
        });
    }
    match figure.item {
        GItem::Tap => {
            brush.finger(0.50, 0.50, false);
            brush.ripple(0.50, 0.50);
        }
        GItem::LongPress => {
            let (x, y) = brush.finger(0.50, 0.50, false);
            brush.arc(x, y, 0.11 * w, -PI / 2.0, PI, 3.0, col(p.accent));
        }
        GItem::Drag => {
            brush.ripple(0.30, 0.60);
            brush.finger(0.30, 0.60, false);
            brush.arrow((0.42 * w, 0.54 * h), (0.70 * w, 0.40 * h), col(p.accent));
        }
        GItem::TwoFingerTap | GItem::TwoFingerDoubleTap => {
            for (x, y) in [(0.42, 0.50), (0.58, 0.46)] {
                brush.finger(x, y, false);
                brush.ripple(x, y);
            }
        }
        GItem::Scroll => {
            brush.finger(0.42, 0.50, false);
            brush.finger(0.58, 0.46, false);
            brush.double_arrow((0.76 * w, 0.48 * h - len), (0.76 * w, 0.48 * h + len), col(p.accent));
        }
        GItem::Flick => {
            brush.finger(0.42, 0.50, false);
            brush.finger(0.58, 0.46, false);
            brush.arrow((0.31 * w, 0.48 * h), (0.31 * w - 1.4 * len, 0.48 * h), tone(GDir::Left));
            brush.arrow((0.69 * w, 0.48 * h), (0.69 * w + 1.4 * len, 0.48 * h), tone(GDir::Right));
        }
        GItem::Pinch => {
            brush.finger(0.36, 0.62, false);
            brush.finger(0.64, 0.38, false);
            let d = len * std::f32::consts::FRAC_1_SQRT_2;
            brush.arrow((0.28 * w, 0.70 * h), (0.28 * w - d, 0.70 * h + d), tone(GDir::Spread));
            brush.arrow((0.72 * w, 0.30 * h), (0.72 * w + d, 0.30 * h - d), tone(GDir::Spread));
            brush.arrow((0.36 * w - d, 0.38 * h - d), (0.36 * w, 0.38 * h), tone(GDir::Pinch));
            brush.arrow((0.64 * w + d, 0.62 * h + d), (0.64 * w, 0.62 * h), tone(GDir::Pinch));
        }
        GItem::Rotate => {
            brush.finger(0.36, 0.50, false);
            brush.finger(0.64, 0.50, false);
            let (cx, cy, r) = (0.50 * w, 0.50 * h, 0.26 * w);
            // Left arc turns counter-clockwise, right arc clockwise; both point downwards.
            for (from, to, dir, sense) in [(PI * 1.3, PI * 0.7, GDir::CounterClockwise, -1.0), (-PI * 0.3, PI * 0.3, GDir::Clockwise, 1.0)] {
                let tip = brush.arc(cx, cy, r, from, to, 3.0, tone(dir));
                brush.head(tip, to + sense * PI / 2.0, tone(dir));
            }
        }
        GItem::ThreeFingerTap => {
            for (x, y) in [(0.38, 0.53), (0.50, 0.47), (0.62, 0.53)] {
                brush.finger(x, y, false);
                brush.ripple(x, y);
            }
        }
        GItem::ThreeFingerMove => {
            for (x, y) in [(0.38, 0.53), (0.50, 0.47), (0.62, 0.53)] {
                brush.finger(x, y, false);
            }
            if figure.drag {
                let (l, t, r, b) = (0.14 * w, 0.16 * h, 0.34 * w, 0.32 * h);
                brush.line(&[(l, t), (r, t), (r, b), (l, b), (l, t)], 2.0, grey);
                brush.line(&[(l, t + 6.0), (r, t + 6.0)], 2.0, grey);
                brush.arrow((0.56 * w, 0.34 * h), (0.78 * w, 0.20 * h), col(p.accent));
            } else {
                brush.arrow((0.50 * w, 0.34 * h), (0.50 * w, 0.34 * h - len), tone(GDir::Up));
                brush.arrow((0.50 * w, 0.66 * h), (0.50 * w, 0.66 * h + len), tone(GDir::Down));
                brush.arrow((0.30 * w, 0.50 * h), (0.30 * w - len, 0.50 * h), tone(GDir::Left));
                brush.arrow((0.70 * w, 0.50 * h), (0.70 * w + len, 0.50 * h), tone(GDir::Right));
            }
        }
        GItem::TipTap => {
            brush.finger(0.50, 0.56, true);
            for x in [0.24, 0.76] {
                brush.finger(x, 0.50, false);
                brush.ripple(x, 0.50);
            }
        }
        GItem::CornerTap => brush.corners(|b, x, y| {
            let (fx, fy) = (0.14 + 0.72 * x, 0.22 + 0.56 * y);
            b.finger(fx, fy, false);
            b.ripple(fx, fy);
        }),
        GItem::CornerSwipe => {
            let selected = figure.selected;
            brush.corners(|b, x, y| {
                let dir = match (x > 0.5, y > 0.5) {
                    (false, false) => GDir::TopLeft,
                    (true, false) => GDir::TopRight,
                    (false, true) => GDir::BottomLeft,
                    (true, true) => GDir::BottomRight,
                };
                let color = if selected == Some(dir) { col(pal().accent) } else { col(pal().strong) };
                let from = ((0.08 + 0.84 * x) * b.w, (0.18 + 0.64 * y) * b.h);
                let to = ((0.34 + 0.32 * x) * b.w, (0.38 + 0.24 * y) * b.h);
                b.arrow(from, to, color);
            })
        }
        GItem::Edge => {
            let (a, b) = (0.07 * w, 0.07 * h);
            for (dir, from, to) in [
                (GDir::EdgeTopLeft, (0.42 * w, b), (0.14 * w, b)),
                (GDir::EdgeTopRight, (0.58 * w, b), (0.86 * w, b)),
                (GDir::EdgeBottomLeft, (0.42 * w, h - b), (0.14 * w, h - b)),
                (GDir::EdgeBottomRight, (0.58 * w, h - b), (0.86 * w, h - b)),
                (GDir::EdgeLeftUp, (a, 0.44 * h), (a, 0.18 * h)),
                (GDir::EdgeLeftDown, (a, 0.56 * h), (a, 0.82 * h)),
                (GDir::EdgeRightUp, (w - a, 0.44 * h), (w - a, 0.18 * h)),
                (GDir::EdgeRightDown, (w - a, 0.56 * h), (w - a, 0.82 * h)),
            ] {
                brush.arrow(from, to, tone(dir));
            }
        }
        GItem::Rim => {
            let r = h / 2.0 - 0.07 * w;
            for (from, to, sense) in [(-PI * 0.35, PI * 0.15, 1.0), (PI * 0.65, PI * 1.15, 1.0)] {
                let tip = brush.arc(w / 2.0, h / 2.0, r, from, to, 3.0, col(p.accent));
                brush.head(tip, to + sense * PI / 2.0, col(p.accent));
            }
            brush.finger(0.5 + r / w * (PI * 0.15).cos(), 0.5 + r / h * (PI * 0.15).sin(), false);
        }
        GItem::Guard => {
            for i in 0..3 {
                let at = brush.at(w * (0.35 + 0.11 * i as f32), h * 0.14);
                brush.window.paint_quad(quad(Bounds::new(at, size(px(0.08 * w), px(0.08 * w))), px(4.), col(p.card), px(1.5), grey, BorderStyle::default()));
            }
            let (x, y) = brush.finger(0.50, 0.56, false);
            let d = 0.09 * w;
            brush.line(&[(x - d, y + d), (x + d, y - d)], 3.0, col(p.danger));
        }
    }
}

/// The parts of the figure the canvas needs after `PadFigure` has been taken apart.
struct Painted {
    item: GItem,
    drag: bool,
    corner: Option<f32>,
    edge: Option<f32>,
    right: f32,
    selected: Option<GDir>,
}

/// The figure with its plates. `cell` receives the painted bounds for the hit test.
pub fn pad_figure(figure: PadFigure, cell: Rc<Cell<Bounds<Pixels>>>, on_hit: impl Fn(&PadHit, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    let p = pal();
    let PadFigure { item, width, round, drag, plates, corner, edge, right, selected } = figure;
    let height = pad_height(width);
    let painted = Painted { item, drag, corner, edge, right, selected };
    let rects: Vec<(GDir, (f32, f32, f32, f32))> = plates.iter().map(|c| (c.dir, plate_rect(c, width))).collect();
    let captured = cell.clone();
    let tags = plates.iter().zip(&rects).map(|(plate, &(_, (left, top, w, h)))| {
        div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(w))
            .h(px(h))
            .px(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .border_1()
            .border_color(col(if plate.selected || plate.draft { p.accent } else { p.control }))
            .bg(col(if plate.selected { p.accent_soft } else { p.window }))
            .when(plate.draft, |d| d.border_dashed())
            .text_size(px(12.))
            .line_height(px(18.))
            .child(div().min_w_0().truncate().child(plate.text.clone()))
    });
    let hint = |text: &'static str, fx: f32, fy: f32| {
        div().absolute().left(px(fx * width - 60.0)).top(px(fy * height)).w(px(120.)).flex().justify_center().text_size(px(12.)).line_height(px(18.)).child(text)
    };
    div()
        .id("pad-figure")
        .relative()
        .flex_shrink_0()
        .w(px(width))
        .h(px(height))
        .child(
            div()
                .absolute()
                .h_full()
                // A round pad is a circle in the middle of the figure.
                .left(px(if round { (width - height) / 2.0 } else { 0.0 }))
                .w(px(if round { height } else { width }))
                .bg(col(if item == GItem::Guard { p.border } else { p.sunken }))
                .border_1()
                .border_color(col(p.control))
                .map(|d| if round { d.rounded_full() } else { d.rounded(px(width * RADIUS)) }),
        )
        .child(
            canvas(
                move |bounds, _, _| {
                    captured.set(bounds);
                },
                move |bounds, _, window, _| {
                    let mut brush = Brush { window, origin: bounds.origin, w: width, h: height };
                    paint(&painted, &mut brush);
                },
            )
            .absolute()
            .size_full(),
        )
        .when(item == GItem::TwoFingerDoubleTap, |d| d.child(hint("×2", 0.50, 0.24)))
        .when(item == GItem::TipTap, |d| d.child(hint("置いたまま", 0.50, 0.66)))
        .children(tags)
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
            let origin = cell.get().origin;
            let (x, y) = (f32::from(event.position.x - origin.x), f32::from(event.position.y - origin.y));
            if let Some(hit) = pad_hit(x, y, width, &rects, corner, edge, right) {
                on_hit(&hit, window, cx);
            }
        })
}

/// The 20px line drawing of a list row: the fingers as small rings, plus what they do.
pub fn gesture_icon(item: GItem, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let mut b = Brush { window, origin: bounds.origin, w: 20.0, h: 20.0 };
            let ring = |b: &mut Brush, x: f32, y: f32, r: f32| {
                b.arc(x, y, r, 0.0, TAU, 1.5, color);
            };
            match item {
                GItem::Tap => {
                    ring(&mut b, 10.0, 10.0, 7.0);
                    b.disc(10.0, 10.0, 2.5, color);
                }
                GItem::LongPress => {
                    b.arc(10.0, 10.0, 7.0, -PI / 2.0, PI, 1.5, color);
                    b.disc(10.0, 10.0, 3.0, color);
                }
                GItem::Drag => {
                    ring(&mut b, 6.0, 13.0, 3.5);
                    b.line(&[(9.0, 10.0), (16.0, 5.0)], 1.5, color);
                    b.line(&[(11.0, 5.0), (16.0, 5.0), (15.0, 10.0)], 1.5, color);
                }
                GItem::TwoFingerTap => {
                    ring(&mut b, 6.0, 10.0, 3.0);
                    ring(&mut b, 14.0, 10.0, 3.0);
                }
                GItem::TwoFingerDoubleTap => {
                    for (x, y) in [(6.0, 6.0), (14.0, 6.0), (6.0, 14.0), (14.0, 14.0)] {
                        ring(&mut b, x, y, 2.5);
                    }
                }
                GItem::Scroll => {
                    ring(&mut b, 6.0, 15.0, 2.5);
                    ring(&mut b, 14.0, 15.0, 2.5);
                    b.line(&[(10.0, 2.0), (10.0, 10.0)], 1.5, color);
                    b.line(&[(7.0, 5.0), (10.0, 2.0), (13.0, 5.0)], 1.5, color);
                }
                GItem::Flick => {
                    ring(&mut b, 6.0, 15.0, 2.5);
                    ring(&mut b, 14.0, 15.0, 2.5);
                    b.line(&[(2.0, 6.0), (18.0, 6.0)], 1.5, color);
                    b.line(&[(5.0, 3.0), (2.0, 6.0), (5.0, 9.0)], 1.5, color);
                    b.line(&[(15.0, 3.0), (18.0, 6.0), (15.0, 9.0)], 1.5, color);
                }
                GItem::Pinch => {
                    ring(&mut b, 4.5, 15.5, 2.5);
                    ring(&mut b, 15.5, 4.5, 2.5);
                    b.line(&[(7.0, 13.0), (13.0, 7.0)], 1.5, color);
                }
                GItem::Rotate => {
                    let tip = b.arc(10.0, 10.0, 7.0, 0.0, PI * 1.5, 1.5, color);
                    b.line(&[(tip.0 - 3.0, tip.1 - 2.5), tip, (tip.0 - 3.0, tip.1 + 2.5)], 1.5, color);
                    b.disc(10.0, 10.0, 2.0, color);
                }
                GItem::ThreeFingerTap | GItem::ThreeFingerMove => {
                    let y = if item == GItem::ThreeFingerTap { 10.0 } else { 15.0 };
                    for x in [3.5, 10.0, 16.5] {
                        ring(&mut b, x, y, 2.5);
                    }
                    if item == GItem::ThreeFingerMove {
                        b.line(&[(10.0, 2.0), (10.0, 10.0)], 1.5, color);
                        b.line(&[(7.0, 5.0), (10.0, 2.0), (13.0, 5.0)], 1.5, color);
                    }
                }
                GItem::TipTap => {
                    b.disc(10.0, 11.0, 3.0, color);
                    ring(&mut b, 3.0, 10.0, 2.0);
                    ring(&mut b, 17.0, 10.0, 2.0);
                }
                GItem::CornerTap => {
                    b.line(&[(3.0, 10.0), (3.0, 3.0), (10.0, 3.0)], 1.5, color);
                    b.disc(8.0, 8.0, 2.5, color);
                    b.line(&[(17.0, 10.0), (17.0, 17.0), (10.0, 17.0)], 1.5, color);
                }
                GItem::CornerSwipe => {
                    b.line(&[(3.0, 3.0), (14.0, 14.0)], 1.5, color);
                    b.line(&[(8.0, 14.0), (14.0, 14.0), (14.0, 8.0)], 1.5, color);
                }
                GItem::Edge => {
                    b.line(&[(4.0, 3.0), (4.0, 17.0)], 1.5, color);
                    b.line(&[(1.5, 6.0), (4.0, 3.0), (6.5, 6.0)], 1.5, color);
                    b.line(&[(9.0, 3.0), (17.0, 3.0), (17.0, 17.0), (9.0, 17.0)], 1.5, color);
                }
                GItem::Rim => {
                    ring(&mut b, 10.0, 10.0, 8.0);
                    b.arc(10.0, 10.0, 4.5, -PI / 2.0, PI / 2.0, 1.5, color);
                }
                GItem::Guard => {
                    b.line(&[(2.0, 5.0), (18.0, 5.0), (18.0, 15.0), (2.0, 15.0), (2.0, 5.0)], 1.5, color);
                    b.line(&[(6.0, 12.0), (14.0, 12.0)], 1.5, color);
                    b.line(&[(6.0, 9.0), (7.0, 9.0)], 1.5, color);
                    b.line(&[(9.5, 9.0), (10.5, 9.0)], 1.5, color);
                    b.line(&[(13.0, 9.0), (14.0, 9.0)], 1.5, color);
                }
            }
        },
    )
    .size(px(20.))
    .flex_shrink_0()
}

#[cfg(test)]
mod tests {
    use super::{pad_height, pad_hit, PadHit};
    use crate::ext_model::GDir;

    #[test]
    fn a_click_picks_the_plate_before_the_corner_before_the_edge() {
        let (w, h) = (430.0, pad_height(430.0));
        let plates = [(GDir::TopLeft, (0.0, 0.0, 80.0, 28.0))];
        let hit = |x: f32, y: f32| pad_hit(x, y, w, &plates, Some(0.18), Some(0.09), 0.10);
        assert_eq!(hit(10.0, 10.0), Some(PadHit::Plate(GDir::TopLeft)));
        assert_eq!(hit(10.0, 50.0), Some(PadHit::Corner));
        assert_eq!(hit(150.0, 10.0), Some(PadHit::Edge(GDir::EdgeTopLeft)));
        assert_eq!(hit(w - 10.0, h * 0.6), Some(PadHit::Edge(GDir::EdgeRightDown)));
        // Only the right side is wider.
        assert_eq!(hit(0.83 * w, h * 0.6), Some(PadHit::Edge(GDir::EdgeRightDown)));
        assert_eq!(hit(0.17 * w, h * 0.6), None);
        assert_eq!(hit(0.75 * w, h * 0.95), Some(PadHit::Corner));
        assert_eq!(hit(w / 2.0, h / 2.0), None);
        assert_eq!(pad_hit(10.0, 10.0, w, &[], None, None, 0.0), None);
    }
}
