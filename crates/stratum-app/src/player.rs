//! Prototype player support: frame images, hotspots and opening links.

use std::process::Command;

use serde::Serialize;
use specta::Type;
use stratum_core::blob::BlobStore;
use stratum_core::scene::{NodeId, SceneGraph};
#[cfg(test)]
use stratum_core::scene::NodeKind;
use stratum_render::export::{encode_png, render_to_rgba_with_blobs, ExportTarget};
use tauri::{Manager, State};

use crate::commands::{failed, format_id, lock_session, parse_id, AppState, CommandResult, NodeIdString};
use crate::prototype::{interaction_info, InteractionInfo};

/// A node (or the frame itself) with interactions, in frame-relative coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct Hotspot {
    pub id: NodeIdString,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub interactions: Vec<InteractionInfo>,
}

/// A node inside the frame that a Scroll-to action can target, with its frame-relative position.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct ScrollAnchor {
    pub id: NodeIdString,
    pub x: f64,
    pub y: f64,
}

/// What the player needs to show one frame.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct PlayerFrame {
    pub name: String,
    pub w: f64,
    pub h: f64,
    /// Back to front: later hotspots are painted above earlier ones.
    pub hotspots: Vec<Hotspot>,
    pub anchors: Vec<ScrollAnchor>,
}

/// Hotspots of `frame`: the frame itself and every visible descendant that has interactions.
pub(crate) fn frame_hotspots(graph: &SceneGraph, frame: NodeId) -> CommandResult<PlayerFrame> {
    let node = graph.get(frame).filter(|n| n.kind.is_container()).ok_or_else(|| failed("not a frame"))?;
    let (fx, fy, w, h) = graph.world_bounds(frame).ok_or_else(|| failed("frame has no bounds"))?;
    let mut hotspots = Vec::new();
    let mut inside = Vec::new();
    let mut stack = vec![frame];
    while let Some(id) = stack.pop() {
        let Some(n) = graph.get(id) else { continue };
        if id != frame && !n.visible {
            continue;
        }
        stack.extend(graph.children(id).iter().rev().copied());
        if id != frame {
            inside.push(id);
        }
        if n.interactions.is_empty() {
            continue;
        }
        if let Some((x, y, w, h)) = graph.world_bounds(id) {
            hotspots.push(Hotspot {
                id: format_id(id),
                x: x - fx,
                y: y - fy,
                w,
                h,
                interactions: n.interactions.iter().map(interaction_info).collect(),
            });
        }
    }
    let mut anchors: Vec<ScrollAnchor> = Vec::new();
    for hs in &hotspots {
        for i in &hs.interactions {
            let crate::prototype::ActionInfo::ScrollTo { target } = &i.action else { continue };
            let Ok(t) = parse_id(target) else { continue };
            if !inside.contains(&t) || anchors.iter().any(|a| &a.id == target) {
                continue;
            }
            if let Some((x, y, _, _)) = graph.world_bounds(t) {
                anchors.push(ScrollAnchor { id: target.clone(), x: x - fx, y: y - fy });
            }
        }
    }
    Ok(PlayerFrame { name: node.name.clone(), w, h, hotspots, anchors })
}

/// Renders `frame` at `scale` as PNG bytes.
pub(crate) fn render_frame(graph: &SceneGraph, blobs: Option<BlobStore>, frame: NodeId, scale: f64) -> CommandResult<Vec<u8>> {
    if graph.get(frame).is_none_or(|n| !n.kind.is_container()) {
        return Err(failed("not a frame"));
    }
    let scale = if scale.is_finite() { scale.clamp(0.1, 4.0) } else { 1.0 };
    let image = render_to_rgba_with_blobs(graph, &ExportTarget::Nodes(vec![frame]), scale, blobs).map_err(failed)?;
    encode_png(&image).map_err(failed)
}

/// Hotspots and size of a frame, for the prototype player.
#[tauri::command]
#[specta::specta]
pub fn player_hotspots(state: State<'_, AppState>, frame_id: NodeIdString) -> CommandResult<PlayerFrame> {
    let id = parse_id(&frame_id)?;
    let guard = lock_session(&state);
    let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
    frame_hotspots(&session.graph, id)
}

/// Renders a frame as a PNG at `scale` pixels per unit (1 to 4 is typical). Fails if no GPU is available.
#[tauri::command]
#[specta::specta]
pub async fn render_frame_png(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: NodeIdString,
    scale: f64,
) -> CommandResult<tauri::ipc::Response> {
    let id = parse_id(&id)?;
    if let Some(render) = app.try_state::<crate::render::RenderState>() {
        let err = render.gpu_error.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(e) = err {
            return Err(failed(format!("GPU unavailable: {}", e.message)));
        }
    }
    let (graph, blobs) = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        (session.graph.clone(), session.blobs().clone())
    };
    let bytes = tauri::async_runtime::spawn_blocking(move || render_frame(&graph, Some(blobs), id, scale))
        .await
        .map_err(failed)??;
    Ok(tauri::ipc::Response::new(bytes))
}

/// Whether `url` may be opened in the system browser or mail client.
pub(crate) fn is_openable_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let scheme_ok = lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:");
    scheme_ok && url.len() <= 2048 && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Opens an http, https or mailto link with the system handler.
#[tauri::command]
#[specta::specta]
pub fn open_url(url: String) -> CommandResult<()> {
    if !is_openable_url(&url) {
        return Err(failed("only http, https and mailto links can be opened"));
    }
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", &url]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(&url);
        c
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(&url);
        c
    };
    cmd.spawn().map(|_| ()).map_err(|e| failed(format!("could not open link: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prototype::{ActionInfo, DirectionInfo, EasingInfo, TransitionInfo, TransitionKindInfo, TriggerInfo};
    use stratum_core::scene::{NodeData, Op, PropPatch};

    fn nav(target: u128) -> InteractionInfo {
        InteractionInfo {
            id: "i".into(),
            trigger: TriggerInfo::OnClick,
            action: ActionInfo::Navigate { target: format_id(NodeId(target)) },
            transition: TransitionInfo { kind: TransitionKindInfo::Push { dir: DirectionInfo::Left }, duration_ms: 100, easing: EasingInfo::Linear },
        }
    }

    fn add(g: &mut SceneGraph, id: u128, kind: NodeKind, parent: u128, b: (f64, f64, f64, f64)) {
        let node = NodeData::new(NodeId(id), kind, b.0, b.1, b.2, b.3);
        let index = g.children(NodeId(parent)).len();
        g.apply(Op::Create { node, parent: NodeId(parent), index }).unwrap();
    }

    fn set_interactions(g: &mut SceneGraph, id: u128, list: Vec<InteractionInfo>) {
        let next = list.iter().map(crate::prototype::interaction_from).collect::<CommandResult<Vec<_>>>().unwrap();
        g.apply(Op::SetProps { id: NodeId(id), props: PropPatch { interactions: Some(next), ..Default::default() } }).unwrap();
    }

    fn graph() -> SceneGraph {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Frame, 0, (100.0, 200.0, 300.0, 400.0));
        add(&mut g, 2, NodeKind::Frame, 0, (600.0, 0.0, 100.0, 100.0));
        add(&mut g, 3, NodeKind::Rectangle, 1, (10.0, 30.0, 50.0, 20.0));
        add(&mut g, 4, NodeKind::Rectangle, 1, (20.0, 300.0, 10.0, 10.0));
        add(&mut g, 5, NodeKind::Rectangle, 1, (-100.0, -200.0, 10.0, 10.0));
        set_interactions(&mut g, 3, vec![nav(2)]);
        set_interactions(&mut g, 5, vec![nav(2)]);
        g
    }

    #[test]
    fn hotspots_are_relative_to_the_frame() {
        let g = graph();
        let f = frame_hotspots(&g, NodeId(1)).unwrap();
        assert_eq!((f.w, f.h), (300.0, 400.0));
        let ids: Vec<_> = f.hotspots.iter().map(|h| h.id.clone()).collect();
        assert_eq!(ids, vec![format_id(NodeId(3)), format_id(NodeId(5))]);
        let h = &f.hotspots[0];
        assert_eq!((h.x, h.y, h.w, h.h), (10.0, 30.0, 50.0, 20.0));
        assert_eq!(f.hotspots[1].x, -100.0, "overflowing children keep their negative offset");
        assert!(frame_hotspots(&g, NodeId(3)).is_err(), "not a frame");
        assert!(frame_hotspots(&g, NodeId(99)).is_err());
    }

    #[test]
    fn frame_itself_and_scroll_anchors_are_reported() {
        let mut g = graph();
        let scroll = InteractionInfo { action: ActionInfo::ScrollTo { target: format_id(NodeId(4)) }, ..nav(2) };
        set_interactions(&mut g, 1, vec![scroll]);
        let f = frame_hotspots(&g, NodeId(1)).unwrap();
        assert_eq!(f.hotspots[0].id, format_id(NodeId(1)));
        assert_eq!((f.hotspots[0].x, f.hotspots[0].y), (0.0, 0.0));
        assert_eq!(f.anchors, vec![ScrollAnchor { id: format_id(NodeId(4)), x: 20.0, y: 300.0 }]);
    }

    #[test]
    fn url_validation() {
        assert!(is_openable_url("https://example.com/a?b=1&c=2"));
        assert!(is_openable_url("mailto:a@b.co"));
        assert!(is_openable_url("HTTP://x.y"));
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "ftp://x", "https://a b", "https://a\nb", "calc.exe", ""] {
            assert!(!is_openable_url(bad), "{bad}");
        }
        assert!(open_url("file:///c:/x".into()).is_err());
    }

    #[test]
    fn render_frame_png_has_scaled_size() {
        if stratum_render::GpuContext::new_headless().is_err() {
            eprintln!("skipping GPU test: no GPU");
            return;
        }
        let g = graph();
        let png = render_frame(&g, None, NodeId(1), 2.0).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
        assert_eq!((w, h), (600, 800));
        assert!(render_frame(&g, None, NodeId(3), 1.0).is_err());
    }
}
