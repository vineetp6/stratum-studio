//! Vector path data of `NodeKind::Vector` nodes.
//!
//! **Coordinate choice.** Points are stored in *natural units*: local coordinates relative to
//! the node's top-left corner, measured when the path was created. The path also stores the
//! natural size (`width`, `height`) it was created with. At draw and hit-test time every point
//! is scaled by `node.w / width` and `node.h / height` (1 when the natural extent is zero), so
//! resizing a node scales the path with it, and fractional coordinates are never rounded.
//! Normalising to 0..1 was rejected because a perfectly horizontal or vertical path has a zero
//! extent on one axis, which a unit square cannot represent.
//!
//! A path may hold several subpaths. Fill uses the non-zero rule; only subpaths ended by
//! `Close` are filled.

use kurbo::{BezPath, ParamCurveNearest, PathSeg, Shape};

pub type Pt = (f64, f64);

/// Largest accepted absolute coordinate, so scaling can never overflow.
pub const MAX_COORD: f64 = 1.0e9;
/// Largest accepted number of commands in one path.
pub const MAX_COMMANDS: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathCmd {
    MoveTo(Pt),
    LineTo(Pt),
    /// Cubic Bézier: first control point, second control point, end point.
    CubicTo(Pt, Pt, Pt),
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VectorPath {
    pub cmds: Vec<PathCmd>,
    /// Natural size the points are measured in (see the module docs).
    pub width: f64,
    pub height: f64,
}

fn ok_pt(p: Pt) -> bool {
    p.0.is_finite() && p.1.is_finite() && p.0.abs() <= MAX_COORD && p.1.abs() <= MAX_COORD
}

impl VectorPath {
    /// Checks the invariants the renderer and hit tester rely on: finite bounded numbers, at
    /// least one command, the first command is `MoveTo`, and nothing but `MoveTo` follows `Close`.
    pub fn validate(&self) -> Result<(), String> {
        if !(self.width.is_finite() && self.height.is_finite() && self.width >= 0.0 && self.height >= 0.0)
            || self.width > MAX_COORD
            || self.height > MAX_COORD
        {
            return Err("path size must be finite and not negative".into());
        }
        if self.cmds.is_empty() || self.cmds.len() > MAX_COMMANDS {
            return Err(format!("a path needs 1 to {MAX_COMMANDS} commands"));
        }
        if !matches!(self.cmds[0], PathCmd::MoveTo(_)) {
            return Err("a path must start with a move command".into());
        }
        let mut closed = false;
        for (i, c) in self.cmds.iter().enumerate() {
            let pts_ok = match *c {
                PathCmd::MoveTo(p) => {
                    closed = false;
                    ok_pt(p)
                }
                PathCmd::LineTo(p) => ok_pt(p),
                PathCmd::CubicTo(a, b, p) => ok_pt(a) && ok_pt(b) && ok_pt(p),
                PathCmd::Close => {
                    if closed {
                        return Err(format!("command {i}: path is already closed"));
                    }
                    closed = true;
                    true
                }
            };
            if !pts_ok {
                return Err(format!("command {i}: coordinates must be finite and within +/-{MAX_COORD}"));
            }
            if closed && matches!(c, PathCmd::LineTo(_) | PathCmd::CubicTo(..)) {
                return Err(format!("command {i}: a closed subpath must be followed by a move command"));
            }
        }
        Ok(())
    }

    /// True if any subpath is closed (so a fill has an area to cover).
    pub fn has_closed_subpath(&self) -> bool {
        self.cmds.iter().any(|c| matches!(c, PathCmd::Close))
    }

    /// The path in world coordinates for a node whose origin is `(ox, oy)` and size `(w, h)`.
    pub fn to_bez_path(&self, ox: f64, oy: f64, w: f64, h: f64) -> BezPath {
        let sx = if self.width > 0.0 { w / self.width } else { 1.0 };
        let sy = if self.height > 0.0 { h / self.height } else { 1.0 };
        let m = |p: Pt| (ox + p.0 * sx, oy + p.1 * sy);
        let mut b = BezPath::new();
        for c in &self.cmds {
            match *c {
                PathCmd::MoveTo(p) => b.move_to(m(p)),
                PathCmd::LineTo(p) => b.line_to(m(p)),
                PathCmd::CubicTo(a, c2, p) => b.curve_to(m(a), m(c2), m(p)),
                PathCmd::Close => b.close_path(),
            }
        }
        b
    }

    /// Builds a path from commands in world coordinates. Returns the path in local units
    /// (relative to the tight bounding box of the curve) and that box as `(x, y, w, h)`.
    pub fn from_world(cmds: &[PathCmd]) -> Result<(VectorPath, (f64, f64, f64, f64)), String> {
        let probe = VectorPath { cmds: cmds.to_vec(), width: 0.0, height: 0.0 };
        probe.validate()?;
        let bb = probe.to_bez_path(0.0, 0.0, 0.0, 0.0).bounding_box();
        let (x, y, w, h) = (bb.x0, bb.y0, bb.width(), bb.height());
        let sh = |p: Pt| (p.0 - x, p.1 - y);
        let local = cmds
            .iter()
            .map(|c| match *c {
                PathCmd::MoveTo(p) => PathCmd::MoveTo(sh(p)),
                PathCmd::LineTo(p) => PathCmd::LineTo(sh(p)),
                PathCmd::CubicTo(a, b, p) => PathCmd::CubicTo(sh(a), sh(b), sh(p)),
                PathCmd::Close => PathCmd::Close,
            })
            .collect();
        Ok((VectorPath { cmds: local, width: w, height: h }, (x, y, w, h)))
    }

    /// Whether world point `p` hits a node of this path. Closed subpaths hit by containment
    /// (non-zero winding) when `filled`, and every subpath hits within `slack` of its curve.
    pub fn hit(&self, ox: f64, oy: f64, w: f64, h: f64, p: Pt, filled: bool, slack: f64) -> bool {
        let path = self.to_bez_path(ox, oy, w, h);
        let pt = kurbo::Point::new(p.0, p.1);
        if filled && path.contains(pt) {
            return true;
        }
        let near = path.segments().any(|s: PathSeg| s.nearest(pt, 1e-3).distance_sq <= slack * slack);
        near
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(a: Pt, b: Pt) -> Vec<PathCmd> {
        vec![PathCmd::MoveTo(a), PathCmd::LineTo(b)]
    }

    #[test]
    fn validation_rejects_bad_paths() {
        let ok = VectorPath { cmds: line((0.0, 0.0), (5.0, 5.0)), width: 5.0, height: 5.0 };
        assert!(ok.validate().is_ok());
        let bad = |cmds: Vec<PathCmd>| VectorPath { cmds, width: 5.0, height: 5.0 }.validate().is_err();
        assert!(bad(vec![]));
        assert!(bad(vec![PathCmd::LineTo((1.0, 1.0))]));
        assert!(bad(vec![PathCmd::MoveTo((f64::NAN, 0.0))]));
        assert!(bad(vec![PathCmd::MoveTo((0.0, 0.0)), PathCmd::Close, PathCmd::LineTo((1.0, 1.0))]));
        assert!(bad(vec![PathCmd::MoveTo((0.0, 0.0)), PathCmd::Close, PathCmd::Close]));
        assert!(bad(vec![PathCmd::MoveTo((2.0e9, 0.0))]));
        assert!(VectorPath { cmds: ok.cmds.clone(), width: -1.0, height: 0.0 }.validate().is_err());
    }

    #[test]
    fn from_world_uses_tight_curve_bounds() {
        let cmds = [
            PathCmd::MoveTo((10.0, 10.0)),
            PathCmd::CubicTo((10.0, 110.0), (30.0, 110.0), (30.0, 10.0)),
        ];
        let (p, (x, y, w, h)) = VectorPath::from_world(&cmds).unwrap();
        assert_eq!((x, y, w), (10.0, 10.0, 20.0));
        // Tight bounds reach the curve extremum (y = 85), not the control points (y = 110).
        assert!((h - 75.0).abs() < 1e-6, "{h}");
        assert_eq!(p.cmds[0], PathCmd::MoveTo((0.0, 0.0)));
    }

    #[test]
    fn scales_with_node_size() {
        let p = VectorPath { cmds: line((0.0, 0.0), (10.0, 20.0)), width: 10.0, height: 20.0 };
        let b = p.to_bez_path(100.0, 0.0, 20.0, 20.0);
        let pts: Vec<_> = b.elements().iter().map(|e| e.end_point()).collect();
        assert_eq!(pts[1], Some(kurbo::Point::new(120.0, 20.0)));
    }
}
