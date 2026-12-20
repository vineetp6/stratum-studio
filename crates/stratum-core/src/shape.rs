//! Geometry of the parametric shapes (line, arrow, polygon, star), shared by hit testing
//! and rendering so both always agree.

use crate::scene::{NodeData, NodeKind};

/// Default vertex count of a new polygon.
pub const DEFAULT_POLYGON_POINTS: u32 = 3;
/// Default point count of a new star.
pub const DEFAULT_STAR_POINTS: u32 = 5;
/// Default inner/outer radius ratio of a star (the golden-ratio star).
pub const DEFAULT_INNER_RATIO: f64 = 0.382;
pub const MIN_POINTS: u32 = 3;
pub const MAX_POINTS: u32 = 100;
/// Default stroke width given to new lines and arrows.
pub const DEFAULT_LINE_WIDTH: f64 = 2.0;
/// Extra world-space slack around lines and arrows so thin ones can be picked.
pub const LINE_HIT_PAD: f64 = 4.0;

/// Default point count for `kind` (0 when the kind has none).
pub fn default_point_count(kind: NodeKind) -> u32 {
    match kind {
        NodeKind::Polygon => DEFAULT_POLYGON_POINTS,
        NodeKind::Star => DEFAULT_STAR_POINTS,
        _ => 0,
    }
}

/// Endpoints of a line or arrow inside its bounds: top-left to bottom-right, or
/// bottom-left to top-right when `flip` is set. Coordinates are in the node's frame
/// (`x`, `y` is the origin of the bounds).
pub fn line_endpoints(x: f64, y: f64, w: f64, h: f64, flip: bool) -> ((f64, f64), (f64, f64)) {
    if flip {
        ((x, y + h), (x + w, y))
    } else {
        ((x, y), (x + w, y + h))
    }
}

/// Vertices of a regular polygon or star inscribed in the ellipse of the bounds, first
/// vertex at the top, clockwise. Empty for other kinds.
pub fn polygon_vertices(
    kind: NodeKind,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    point_count: u32,
    inner_ratio: f64,
) -> Vec<(f64, f64)> {
    let n = point_count.clamp(MIN_POINTS, MAX_POINTS) as usize;
    let (cx, cy, rx, ry) = (x + w / 2.0, y + h / 2.0, w / 2.0, h / 2.0);
    let at = |i: usize, steps: usize, scale: f64| {
        let a = -std::f64::consts::FRAC_PI_2 + std::f64::consts::TAU * i as f64 / steps as f64;
        (cx + rx * scale * a.cos(), cy + ry * scale * a.sin())
    };
    match kind {
        NodeKind::Polygon => (0..n).map(|i| at(i, n, 1.0)).collect(),
        NodeKind::Star => {
            let r = if inner_ratio.is_finite() { inner_ratio.clamp(0.05, 0.95) } else { DEFAULT_INNER_RATIO };
            (0..2 * n).map(|i| at(i, 2 * n, if i % 2 == 0 { 1.0 } else { r })).collect()
        }
        _ => Vec::new(),
    }
}

/// Vertices for a node given its parent-independent bounds origin `(ox, oy)`.
pub fn node_vertices(d: &NodeData, ox: f64, oy: f64) -> Vec<(f64, f64)> {
    polygon_vertices(d.kind, ox, oy, d.w, d.h, d.point_count, d.inner_ratio)
}

/// Distance from point `p` to segment `a`-`b`.
pub fn distance_to_segment(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) };
    ((p.0 - (a.0 + t * dx)).powi(2) + (p.1 - (a.1 + t * dy)).powi(2)).sqrt()
}

/// Even-odd point-in-polygon test.
pub fn point_in_polygon(p: (f64, f64), verts: &[(f64, f64)]) -> bool {
    let mut inside = false;
    let mut j = verts.len().wrapping_sub(1);
    for i in 0..verts.len() {
        let (a, b) = (verts[i], verts[j]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triangle_has_apex_at_top() {
        let v = polygon_vertices(NodeKind::Polygon, 0.0, 0.0, 100.0, 100.0, 3, 0.0);
        assert_eq!(v.len(), 3);
        assert!((v[0].0 - 50.0).abs() < 1e-9 && v[0].1.abs() < 1e-9);
    }

    #[test]
    fn star_has_two_vertices_per_point() {
        let v = polygon_vertices(NodeKind::Star, 0.0, 0.0, 100.0, 100.0, 5, 0.382);
        assert_eq!(v.len(), 10);
    }

    #[test]
    fn segment_distance_and_containment() {
        assert_eq!(distance_to_segment((5.0, 3.0), (0.0, 0.0), (10.0, 0.0)), 3.0);
        assert_eq!(distance_to_segment((-4.0, 3.0), (0.0, 0.0), (10.0, 0.0)), 5.0);
        let sq = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        assert!(point_in_polygon((5.0, 5.0), &sq) && !point_in_polygon((15.0, 5.0), &sq));
    }
}
