//! Prototype data: node interactions, flows and prototype settings.
//!
//! Interactions live on nodes and flows/device/background on the scene root, so every change goes
//! through the normal `Op` path: undoable, autosaved and written to the `.stratum` file. Edits
//! replace the whole list (interactions) or the whole settings value (see `PropPatch`).

use serde::{Deserialize, Serialize};
use specta::Type;
use stratum_core::scene::{
    Action, Device, Direction, Easing, Flow, Interaction, NodeId, Op, PropPatch, PrototypeSettings, SceneGraph, Transition,
    TransitionKind, Trigger,
};
#[cfg(test)]
use stratum_core::scene::NodeKind;
use tauri::{AppHandle, State};

use crate::commands::{apply_edit, failed, format_id, lock_session, parse_id, AppState, CommandResult, NodeIdString};
use crate::page::{color_hex, parse_color};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TriggerInfo {
    OnClick,
    OnHover,
    WhilePressing,
    AfterDelay { ms: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ActionInfo {
    Navigate { target: NodeIdString },
    Back,
    OpenUrl { url: String },
    ScrollTo { target: NodeIdString },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum DirectionInfo {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TransitionKindInfo {
    Instant,
    Dissolve,
    SlideIn { dir: DirectionInfo },
    SlideOut { dir: DirectionInfo },
    Push { dir: DirectionInfo },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum EasingInfo {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct TransitionInfo {
    pub kind: TransitionKindInfo,
    /// 0 to 60000.
    pub duration_ms: u32,
    pub easing: EasingInfo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct InteractionInfo {
    /// Unique among the interactions of one node.
    pub id: String,
    pub trigger: TriggerInfo,
    pub action: ActionInfo,
    pub transition: TransitionInfo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowInfo {
    pub id: String,
    pub name: String,
    /// The starting frame.
    pub start: NodeIdString,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct DeviceInfo {
    pub preset: String,
    pub w: f64,
    pub h: f64,
}

/// Prototype settings as sent to the frontend.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct PrototypeInfo {
    pub flows: Vec<FlowInfo>,
    pub device: Option<DeviceInfo>,
    /// Player background as `#rrggbb`.
    pub background: String,
}

/// Partial update of the prototype settings. Absent fields stay unchanged.
#[derive(Debug, Clone, Default, Deserialize, Type)]
pub struct PrototypePatch {
    /// Replaces the whole flow list.
    pub flows: Option<Vec<FlowInfo>>,
    pub device: Option<DeviceInfo>,
    /// Removes the device (a `device` in the same patch is ignored).
    pub clear_device: Option<bool>,
    /// `#rrggbb`.
    pub background: Option<String>,
}

fn dir_to(d: DirectionInfo) -> Direction {
    match d {
        DirectionInfo::Left => Direction::Left,
        DirectionInfo::Right => Direction::Right,
        DirectionInfo::Up => Direction::Up,
        DirectionInfo::Down => Direction::Down,
    }
}

fn dir_from(d: Direction) -> DirectionInfo {
    match d {
        Direction::Left => DirectionInfo::Left,
        Direction::Right => DirectionInfo::Right,
        Direction::Up => DirectionInfo::Up,
        Direction::Down => DirectionInfo::Down,
    }
}

pub(crate) fn interaction_info(i: &Interaction) -> InteractionInfo {
    let t = &i.transition;
    InteractionInfo {
        id: i.id.clone(),
        trigger: match i.trigger {
            Trigger::OnClick => TriggerInfo::OnClick,
            Trigger::OnHover => TriggerInfo::OnHover,
            Trigger::WhilePressing => TriggerInfo::WhilePressing,
            Trigger::AfterDelay { ms } => TriggerInfo::AfterDelay { ms },
        },
        action: match &i.action {
            Action::Navigate { target } => ActionInfo::Navigate { target: format_id(*target) },
            Action::Back => ActionInfo::Back,
            Action::OpenUrl { url } => ActionInfo::OpenUrl { url: url.clone() },
            Action::ScrollTo { target } => ActionInfo::ScrollTo { target: format_id(*target) },
        },
        transition: TransitionInfo {
            kind: match t.kind {
                TransitionKind::Instant => TransitionKindInfo::Instant,
                TransitionKind::Dissolve => TransitionKindInfo::Dissolve,
                TransitionKind::SlideIn { dir } => TransitionKindInfo::SlideIn { dir: dir_from(dir) },
                TransitionKind::SlideOut { dir } => TransitionKindInfo::SlideOut { dir: dir_from(dir) },
                TransitionKind::Push { dir } => TransitionKindInfo::Push { dir: dir_from(dir) },
            },
            duration_ms: t.duration_ms,
            easing: match t.easing {
                Easing::Linear => EasingInfo::Linear,
                Easing::EaseIn => EasingInfo::EaseIn,
                Easing::EaseOut => EasingInfo::EaseOut,
                Easing::EaseInOut => EasingInfo::EaseInOut,
            },
        },
    }
}

pub(crate) fn interaction_from(i: &InteractionInfo) -> CommandResult<Interaction> {
    Ok(Interaction {
        id: i.id.clone(),
        trigger: match i.trigger {
            TriggerInfo::OnClick => Trigger::OnClick,
            TriggerInfo::OnHover => Trigger::OnHover,
            TriggerInfo::WhilePressing => Trigger::WhilePressing,
            TriggerInfo::AfterDelay { ms } => Trigger::AfterDelay { ms },
        },
        action: match &i.action {
            ActionInfo::Navigate { target } => Action::Navigate { target: parse_id(target)? },
            ActionInfo::Back => Action::Back,
            ActionInfo::OpenUrl { url } => Action::OpenUrl { url: url.clone() },
            ActionInfo::ScrollTo { target } => Action::ScrollTo { target: parse_id(target)? },
        },
        transition: Transition {
            kind: match i.transition.kind {
                TransitionKindInfo::Instant => TransitionKind::Instant,
                TransitionKindInfo::Dissolve => TransitionKind::Dissolve,
                TransitionKindInfo::SlideIn { dir } => TransitionKind::SlideIn { dir: dir_to(dir) },
                TransitionKindInfo::SlideOut { dir } => TransitionKind::SlideOut { dir: dir_to(dir) },
                TransitionKindInfo::Push { dir } => TransitionKind::Push { dir: dir_to(dir) },
            },
            duration_ms: i.transition.duration_ms,
            easing: match i.transition.easing {
                EasingInfo::Linear => Easing::Linear,
                EasingInfo::EaseIn => Easing::EaseIn,
                EasingInfo::EaseOut => Easing::EaseOut,
                EasingInfo::EaseInOut => Easing::EaseInOut,
            },
        },
    })
}

pub(crate) fn prototype_info(p: &PrototypeSettings) -> PrototypeInfo {
    PrototypeInfo {
        flows: p.flows.iter().map(|f| FlowInfo { id: f.id.clone(), name: f.name.clone(), start: format_id(f.start) }).collect(),
        device: p.device.as_ref().map(|d| DeviceInfo { preset: d.preset.clone(), w: d.w, h: d.h }),
        background: color_hex(&p.background),
    }
}

/// The settings that result from applying `patch` to `current`, validated against `graph`.
pub(crate) fn merge_prototype(
    graph: &SceneGraph,
    current: &PrototypeSettings,
    patch: &PrototypePatch,
) -> CommandResult<PrototypeSettings> {
    let mut next = current.clone();
    if let Some(flows) = &patch.flows {
        next.flows = flows
            .iter()
            .map(|f| Ok(Flow { id: f.id.clone(), name: f.name.clone(), start: parse_id(&f.start)? }))
            .collect::<CommandResult<_>>()?;
    }
    if patch.clear_device == Some(true) {
        next.device = None;
    } else if let Some(d) = &patch.device {
        next.device = Some(Device { preset: d.preset.clone(), w: d.w, h: d.h });
    }
    if let Some(c) = &patch.background {
        next.background = parse_color(c)?;
    }
    graph.check_prototype_settings(&next).map_err(failed)?;
    Ok(next)
}

/// The op that replaces the interactions of `id`, or `None` if they would not change.
pub(crate) fn interactions_op(graph: &SceneGraph, id: NodeId, list: &[InteractionInfo]) -> CommandResult<Option<Op>> {
    let node = graph.get(id).ok_or_else(|| failed(format!("node `{}` does not exist", format_id(id))))?;
    if id == graph.root() {
        return Err(failed("the page itself cannot have interactions"));
    }
    let next = list.iter().map(interaction_from).collect::<CommandResult<Vec<_>>>()?;
    graph.check_interactions(&next).map_err(failed)?;
    if next == node.interactions {
        return Ok(None);
    }
    Ok(Some(Op::SetProps { id, props: PropPatch { interactions: Some(next), ..Default::default() } }))
}

#[tauri::command]
#[specta::specta]
pub fn get_interactions(state: State<'_, AppState>, id: NodeIdString) -> CommandResult<Vec<InteractionInfo>> {
    let id = parse_id(&id)?;
    let guard = lock_session(&state);
    let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
    let node = session.graph.get(id).ok_or_else(|| failed("node does not exist"))?;
    Ok(node.interactions.iter().map(interaction_info).collect())
}

/// Replaces the interactions of a node as one undoable edit. A list that changes nothing is not recorded.
#[tauri::command]
#[specta::specta]
pub fn set_interactions(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdString,
    interactions: Vec<InteractionInfo>,
) -> CommandResult<()> {
    let node = parse_id(&id)?;
    let op = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        interactions_op(&session.graph, node, &interactions)?
    };
    match op {
        Some(op) => apply_edit(&app, &state, op, vec![id]),
        None => Ok(()),
    }
}

#[tauri::command]
#[specta::specta]
pub fn get_prototype(state: State<'_, AppState>) -> CommandResult<PrototypeInfo> {
    let guard = lock_session(&state);
    let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
    Ok(prototype_info(session.graph.prototype_settings()))
}

/// Updates flows, device and background as one undoable edit. A patch that changes nothing is not recorded.
#[tauri::command]
#[specta::specta]
pub fn set_prototype(app: AppHandle, state: State<'_, AppState>, patch: PrototypePatch) -> CommandResult<PrototypeInfo> {
    let (root, current, next) = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        let current = session.graph.prototype_settings().clone();
        let next = merge_prototype(&session.graph, &current, &patch)?;
        (session.graph.root(), current, next)
    };
    if next != current {
        let op = Op::SetProps { id: root, props: PropPatch { prototype: Some(next.clone()), ..Default::default() } };
        apply_edit(&app, &state, op, vec![format_id(root)])?;
    }
    Ok(prototype_info(&next))
}

/// An interaction arrow: `target` is the frame a Navigate action opens, with its world bounds.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct OverlayLink {
    pub id: String,
    pub target: NodeIdString,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A node that has at least one navigation arrow, with its world bounds.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct OverlayNode {
    pub id: NodeIdString,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub links: Vec<OverlayLink>,
}

/// A flow with the world bounds of its starting frame.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct OverlayFlow {
    pub id: String,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Everything the canvas needs to draw prototype connections, in world space.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct PrototypeOverlay {
    pub nodes: Vec<OverlayNode>,
    pub flows: Vec<OverlayFlow>,
}

/// Navigate interactions with an existing target, and flows with an existing start frame.
pub(crate) fn overlay_of(graph: &SceneGraph) -> PrototypeOverlay {
    let mut nodes = Vec::new();
    let mut stack = vec![graph.root()];
    while let Some(id) = stack.pop() {
        stack.extend(graph.children(id).iter().rev().copied());
        let Some(node) = graph.get(id) else { continue };
        let links: Vec<OverlayLink> = node
            .interactions
            .iter()
            .filter_map(|i| {
                let Action::Navigate { target } = &i.action else { return None };
                let (x, y, w, h) = graph.world_bounds(*target)?;
                Some(OverlayLink { id: i.id.clone(), target: format_id(*target), x, y, w, h })
            })
            .collect();
        if links.is_empty() {
            continue;
        }
        if let Some((x, y, w, h)) = graph.world_bounds(id) {
            nodes.push(OverlayNode { id: format_id(id), x, y, w, h, links });
        }
    }
    let flows = graph
        .prototype_settings()
        .flows
        .iter()
        .filter_map(|f| {
            let (x, y, w, h) = graph.world_bounds(f.start)?;
            Some(OverlayFlow { id: f.id.clone(), name: f.name.clone(), x, y, w, h })
        })
        .collect();
    PrototypeOverlay { nodes, flows }
}

/// The topmost visible top-level frame containing the point, skipping the frame that holds `exclude`.
pub(crate) fn frame_at_point(graph: &SceneGraph, x: f64, y: f64, exclude: Option<NodeId>) -> Option<NodeId> {
    let root = graph.root();
    let skip = exclude.and_then(|mut cur| loop {
        match graph.parent(cur) {
            Some(p) if p == root => break Some(cur),
            Some(p) => cur = p,
            None => break None,
        }
    });
    graph.children(root).iter().rev().copied().find(|&id| {
        let Some(n) = graph.get(id) else { return false };
        if !n.kind.is_container() || !n.visible || Some(id) == skip {
            return false;
        }
        graph.world_bounds(id).is_some_and(|(fx, fy, w, h)| x >= fx && x <= fx + w && y >= fy && y <= fy + h)
    })
}

/// Connection data for the Prototype overlay, fetched in one call.
#[tauri::command]
#[specta::specta]
pub fn prototype_overlay(state: State<'_, AppState>) -> CommandResult<PrototypeOverlay> {
    let guard = lock_session(&state);
    let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
    Ok(overlay_of(&session.graph))
}

/// The topmost top-level frame at a world point, without changing the selection. `exclude` is the
/// connection source; the frame that contains it is skipped.
#[tauri::command]
#[specta::specta]
pub fn frame_at(state: State<'_, AppState>, x: f64, y: f64, exclude: Option<NodeIdString>) -> CommandResult<Option<NodeIdString>> {
    let exclude = exclude.map(|e| parse_id(&e)).transpose()?;
    let guard = lock_session(&state);
    let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
    Ok(frame_at_point(&session.graph, x, y, exclude).map(format_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use stratum_core::scene::NodeData;

    fn graph() -> SceneGraph {
        let mut g = SceneGraph::new(NodeId(0));
        for (i, kind) in [(1u128, NodeKind::Frame), (2, NodeKind::Rectangle)] {
            let node = NodeData::new(NodeId(i), kind, 0.0, 0.0, 10.0, 10.0);
            g.apply(Op::Create { node, parent: NodeId(0), index: (i - 1) as usize }).unwrap();
        }
        g
    }

    fn nav(id: &str, target: u128) -> InteractionInfo {
        InteractionInfo {
            id: id.into(),
            trigger: TriggerInfo::AfterDelay { ms: 100 },
            action: ActionInfo::Navigate { target: format_id(NodeId(target)) },
            transition: TransitionInfo {
                kind: TransitionKindInfo::Push { dir: DirectionInfo::Up },
                duration_ms: 200,
                easing: EasingInfo::EaseInOut,
            },
        }
    }

    #[test]
    fn interaction_edit_validates_and_undoes() {
        let mut g = graph();
        let before = g.clone();
        let op = interactions_op(&g, NodeId(2), &[nav("a", 1)]).unwrap().unwrap();
        let inv = g.apply(op).unwrap();
        let stored = &g.get(NodeId(2)).unwrap().interactions;
        assert_eq!(interaction_info(&stored[0]), nav("a", 1));
        assert_eq!(interactions_op(&g, NodeId(2), &[nav("a", 1)]).unwrap(), None, "no change, no edit");
        g.apply(inv).unwrap();
        assert_eq!(g, before);

        // Target is not a frame, missing, or the list is on the root.
        assert!(interactions_op(&g, NodeId(1), &[nav("a", 2)]).is_err());
        assert!(interactions_op(&g, NodeId(1), &[nav("a", 99)]).is_err());
        assert!(interactions_op(&g, NodeId(0), &[nav("a", 1)]).is_err());
        assert!(interactions_op(&g, NodeId(1), &[nav("a", 1), nav("a", 1)]).is_err());
    }

    #[test]
    fn prototype_patch_merges_and_validates() {
        let g = graph();
        let base = PrototypeSettings::default();
        let flow = |start: u128| FlowInfo { id: "f".into(), name: "Main".into(), start: format_id(NodeId(start)) };
        let patch = PrototypePatch {
            flows: Some(vec![flow(1)]),
            device: Some(DeviceInfo { preset: "Phone".into(), w: 390.0, h: 844.0 }),
            background: Some("#102030".into()),
            ..Default::default()
        };
        let next = merge_prototype(&g, &base, &patch).unwrap();
        let info = prototype_info(&next);
        assert_eq!((info.flows.len(), info.background.as_str()), (1, "#102030"));
        assert_eq!(info.device.as_ref().map(|d| d.w), Some(390.0));
        let cleared = merge_prototype(&g, &next, &PrototypePatch { clear_device: Some(true), ..Default::default() }).unwrap();
        assert!(cleared.device.is_none() && cleared.flows == next.flows);
        assert_eq!(merge_prototype(&g, &base, &PrototypePatch::default()).unwrap(), base);
        // A flow must start at an existing frame.
        for start in [2, 99, 0] {
            let bad = PrototypePatch { flows: Some(vec![flow(start)]), ..Default::default() };
            assert!(merge_prototype(&g, &base, &bad).is_err(), "start {start}");
        }
        assert!(merge_prototype(&g, &base, &PrototypePatch { background: Some("red".into()), ..Default::default() }).is_err());
    }

    #[test]
    fn overlay_lists_links_and_flows() {
        let mut g = graph();
        let flow = FlowInfo { id: "f".into(), name: "Main".into(), start: format_id(NodeId(1)) };
        let patch = PrototypePatch { flows: Some(vec![flow]), ..Default::default() };
        let next = merge_prototype(&g, g.prototype_settings(), &patch).unwrap();
        g.apply(Op::SetProps { id: NodeId(0), props: PropPatch { prototype: Some(next), ..Default::default() } }).unwrap();
        let op = interactions_op(&g, NodeId(2), &[nav("a", 1)]).unwrap().unwrap();
        g.apply(op).unwrap();
        let o = overlay_of(&g);
        assert_eq!(o.nodes.len(), 1);
        assert_eq!((o.nodes[0].id.as_str(), o.nodes[0].links[0].id.as_str(), o.nodes[0].links[0].target.as_str()), (format_id(NodeId(2)).as_str(), "a", format_id(NodeId(1)).as_str()));
        assert_eq!((o.nodes[0].links[0].w, o.flows.len(), o.flows[0].name.as_str()), (10.0, 1, "Main"));
    }

    #[test]
    fn frame_at_skips_source_frame_and_hidden() {
        let mut g = SceneGraph::new(NodeId(0));
        for (i, x) in [(1u128, 0.0), (2, 100.0)] {
            let node = NodeData::new(NodeId(i), NodeKind::Frame, x, 0.0, 50.0, 50.0);
            g.apply(Op::Create { node, parent: NodeId(0), index: (i - 1) as usize }).unwrap();
        }
        let child = NodeData::new(NodeId(3), NodeKind::Rectangle, 5.0, 5.0, 10.0, 10.0);
        g.apply(Op::Create { node: child, parent: NodeId(1), index: 0 }).unwrap();
        assert_eq!(frame_at_point(&g, 120.0, 10.0, Some(NodeId(3))), Some(NodeId(2)));
        assert_eq!(frame_at_point(&g, 10.0, 10.0, None), Some(NodeId(1)));
        assert_eq!(frame_at_point(&g, 10.0, 10.0, Some(NodeId(3))), None, "own frame excluded");
        assert_eq!(frame_at_point(&g, 75.0, 10.0, None), None);
        g.apply(Op::SetProps { id: NodeId(2), props: PropPatch { visible: Some(false), ..Default::default() } }).unwrap();
        assert_eq!(frame_at_point(&g, 120.0, 10.0, None), None);
    }
}