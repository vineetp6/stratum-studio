//! Snapping of a moving rectangle's edges and centers to candidate rectangles.

/// Snap threshold in screen pixels (Requirement 6.1).
pub const SNAP_THRESHOLD_SCREEN_PX: f64 = 6.0;

/// Axis-aligned rectangle in world units. Local to this module.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    /// Left, center, right x-coordinates.
    fn xs(&self) -> [f64; 3] {
        [self.x, self.x + self.w / 2.0, self.x + self.w]
    }

    /// Top, center, bottom y-coordinates.
    fn ys(&self) -> [f64; 3] {
        [self.y, self.y + self.h / 2.0, self.y + self.h]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuideAxis {
    /// A vertical line at a fixed x.
    Vertical,
    /// A horizontal line at a fixed y.
    Horizontal,
}

/// An alignment guide along a snapped axis (Requirement 6.2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Guide {
    pub axis: GuideAxis,
    /// World coordinate of the guide line (x for vertical, y for horizontal).
    pub position: f64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SnapResult {
    /// Offset to add to the moving rect's position (zero on an axis with no snap).
    pub dx: f64,
    pub dy: f64,
    pub guides: Vec<Guide>,
}

/// Converts the 6 screen pixel threshold to world units at the given zoom.
pub fn threshold_world(zoom: f64) -> f64 {
    SNAP_THRESHOLD_SCREEN_PX / zoom
}

/// Finds the smallest-magnitude offset on one axis aligning any moving value
/// with any candidate value, within `threshold`. Returns (offset, target).
fn best_axis(moving: [f64; 3], candidates: impl Iterator<Item = [f64; 3]>, threshold: f64) -> Option<(f64, f64)> {
    let mut best: Option<(f64, f64)> = None;
    for cand in candidates {
        for &t in &cand {
            for &m in &moving {
                let d = t - m;
                if d.abs() <= threshold && best.map_or(true, |(b, _)| d.abs() < b.abs()) {
                    best = Some((d, t));
                }
            }
        }
    }
    best
}

/// Snaps `moving` edges and centers to those of `candidates` within
/// `threshold_world` (world units). Each axis snaps independently to the
/// nearest candidate line.
pub fn snap(moving: Rect, candidates: &[Rect], threshold_world: f64) -> SnapResult {
    let mut result = SnapResult::default();
    if let Some((d, pos)) = best_axis(moving.xs(), candidates.iter().map(Rect::xs), threshold_world) {
        result.dx = d;
        result.guides.push(Guide { axis: GuideAxis::Vertical, position: pos });
    }
    if let Some((d, pos)) = best_axis(moving.ys(), candidates.iter().map(Rect::ys), threshold_world) {
        result.dy = d;
        result.guides.push(Guide { axis: GuideAxis::Horizontal, position: pos });
    }
    result
}

/// Screen-space entry point: converts the 6 px threshold using `zoom` and
/// applies no snapping when `disable_modifier` is held (Requirement 6.3).
pub fn snap_screen(moving: Rect, candidates: &[Rect], zoom: f64, disable_modifier: bool) -> SnapResult {
    if disable_modifier {
        return SnapResult::default();
    }
    snap(moving, candidates, threshold_world(zoom))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snaps_left_edge_to_candidate_right_edge() {
        let c = [Rect::new(0.0, 0.0, 100.0, 100.0)];
        let r = snap(Rect::new(103.0, 500.0, 50.0, 50.0), &c, 6.0);
        assert_eq!(r.dx, -3.0);
        assert_eq!(r.dy, 0.0);
        assert_eq!(r.guides, vec![Guide { axis: GuideAxis::Vertical, position: 100.0 }]);
    }

    #[test]
    fn snaps_centers_on_both_axes() {
        let c = [Rect::new(0.0, 0.0, 100.0, 100.0)];
        let r = snap(Rect::new(27.0, 28.0, 50.0, 50.0), &c, 6.0);
        assert_eq!((r.dx, r.dy), (-2.0, -3.0));
        assert_eq!(r.guides.len(), 2);
    }

    #[test]
    fn no_snap_outside_threshold() {
        let c = [Rect::new(0.0, 0.0, 10.0, 10.0)];
        let r = snap(Rect::new(200.0, 200.0, 10.0, 10.0), &c, 6.0);
        assert_eq!(r, SnapResult::default());
    }

    #[test]
    fn threshold_scales_with_zoom_and_modifier_disables() {
        assert_eq!(threshold_world(2.0), 3.0);
        let c = [Rect::new(0.0, 0.0, 100.0, 100.0)];
        let m = Rect::new(104.0, 500.0, 50.0, 50.0);
        assert_eq!(snap_screen(m, &c, 2.0, false).dx, 0.0); // 4 > 3 world units
        assert_eq!(snap_screen(m, &c, 1.0, false).dx, -4.0);
        assert_eq!(snap_screen(m, &c, 1.0, true), SnapResult::default());
    }
}
