//! Deterministic synthetic documents for benchmarks and performance harnesses.
//!
//! Not used by the app. Lives in the core crate so the `criterion` benchmarks here and the
//! render-side harness in `stratum-render` measure the same document.

use crate::scene::{NodeData, NodeId, NodeKind, Op, Paint, Rgba, SceneGraph, Stroke};

/// Root id used by [`generate_document`].
pub const ROOT: NodeId = NodeId(0);

const FRAMES_PER_ROW: usize = 10;
const FRAME_SIZE: f64 = 2000.0;
const FRAME_PITCH: f64 = 2100.0;
const CELL_PITCH: f64 = 85.0;
const CELL_SIZE: f64 = 60.0;
const COLUMNS: usize = 22;

/// A document with exactly `total` non-root nodes: frames of up to 499 children each laid out
/// in a grid of 10 frames per row, children in a 22-column grid inside their frame. Some
/// children are ellipses, every fourth has a stroke, and every node has a name and a fill.
///
/// With `total = 50_000` this is 100 frames holding 499 shapes each.
pub fn generate_document(total: usize) -> SceneGraph {
    const PER_FRAME: usize = 499;
    let mut g = SceneGraph::new(ROOT);
    let mut next_id: u128 = 1;
    let mut created = 0usize;
    let mut frame_no = 0usize;
    while created < total {
        let fid = NodeId(next_id);
        next_id += 1;
        let fx = (frame_no % FRAMES_PER_ROW) as f64 * FRAME_PITCH;
        let fy = (frame_no / FRAMES_PER_ROW) as f64 * FRAME_PITCH;
        let mut frame = NodeData::new(fid, NodeKind::Frame, fx, fy, FRAME_SIZE, FRAME_SIZE);
        frame.name = format!("Frame {frame_no}");
        frame.fills = vec![solid(0.96, 0.96, 0.96)];
        g.apply(Op::Create { node: frame, parent: ROOT, index: frame_no }).expect("create frame");
        created += 1;

        let kids = PER_FRAME.min(total - created);
        for k in 0..kids {
            let id = NodeId(next_id);
            next_id += 1;
            let x = (k % COLUMNS) as f64 * CELL_PITCH + 10.0;
            let y = (k / COLUMNS) as f64 * CELL_PITCH + 10.0;
            let kind = if k % 3 == 0 { NodeKind::Ellipse } else { NodeKind::Rectangle };
            let mut n = NodeData::new(id, kind, x, y, CELL_SIZE, CELL_SIZE);
            n.name = format!("Shape {frame_no}-{k}");
            let shade = (k % 10) as f64 / 10.0;
            n.fills = vec![solid(0.2 + 0.6 * shade, 0.4, 0.9 - 0.5 * shade)];
            if k % 4 == 0 {
                n.strokes = vec![Stroke { paint: solid(0.1, 0.1, 0.1), width: 1.0 }];
            }
            if kind == NodeKind::Rectangle {
                n.corner_radius = 6.0;
            }
            g.apply(Op::Create { node: n, parent: fid, index: k }).expect("create shape");
        }
        created += kids;
        frame_no += 1;
    }
    g
}

fn solid(r: f64, g: f64, b: f64) -> Paint {
    Paint::Solid(Rgba { r, g, b, a: 1.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_exact_node_count_with_unique_ids() {
        let g = generate_document(1_000);
        // `len` includes the root.
        assert_eq!(g.len(), 1_001);
        assert_eq!(g.spatial_index().len(), 1_000);
    }
}
