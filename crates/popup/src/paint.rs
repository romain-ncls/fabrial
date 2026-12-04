//! Shapes the popup paints itself: the tuning fork (the tray icon's), the
//! tabs' icons, and the spectrum's lines.

use gpui::{Bounds, Path, PathBuilder, Pixels, Point, point, px};

/// Points in a `side`-pixel box drawn on a grid of `grid` units, centred
/// in `bounds`.
struct Grid {
    origin: Point<Pixels>,
    k: f32,
}

impl Grid {
    fn new(bounds: Bounds<Pixels>, side: f32, grid: f32) -> Self {
        Self {
            origin: bounds.center() - point(px(side / 2.), px(side / 2.)),
            k: side / grid,
        }
    }
    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        point(
            self.origin.x + px(x * self.k),
            self.origin.y + px(y * self.k),
        )
    }
    fn r(&self, v: f32) -> Point<Pixels> {
        point(px(v * self.k), px(v * self.k))
    }
}

/// The tuning fork, `side` pixels square, centred in `bounds`: its fill and
/// its outline. The same shape as the tray icon's (fabrial-tray).
pub fn fork(bounds: Bounds<Pixels>, side: f32, width: f32) -> (Path, Path) {
    let g = Grid::new(bounds, side, 24.);
    let draw = |b: &mut PathBuilder| {
        b.move_to(g.at(7.5, 12.));
        b.line_to(g.at(7.5, 3.));
        b.arc_to(g.r(1.5), px(0.), false, true, g.at(10.5, 3.));
        b.line_to(g.at(10.5, 12.));
        b.arc_to(g.r(1.5), px(0.), false, false, g.at(13.5, 12.));
        b.line_to(g.at(13.5, 3.));
        b.arc_to(g.r(1.5), px(0.), false, true, g.at(16.5, 3.));
        b.line_to(g.at(16.5, 12.));
        b.arc_to(g.r(4.5), px(0.), false, true, g.at(13.1, 16.36));
        b.line_to(g.at(13.1, 21.6));
        b.arc_to(g.r(1.1), px(0.), false, true, g.at(10.9, 21.6));
        b.line_to(g.at(10.9, 16.36));
        b.arc_to(g.r(4.5), px(0.), false, true, g.at(7.5, 12.));
        b.close();
    };
    let mut fill = PathBuilder::fill();
    draw(&mut fill);
    let mut outline = PathBuilder::stroke(px(width));
    draw(&mut outline);
    (
        fill.build().expect("a fixed shape"),
        outline.build().expect("a fixed shape"),
    )
}

/// The fork's waves, near its prongs or farther.
pub fn waves(bounds: Bounds<Pixels>, side: f32, far: bool) -> Path {
    let g = Grid::new(bounds, side, 24.);
    let mut b = PathBuilder::stroke(px(1.2 * side / 24.));
    let arcs: [[f32; 6]; 2] = match far {
        false => [
            [5.2, 4., 3.6, 7., 5.2, 10.],
            [18.8, 4., 20.4, 7., 18.8, 10.],
        ],
        true => [
            [2.6, 3., 0.6, 7., 2.6, 11.],
            [21.4, 3., 23.4, 7., 21.4, 11.],
        ],
    };
    for [x0, y0, cx, cy, x1, y1] in arcs {
        b.move_to(g.at(x0, y0));
        b.curve_to(g.at(x1, y1), g.at(cx, cy));
    }
    b.build().expect("a fixed shape")
}

/// The tabs' icons, on a 16-unit grid, as strokes.
#[derive(Clone, Copy)]
pub enum Icon {
    Live,
    Chain,
    Settings,
}

pub fn icon(bounds: Bounds<Pixels>, which: Icon) -> Path {
    let g = Grid::new(bounds, bounds.size.width.into(), 16.);
    let mut b = PathBuilder::stroke(px(1.5));
    let line = |b: &mut PathBuilder, pts: &[(f32, f32)], close: bool| {
        b.move_to(g.at(pts[0].0, pts[0].1));
        for &(x, y) in &pts[1..] {
            b.line_to(g.at(x, y));
        }
        if close {
            b.close();
        }
    };
    match which {
        Icon::Live => line(
            &mut b,
            &[
                (1.5, 8.),
                (3.5, 8.),
                (5.5, 3.),
                (8.5, 13.),
                (10.5, 8.),
                (14.5, 8.),
            ],
            false,
        ),
        Icon::Chain => {
            line(
                &mut b,
                &[(8., 1.5), (1.5, 4.75), (8., 8.), (14.5, 4.75)],
                true,
            );
            line(&mut b, &[(1.5, 8.25), (8., 11.5), (14.5, 8.25)], false);
            line(&mut b, &[(1.5, 11.25), (8., 14.5), (14.5, 11.25)], false);
        }
        Icon::Settings => {
            for (y, knob) in [(4., 5.5), (8., 10.5), (12., 6.5)] {
                line(&mut b, &[(2., y), (knob - 1.6, y)], false);
                line(&mut b, &[(knob + 1.6, y), (14., y)], false);
                b.move_to(g.at(knob + 1.6, y));
                b.arc_to(g.r(1.6), px(0.), false, true, g.at(knob - 1.6, y));
                b.arc_to(g.r(1.6), px(0.), false, true, g.at(knob + 1.6, y));
            }
        }
    }
    b.build().expect("a fixed shape")
}

/// The spectrum's range, in dB: the top and bottom of the chart.
pub const TOP_DB: f32 = -10.;
pub const BOTTOM_DB: f32 = -90.;

/// Levels in dB to points across `bounds`.
pub fn to_points(levels: &[f32], bounds: Bounds<Pixels>) -> Vec<Point<Pixels>> {
    let (w, h) = (bounds.size.width, bounds.size.height);
    let last = levels.len().saturating_sub(1).max(1) as f32;
    levels
        .iter()
        .enumerate()
        .map(|(i, &db)| {
            let y = ((db - BOTTOM_DB) / (TOP_DB - BOTTOM_DB)).clamp(0., 1.);
            point(
                bounds.origin.x + w * (i as f32 / last),
                bounds.origin.y + h * (1. - y) - px(1.),
            )
        })
        .collect()
}

/// A smooth curve through the points (Catmull-Rom, as cubic Béziers).
fn curve(b: &mut PathBuilder, p: &[Point<Pixels>]) {
    b.move_to(p[0]);
    for i in 0..p.len() - 1 {
        let p0 = p[i.saturating_sub(1)];
        let (p1, p2) = (p[i], p[i + 1]);
        let p3 = p[(i + 2).min(p.len() - 1)];
        let c1 = point(p1.x + (p2.x - p0.x) / 6., p1.y + (p2.y - p0.y) / 6.);
        let c2 = point(p2.x - (p3.x - p1.x) / 6., p2.y - (p3.y - p1.y) / 6.);
        b.cubic_bezier_to(p2, c1, c2);
    }
}

pub fn line(p: &[Point<Pixels>], width: f32) -> Option<Path> {
    if p.len() < 2 {
        return None;
    }
    let mut b = PathBuilder::stroke(px(width));
    curve(&mut b, p);
    b.build().ok()
}

pub fn area(p: &[Point<Pixels>], bounds: Bounds<Pixels>) -> Option<Path> {
    if p.len() < 2 {
        return None;
    }
    let mut b = PathBuilder::fill();
    curve(&mut b, p);
    b.line_to(bounds.bottom_right());
    b.line_to(bounds.bottom_left());
    b.close();
    b.build().ok()
}

/// Dashed horizontal lines across `bounds`, at these fractions of its
/// height.
pub fn grid(bounds: Bounds<Pixels>, at: &[f32]) -> Option<Path> {
    let mut b = PathBuilder::stroke(px(1.)).dash_array(&[px(3.), px(4.)]);
    for &f in at {
        let y = bounds.origin.y + bounds.size.height * f;
        b.move_to(point(bounds.origin.x, y));
        b.line_to(point(bounds.origin.x + bounds.size.width, y));
    }
    b.build().ok()
}
