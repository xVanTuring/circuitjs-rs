//! Integer geometry.
//!
//! These are direct ports of the small hand-rolled Java classes the original
//! used (`Point`, `Rectangle`). The semantics matter beyond aesthetics:
//!
//! * [`Point`] equality **is** the connectivity model — two element posts are
//!   the same electrical node exactly when their `Point`s are equal. See
//!   [`crate::sim`].
//! * [`Rect::contains`] reproduces `java.awt.Rectangle`'s quirk that a zero
//!   width or height never contains anything, which the original relies on for
//!   hit-testing.

/// An integer point, doubling as a node identity token.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Self {
        Point { x, y }
    }
}

/// An integer rectangle, ported from `java.awt.Rectangle`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    pub fn set_bounds(&mut self, x: i32, y: i32, width: i32, height: i32) {
        self.x = x;
        self.y = y;
        self.width = width;
        self.height = height;
    }

    pub fn translate(&mut self, dx: i32, dy: i32) {
        self.x += dx;
        self.y += dy;
    }

    /// Port of `java.awt.Rectangle.contains`. Note that a zero width or height
    /// always returns `false`.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        let (mut w, mut h) = (self.width, self.height);
        if (w | h) < 0 {
            return false;
        }
        if x < self.x || y < self.y {
            return false;
        }
        w += self.x;
        h += self.y;
        (w < self.x || w > x) && (h < self.y || h > y)
    }

    /// Port of `java.awt.Rectangle.intersects`.
    pub fn intersects(&self, r: &Rect) -> bool {
        let (tw, th) = (self.width, self.height);
        let (rw, rh) = (r.width, r.height);
        if rw <= 0 || rh <= 0 || tw <= 0 || th <= 0 {
            return false;
        }
        let (tx, ty) = (self.x, self.y);
        let (rx, ry) = (r.x, r.y);
        let rw = rw + rx;
        let rh = rh + ry;
        let tw = tw + tx;
        let th = th + ty;
        (rw < rx || rw > tx) && (rh < ry || rh > ty) && (tw < tx || tw > rx) && (th < ty || th > ry)
    }

    /// Port of `java.awt.Rectangle.union`.
    pub fn union(&self, r: &Rect) -> Rect {
        let mut tx2 = self.width as i64;
        let mut ty2 = self.height as i64;
        if (tx2 | ty2) < 0 {
            return *r;
        }
        let mut rx2 = r.width as i64;
        let mut ry2 = r.height as i64;
        if (rx2 | ry2) < 0 {
            return *self;
        }
        let mut tx1 = self.x;
        let mut ty1 = self.y;
        tx2 += tx1 as i64;
        ty2 += ty1 as i64;
        let rx1 = r.x;
        let ry1 = r.y;
        rx2 += rx1 as i64;
        ry2 += ry1 as i64;
        if tx1 > rx1 {
            tx1 = rx1;
        }
        if ty1 > ry1 {
            ty1 = ry1;
        }
        if tx2 < rx2 {
            tx2 = rx2;
        }
        if ty2 < ry2 {
            ty2 = ry2;
        }
        tx2 -= tx1 as i64;
        ty2 -= ty1 as i64;
        if tx2 > i32::MAX as i64 {
            tx2 = i32::MAX as i64;
        }
        if ty2 > i32::MAX as i64 {
            ty2 = i32::MAX as i64;
        }
        Rect::new(tx1, ty1, tx2 as i32, ty2 as i32)
    }

    /// Grow the rectangle to cover the given box, mirroring the original's
    /// `adjustBbox` helpers.
    pub fn adjust(&mut self, x1: i32, y1: i32, x2: i32, y2: i32) {
        let (mut x1, mut y1, mut x2, mut y2) = (x1, y1, x2, y2);
        if x1 > x2 {
            std::mem::swap(&mut x1, &mut x2);
        }
        if y1 > y2 {
            std::mem::swap(&mut y1, &mut y2);
        }
        let nx1 = self.x.min(x1);
        let ny1 = self.y.min(y1);
        let nx2 = (self.x + self.width).max(x2);
        let ny2 = (self.y + self.height).max(y2);
        self.set_bounds(nx1, ny1, nx2 - nx1, ny2 - ny1);
    }
}

#[inline]
pub fn iabs(x: i32) -> i32 {
    if x < 0 {
        -x
    } else {
        x
    }
}

#[inline]
pub fn isign(x: i32) -> i32 {
    if x < 0 {
        -1
    } else if x == 0 {
        0
    } else {
        1
    }
}

#[inline]
pub fn distance(a: Point, b: Point) -> f64 {
    let x = (a.x - b.x) as f64;
    let y = (a.y - b.y) as f64;
    (x * x + y * y).sqrt()
}

#[inline]
pub fn distance_sq(x1: i32, y1: i32, x2: i32, y2: i32) -> i32 {
    let dx = x1 - x2;
    let dy = y1 - y2;
    dx * dx + dy * dy
}

/// Linear interpolation between two points, rounded the way the original does
/// (`floor(a*(1-f) + b*f + 0.48)`), so that generated vertex positions stay
/// pixel-identical.
#[inline]
pub fn interp_point(a: Point, b: Point, f: f64) -> Point {
    Point::new(
        (a.x as f64 * (1.0 - f) + b.x as f64 * f + 0.48).floor() as i32,
        (a.y as f64 * (1.0 - f) + b.y as f64 * f + 0.48).floor() as i32,
    )
}

/// Interpolate along `a`→`b` by `f`, then offset perpendicular by `g`.
#[inline]
pub fn interp_point_offset(a: Point, b: Point, f: f64, g: f64) -> Point {
    let gx = b.y - a.y;
    let gy = a.x - b.x;
    let g = g / ((gx * gx + gy * gy) as f64).sqrt();
    Point::new(
        (a.x as f64 * (1.0 - f) + b.x as f64 * f + g * gx as f64 + 0.48).floor() as i32,
        (a.y as f64 * (1.0 - f) + b.y as f64 * f + g * gy as f64 + 0.48).floor() as i32,
    )
}

/// Like [`interp_point_offset`] but producing both perpendicular offsets at
/// once, matching the original's `interpPoint2`.
#[inline]
pub fn interp_point2(a: Point, b: Point, f: f64, g: f64) -> (Point, Point) {
    let gx = b.y - a.y;
    let gy = a.x - b.x;
    let g = g / ((gx * gx + gy * gy) as f64).sqrt();
    (
        Point::new(
            (a.x as f64 * (1.0 - f) + b.x as f64 * f + g * gx as f64 + 0.48).floor() as i32,
            (a.y as f64 * (1.0 - f) + b.y as f64 * f + g * gy as f64 + 0.48).floor() as i32,
        ),
        Point::new(
            (a.x as f64 * (1.0 - f) + b.x as f64 * f - g * gx as f64 + 0.48).floor() as i32,
            (a.y as f64 * (1.0 - f) + b.y as f64 * f - g * gy as f64 + 0.48).floor() as i32,
        ),
    )
}

/// A variable-length polygon, used for element outlines. Mirrors the original
/// `Polygon` helper.
#[derive(Clone, Debug, Default)]
pub struct Polygon {
    pub xpoints: Vec<i32>,
    pub ypoints: Vec<i32>,
}

impl Polygon {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_point(&mut self, x: i32, y: i32) {
        self.xpoints.push(x);
        self.ypoints.push(y);
    }

    pub fn npoints(&self) -> usize {
        self.xpoints.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_size_rect_never_contains() {
        let r = Rect::new(10, 10, 0, 5);
        assert!(!r.contains(10, 10));
        assert!(!r.contains(11, 12));
    }

    #[test]
    fn intersects_matches_java() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(9, 9, 10, 10);
        assert!(a.intersects(&b));
        let c = Rect::new(10, 10, 1, 1);
        assert!(!a.intersects(&c), "touching edges do not intersect");
    }

    #[test]
    fn interp_rounding() {
        let a = Point::new(0, 0);
        let b = Point::new(10, 0);
        assert_eq!(interp_point(a, b, 0.5), Point::new(5, 0));
        assert_eq!(interp_point(a, b, 0.0), Point::new(0, 0));
        assert_eq!(interp_point(a, b, 1.0), Point::new(10, 0));
    }
}
