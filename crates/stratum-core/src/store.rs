//! Document_Store: SQLite (WAL) persistence for a scene graph and its edit history.
//!
//! Tables (see design.md):
//! - `meta(key, value)`: `schema_version`, `root`.
//! - `nodes(id, parent, sort_key, kind, x, y, w, h, props)`: `props` is JSON of the other properties.
//! - `history(seq, forward, inverse, undone)`: `forward`/`inverse` are JSON-encoded `Op`s.
//!
//! Every committed edit is queued to a persistence thread, which writes the node changes and the
//! history row in one transaction. A failed write is rolled back, reported through the error
//! handler, and the edit stays at the head of the queue until a retry succeeds.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::history::{History, HistoryEntry};
use crate::vector::{PathCmd, VectorPath};
use crate::scene::{
    Action, Device, Direction, Easing, Flow, Interaction, NodeData, NodeId, NodeKind, Op, PageSettings, Paint, PropPatch,
    PrototypeSettings, Rgba, SceneGraph, Stroke, TextAlign, TextProps, Transition, TransitionKind, Trigger,
};

/// Highest schema version this build can read and write.
pub const SCHEMA_VERSION: i64 = 1;

/// Interval at which the persistence thread retries a failed write.
const RETRY_INTERVAL: Duration = Duration::from_millis(250);

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    /// The database was written by a newer version of the app (requirement 10.7).
    NewerSchema { found: i64, supported: i64 },
    /// Stored data could not be decoded.
    Corrupt(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Sqlite(e) => write!(f, "database error: {e}"),
            StoreError::NewerSchema { found, supported } => write!(
                f,
                "document schema version {found} is newer than the supported version {supported}"
            ),
            StoreError::Corrupt(m) => write!(f, "corrupt document data: {m}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sqlite(e)
    }
}

/// A failed save, identifying the edit that could not be written (requirement 10.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveError {
    /// History sequence number of the edit that failed, if the failure belongs to one edit.
    pub seq: Option<u64>,
    pub message: String,
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.seq {
            Some(s) => write!(f, "failed to save edit #{s}: {}", self.message),
            None => write!(f, "failed to save: {}", self.message),
        }
    }
}

impl std::error::Error for SaveError {}

// ---------------------------------------------------------------------------------------------
// Edits
// ---------------------------------------------------------------------------------------------

/// A row of the `nodes` table.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeRow {
    pub data: NodeData,
    pub parent: Option<NodeId>,
    pub sort_key: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NodeChange {
    Upsert(NodeRow),
    Delete(NodeId),
}

/// One committed edit: the ops for the history row and the resulting node-table changes.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub forward: Op,
    pub inverse: Op,
    pub changes: Vec<NodeChange>,
}

fn collect_ids(op: &Op, ids: &mut BTreeSet<NodeId>, parents: &mut BTreeSet<NodeId>) {
    match op {
        Op::Create { node, parent, .. } => {
            ids.insert(node.id);
            parents.insert(*parent);
        }
        Op::Delete { id } | Op::SetProps { id, .. } | Op::Move { id, .. } | Op::Reorder { id, .. } => {
            ids.insert(*id);
        }
        Op::Reparent { id, new_parent, .. } => {
            ids.insert(*id);
            parents.insert(*new_parent);
        }
        Op::Batch(ops) => ops.iter().for_each(|o| collect_ids(o, ids, parents)),
    }
}

impl Edit {
    /// Builds the edit from the ops and the scene graph state *after* `forward` was applied.
    /// Rows are emitted for every touched node, and sibling order is rewritten for every
    /// container whose children may have changed.
    pub fn capture(graph: &SceneGraph, forward: Op, inverse: Op) -> Edit {
        let mut ids = BTreeSet::new();
        let mut parents = BTreeSet::new();
        collect_ids(&forward, &mut ids, &mut parents);
        collect_ids(&inverse, &mut ids, &mut parents);
        for id in &ids {
            if let Some(p) = graph.parent(*id) {
                parents.insert(p);
            }
        }
        let mut changes: BTreeMap<NodeId, NodeChange> = BTreeMap::new();
        for id in ids {
            if graph.contains(id) {
                changes.insert(id, NodeChange::Upsert(row_of(graph, id)));
            } else {
                changes.insert(id, NodeChange::Delete(id));
            }
        }
        for p in parents {
            for c in graph.children(p) {
                changes.insert(*c, NodeChange::Upsert(row_of(graph, *c)));
            }
        }
        Edit { forward, inverse, changes: changes.into_values().collect() }
    }
}

fn row_of(graph: &SceneGraph, id: NodeId) -> NodeRow {
    let parent = graph.parent(id);
    let sort_key = parent
        .and_then(|p| graph.children(p).iter().position(|c| *c == id))
        .unwrap_or(0) as i64;
    NodeRow { data: graph.get(id).expect("node exists").clone(), parent, sort_key }
}

// ---------------------------------------------------------------------------------------------
// JSON encoding of nodes and ops
// ---------------------------------------------------------------------------------------------

fn corrupt<T>(msg: impl Into<String>) -> Result<T, StoreError> {
    Err(StoreError::Corrupt(msg.into()))
}

fn id_to_hex(id: NodeId) -> String {
    format!("{:032x}", id.0)
}

fn id_from_value(v: &Value) -> Result<NodeId, StoreError> {
    let s = v.as_str().ok_or_else(|| StoreError::Corrupt("node id is not a string".into()))?;
    u128::from_str_radix(s, 16).map(NodeId).map_err(|_| StoreError::Corrupt(format!("bad node id {s:?}")))
}

fn kind_name(k: NodeKind) -> &'static str {
    match k {
        NodeKind::Frame => "frame",
        NodeKind::Rectangle => "rectangle",
        NodeKind::Ellipse => "ellipse",
        NodeKind::Text => "text",
        NodeKind::Line => "line",
        NodeKind::Arrow => "arrow",
        NodeKind::Polygon => "polygon",
        NodeKind::Star => "star",
        NodeKind::Vector => "vector",
    }
}

pub(crate) fn kind_from_name(s: &str) -> Result<NodeKind, StoreError> {
    Ok(match s {
        "frame" => NodeKind::Frame,
        "rectangle" => NodeKind::Rectangle,
        "ellipse" => NodeKind::Ellipse,
        "text" => NodeKind::Text,
        "line" => NodeKind::Line,
        "arrow" => NodeKind::Arrow,
        "polygon" => NodeKind::Polygon,
        "star" => NodeKind::Star,
        "vector" => NodeKind::Vector,
        other => return corrupt(format!("unknown node kind {other:?}")),
    })
}

fn paint_to_json(p: &Paint) -> Value {
    match p {
        Paint::Solid(c) => json!({"t": "solid", "r": c.r, "g": c.g, "b": c.b, "a": c.a}),
        Paint::Image { hash } => json!({"t": "image", "hash": hash}),
    }
}

fn f64_of(v: &Value, key: &str) -> Result<f64, StoreError> {
    v.get(key).and_then(Value::as_f64).ok_or_else(|| StoreError::Corrupt(format!("missing number {key:?}")))
}

fn str_of<'a>(v: &'a Value, key: &str) -> Result<&'a str, StoreError> {
    v.get(key).and_then(Value::as_str).ok_or_else(|| StoreError::Corrupt(format!("missing string {key:?}")))
}

fn bool_of(v: &Value, key: &str) -> Result<bool, StoreError> {
    v.get(key).and_then(Value::as_bool).ok_or_else(|| StoreError::Corrupt(format!("missing bool {key:?}")))
}

fn paint_from_json(v: &Value) -> Result<Paint, StoreError> {
    match str_of(v, "t")? {
        "solid" => Ok(Paint::Solid(Rgba {
            r: f64_of(v, "r")?,
            g: f64_of(v, "g")?,
            b: f64_of(v, "b")?,
            a: f64_of(v, "a")?,
        })),
        "image" => Ok(Paint::Image { hash: str_of(v, "hash")?.to_string() }),
        other => corrupt(format!("unknown paint type {other:?}")),
    }
}

fn stroke_to_json(s: &Stroke) -> Value {
    json!({"paint": paint_to_json(&s.paint), "width": s.width})
}

fn stroke_from_json(v: &Value) -> Result<Stroke, StoreError> {
    let paint = v.get("paint").ok_or_else(|| StoreError::Corrupt("stroke without paint".into()))?;
    Ok(Stroke { paint: paint_from_json(paint)?, width: f64_of(v, "width")? })
}

fn text_to_json(t: &TextProps) -> Value {
    let align = match t.align {
        TextAlign::Left => "left",
        TextAlign::Center => "center",
        TextAlign::Right => "right",
    };
    json!({
        "string": t.string, "family": t.family, "size": t.size, "weight": t.weight,
        "line_height": t.line_height, "letter_spacing": t.letter_spacing, "align": align,
        "auto_width": t.auto_width,
    })
}

fn text_from_json(v: &Value) -> Result<TextProps, StoreError> {
    let align = match str_of(v, "align")? {
        "left" => TextAlign::Left,
        "center" => TextAlign::Center,
        "right" => TextAlign::Right,
        other => return corrupt(format!("unknown text align {other:?}")),
    };
    Ok(TextProps {
        string: str_of(v, "string")?.to_string(),
        family: str_of(v, "family")?.to_string(),
        size: f64_of(v, "size")?,
        weight: u16::try_from(v.get("weight").and_then(Value::as_u64).unwrap_or(u64::MAX))
            .map_err(|_| StoreError::Corrupt("bad text weight".into()))?,
        line_height: f64_of(v, "line_height")?,
        letter_spacing: f64_of(v, "letter_spacing")?,
        align,
        // Absent in files written before auto-width existed.
        auto_width: v.get("auto_width").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn vec_from_json<T>(v: &Value, key: &str, f: fn(&Value) -> Result<T, StoreError>) -> Result<Vec<T>, StoreError> {
    v.get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| StoreError::Corrupt(format!("missing array {key:?}")))?
        .iter()
        .map(f)
        .collect()
}

fn page_to_json(p: &PageSettings) -> Value {
    json!({
        "r": p.color.r, "g": p.color.g, "b": p.color.b,
        "opacity": p.opacity, "visible": p.visible, "show_in_exports": p.show_in_exports,
    })
}

/// Missing fields fall back to the defaults.
fn page_from_json(v: &Value) -> PageSettings {
    let def = PageSettings::default();
    let f = |k: &str, d: f64| v.get(k).and_then(Value::as_f64).unwrap_or(d);
    PageSettings {
        color: Rgba { r: f("r", def.color.r), g: f("g", def.color.g), b: f("b", def.color.b), a: 1.0 },
        opacity: f("opacity", def.opacity),
        visible: v.get("visible").and_then(Value::as_bool).unwrap_or(def.visible),
        show_in_exports: v.get("show_in_exports").and_then(Value::as_bool).unwrap_or(def.show_in_exports),
    }
}

fn interaction_to_json(i: &Interaction) -> Value {
    let action = match &i.action {
        Action::Navigate { target } => json!({"t": "navigate", "target": id_to_hex(*target)}),
        Action::Back => json!({"t": "back"}),
        Action::OpenUrl { url } => json!({"t": "open_url", "url": url}),
        Action::ScrollTo { target } => json!({"t": "scroll_to", "target": id_to_hex(*target)}),
    };
    let trigger = match i.trigger {
        Trigger::OnClick => json!({"t": "on_click"}),
        Trigger::OnHover => json!({"t": "on_hover"}),
        Trigger::WhilePressing => json!({"t": "while_pressing"}),
        Trigger::AfterDelay { ms } => json!({"t": "after_delay", "ms": ms}),
    };
    let tr = &i.transition;
    json!({
        "id": i.id, "action": action, "trigger": trigger,
        "transition": {
            "kind": tr.kind.name(), "dir": tr.kind.direction().map(|d| d.name()),
            "duration_ms": tr.duration_ms, "easing": tr.easing.name(),
        },
    })
}

fn ms_of(v: &Value, key: &str) -> Result<u32, StoreError> {
    v.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| StoreError::Corrupt(format!("missing milliseconds {key:?}")))
}

fn interaction_from_json(v: &Value) -> Result<Interaction, StoreError> {
    let target = |a: &Value| id_from_value(a.get("target").unwrap_or(&Value::Null));
    let a = v.get("action").ok_or_else(|| StoreError::Corrupt("interaction without action".into()))?;
    let action = match str_of(a, "t")? {
        "navigate" => Action::Navigate { target: target(a)? },
        "scroll_to" => Action::ScrollTo { target: target(a)? },
        "back" => Action::Back,
        "open_url" => Action::OpenUrl { url: str_of(a, "url")?.to_string() },
        other => return corrupt(format!("unknown action {other:?}")),
    };
    let trigger = match v.get("trigger") {
        None => Trigger::default(),
        Some(t) => match str_of(t, "t")? {
            "on_click" => Trigger::OnClick,
            "on_hover" => Trigger::OnHover,
            "while_pressing" => Trigger::WhilePressing,
            "after_delay" => Trigger::AfterDelay { ms: ms_of(t, "ms")? },
            other => return corrupt(format!("unknown trigger {other:?}")),
        },
    };
    let transition = match v.get("transition") {
        None => Transition::default(),
        Some(t) => {
            let dir = match t.get("dir").and_then(Value::as_str) {
                Some(d) => Some(Direction::from_name(d).ok_or_else(|| StoreError::Corrupt(format!("unknown direction {d:?}")))?),
                None => None,
            };
            let kind = str_of(t, "kind")?;
            let easing = str_of(t, "easing")?;
            Transition {
                kind: TransitionKind::from_name(kind, dir).ok_or_else(|| StoreError::Corrupt(format!("bad transition {kind:?}")))?,
                duration_ms: ms_of(t, "duration_ms")?,
                easing: Easing::from_name(easing).ok_or_else(|| StoreError::Corrupt(format!("unknown easing {easing:?}")))?,
            }
        }
    };
    Ok(Interaction { id: str_of(v, "id")?.to_string(), trigger, action, transition })
}

fn prototype_to_json(p: &PrototypeSettings) -> Value {
    json!({
        "flows": p.flows.iter().map(|f| json!({"id": f.id, "name": f.name, "start": id_to_hex(f.start)})).collect::<Vec<_>>(),
        "device": p.device.as_ref().map(|d| json!({"preset": d.preset, "w": d.w, "h": d.h})),
        "r": p.background.r, "g": p.background.g, "b": p.background.b,
    })
}

/// Missing fields fall back to the defaults.
fn prototype_from_json(v: &Value) -> Result<PrototypeSettings, StoreError> {
    let def = PrototypeSettings::default();
    let f = |k: &str, d: f64| v.get(k).and_then(Value::as_f64).unwrap_or(d);
    let flows = match v.get("flows") {
        None | Some(Value::Null) => Vec::new(),
        Some(_) => vec_from_json(v, "flows", |f| {
            Ok(Flow {
                id: str_of(f, "id")?.to_string(),
                name: str_of(f, "name")?.to_string(),
                start: id_from_value(f.get("start").unwrap_or(&Value::Null))?,
            })
        })?,
    };
    let device = match v.get("device") {
        None | Some(Value::Null) => None,
        Some(d) => Some(Device { preset: str_of(d, "preset")?.to_string(), w: f64_of(d, "w")?, h: f64_of(d, "h")? }),
    };
    Ok(PrototypeSettings {
        flows,
        device,
        background: Rgba { r: f("r", def.background.r), g: f("g", def.background.g), b: f("b", def.background.b), a: 1.0 },
    })
}

fn pt_json(p: (f64, f64)) -> Value {
    json!([p.0, p.1])
}

fn pt_from_json(v: &Value) -> Result<(f64, f64), StoreError> {
    match v.as_array().map(Vec::as_slice) {
        Some([x, y]) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => Ok((x, y)),
            _ => corrupt("path point is not a pair of numbers"),
        },
        _ => corrupt("path point is not a pair"),
    }
}

fn path_to_json(p: &VectorPath) -> Value {
    let cmds: Vec<Value> = p
        .cmds
        .iter()
        .map(|c| match *c {
            PathCmd::MoveTo(a) => json!({"c": "M", "p": [pt_json(a)]}),
            PathCmd::LineTo(a) => json!({"c": "L", "p": [pt_json(a)]}),
            PathCmd::CubicTo(a, b, e) => json!({"c": "C", "p": [pt_json(a), pt_json(b), pt_json(e)]}),
            PathCmd::Close => json!({"c": "Z", "p": []}),
        })
        .collect();
    json!({"cmds": cmds, "w": p.width, "h": p.height})
}

/// Decodes and validates a path, so a damaged store cannot put an invalid path in the graph.
fn path_from_json(v: &Value) -> Result<VectorPath, StoreError> {
    let cmds = v
        .get("cmds")
        .and_then(Value::as_array)
        .ok_or_else(|| StoreError::Corrupt("path without cmds".into()))?
        .iter()
        .map(|c| {
            let pts = c.get("p").and_then(Value::as_array).ok_or_else(|| StoreError::Corrupt("path command without points".into()))?;
            let pts = pts.iter().map(pt_from_json).collect::<Result<Vec<_>, _>>()?;
            match (str_of(c, "c")?, pts.as_slice()) {
                ("M", [a]) => Ok(PathCmd::MoveTo(*a)),
                ("L", [a]) => Ok(PathCmd::LineTo(*a)),
                ("C", [a, b, e]) => Ok(PathCmd::CubicTo(*a, *b, *e)),
                ("Z", []) => Ok(PathCmd::Close),
                (other, _) => corrupt(format!("bad path command {other:?}")),
            }
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    let path = VectorPath { cmds, width: f64_of(v, "w")?, height: f64_of(v, "h")? };
    path.validate().map_err(StoreError::Corrupt)?;
    Ok(path)
}

/// JSON of the properties that have no dedicated column.
fn props_to_json(d: &NodeData) -> Value {
    let mut v = json!({
        "name": d.name,
        "visible": d.visible,
        "locked": d.locked,
        "opacity": d.opacity,
        "fills": d.fills.iter().map(paint_to_json).collect::<Vec<_>>(),
        "strokes": d.strokes.iter().map(stroke_to_json).collect::<Vec<_>>(),
        "corner_radius": d.corner_radius,
        "text": d.text.as_ref().map(text_to_json),
        "point_count": d.point_count,
        "inner_ratio": d.inner_ratio,
        "flip": d.flip,
    });
    if let Some(p) = &d.path {
        v["path"] = path_to_json(p);
    }
    // Only written when non-default, so older stores and ordinary nodes carry no page data.
    if d.page != PageSettings::default() {
        v["page"] = page_to_json(&d.page);
    }
    if !d.interactions.is_empty() {
        v["interactions"] = d.interactions.iter().map(interaction_to_json).collect();
    }
    if d.prototype != PrototypeSettings::default() {
        v["prototype"] = prototype_to_json(&d.prototype);
    }
    v
}

fn node_from_parts(
    id: NodeId,
    kind: NodeKind,
    (x, y, w, h): (f64, f64, f64, f64),
    props: &Value,
) -> Result<NodeData, StoreError> {
    let text = match props.get("text") {
        Some(Value::Null) | None => None,
        Some(t) => Some(text_from_json(t)?),
    };
    Ok(NodeData {
        id,
        name: str_of(props, "name")?.to_string(),
        kind,
        x,
        y,
        w,
        h,
        visible: bool_of(props, "visible")?,
        locked: bool_of(props, "locked")?,
        opacity: f64_of(props, "opacity")?,
        fills: vec_from_json(props, "fills", paint_from_json)?,
        strokes: vec_from_json(props, "strokes", stroke_from_json)?,
        corner_radius: f64_of(props, "corner_radius")?,
        text,
        // Optional so stores written before these shapes existed still load.
        point_count: props
            .get("point_count")
            .and_then(Value::as_u64)
            .map_or_else(|| crate::shape::default_point_count(kind), |n| n as u32),
        inner_ratio: props.get("inner_ratio").and_then(Value::as_f64).unwrap_or(crate::shape::DEFAULT_INNER_RATIO),
        flip: props.get("flip").and_then(Value::as_bool).unwrap_or(false),
        // Absent for every kind but vectors (and in stores written before vectors existed).
        path: match props.get("path") {
            Some(Value::Null) | None => None,
            Some(p) => Some(path_from_json(p)?),
        },
        page: props.get("page").map(page_from_json).unwrap_or_default(),
        // Absent in stores written before prototyping existed.
        interactions: match props.get("interactions") {
            None | Some(Value::Null) => Vec::new(),
            Some(_) => vec_from_json(props, "interactions", interaction_from_json)?,
        },
        prototype: props.get("prototype").map(prototype_from_json).transpose()?.unwrap_or_default(),
    })
}

fn node_to_json(d: &NodeData) -> Value {
    json!({
        "id": id_to_hex(d.id), "kind": kind_name(d.kind),
        "x": d.x, "y": d.y, "w": d.w, "h": d.h, "props": props_to_json(d),
    })
}

fn node_from_json(v: &Value) -> Result<NodeData, StoreError> {
    let id = id_from_value(v.get("id").unwrap_or(&Value::Null))?;
    let props = v.get("props").ok_or_else(|| StoreError::Corrupt("node without props".into()))?;
    node_from_parts(
        id,
        kind_from_name(str_of(v, "kind")?)?,
        (f64_of(v, "x")?, f64_of(v, "y")?, f64_of(v, "w")?, f64_of(v, "h")?),
        props,
    )
}

fn patch_to_json(p: &PropPatch) -> Value {
    let mut m = Map::new();
    if let Some(v) = &p.name { m.insert("name".into(), json!(v)); }
    if let Some(v) = p.x { m.insert("x".into(), json!(v)); }
    if let Some(v) = p.y { m.insert("y".into(), json!(v)); }
    if let Some(v) = p.w { m.insert("w".into(), json!(v)); }
    if let Some(v) = p.h { m.insert("h".into(), json!(v)); }
    if let Some(v) = p.visible { m.insert("visible".into(), json!(v)); }
    if let Some(v) = p.locked { m.insert("locked".into(), json!(v)); }
    if let Some(v) = p.opacity { m.insert("opacity".into(), json!(v)); }
    if let Some(v) = &p.fills {
        m.insert("fills".into(), Value::Array(v.iter().map(paint_to_json).collect()));
    }
    if let Some(v) = &p.strokes {
        m.insert("strokes".into(), Value::Array(v.iter().map(stroke_to_json).collect()));
    }
    if let Some(v) = p.corner_radius { m.insert("corner_radius".into(), json!(v)); }
    if let Some(v) = p.point_count { m.insert("point_count".into(), json!(v)); }
    if let Some(v) = p.inner_ratio { m.insert("inner_ratio".into(), json!(v)); }
    if let Some(v) = &p.path { m.insert("path".into(), path_to_json(v)); }
    if let Some(v) = &p.page { m.insert("page".into(), page_to_json(v)); }
    if let Some(v) = &p.interactions {
        m.insert("interactions".into(), Value::Array(v.iter().map(interaction_to_json).collect()));
    }
    if let Some(v) = &p.prototype { m.insert("prototype".into(), prototype_to_json(v)); }
    if let Some(v) = &p.text {
        m.insert("text".into(), v.as_ref().map_or(Value::Null, text_to_json));
    }
    Value::Object(m)
}

fn patch_from_json(v: &Value) -> Result<PropPatch, StoreError> {
    let opt_f64 = |k: &str| v.get(k).map(|_| f64_of(v, k)).transpose();
    let opt_bool = |k: &str| v.get(k).map(|_| bool_of(v, k)).transpose();
    Ok(PropPatch {
        name: v.get("name").map(|_| str_of(v, "name").map(str::to_string)).transpose()?,
        x: opt_f64("x")?,
        y: opt_f64("y")?,
        w: opt_f64("w")?,
        h: opt_f64("h")?,
        visible: opt_bool("visible")?,
        locked: opt_bool("locked")?,
        opacity: opt_f64("opacity")?,
        fills: v.get("fills").map(|_| vec_from_json(v, "fills", paint_from_json)).transpose()?,
        strokes: v.get("strokes").map(|_| vec_from_json(v, "strokes", stroke_from_json)).transpose()?,
        corner_radius: opt_f64("corner_radius")?,
        point_count: v.get("point_count").and_then(Value::as_u64).map(|n| n as u32),
        inner_ratio: opt_f64("inner_ratio")?,
        path: v.get("path").map(path_from_json).transpose()?,
        page: v.get("page").map(page_from_json),
        interactions: v.get("interactions").map(|_| vec_from_json(v, "interactions", interaction_from_json)).transpose()?,
        prototype: v.get("prototype").map(prototype_from_json).transpose()?,
        text: match v.get("text") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(t) => Some(Some(text_from_json(t)?)),
        },
    })
}

fn index_of(v: &Value, key: &str) -> Result<usize, StoreError> {
    v.get(key)
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .ok_or_else(|| StoreError::Corrupt(format!("missing index {key:?}")))
}

/// Encodes an op as JSON. Public so history persistence can reuse it.
pub fn op_to_json(op: &Op) -> Value {
    match op {
        Op::Create { node, parent, index } => {
            json!({"op": "create", "node": node_to_json(node), "parent": id_to_hex(*parent), "index": index})
        }
        Op::Delete { id } => json!({"op": "delete", "id": id_to_hex(*id)}),
        Op::SetProps { id, props } => json!({"op": "set_props", "id": id_to_hex(*id), "props": patch_to_json(props)}),
        Op::Move { id, dx, dy } => json!({"op": "move", "id": id_to_hex(*id), "dx": dx, "dy": dy}),
        Op::Reparent { id, new_parent, index } => json!({
            "op": "reparent", "id": id_to_hex(*id), "new_parent": id_to_hex(*new_parent), "index": index
        }),
        Op::Reorder { id, index } => json!({"op": "reorder", "id": id_to_hex(*id), "index": index}),
        Op::Batch(ops) => json!({"op": "batch", "ops": ops.iter().map(op_to_json).collect::<Vec<_>>()}),
    }
}

/// Decodes an op written by [`op_to_json`].
pub fn op_from_json(v: &Value) -> Result<Op, StoreError> {
    let id = || id_from_value(v.get("id").unwrap_or(&Value::Null));
    Ok(match str_of(v, "op")? {
        "create" => Op::Create {
            node: node_from_json(v.get("node").unwrap_or(&Value::Null))?,
            parent: id_from_value(v.get("parent").unwrap_or(&Value::Null))?,
            index: index_of(v, "index")?,
        },
        "delete" => Op::Delete { id: id()? },
        "set_props" => Op::SetProps { id: id()?, props: patch_from_json(v.get("props").unwrap_or(&Value::Null))? },
        "move" => Op::Move { id: id()?, dx: f64_of(v, "dx")?, dy: f64_of(v, "dy")? },
        "reparent" => Op::Reparent {
            id: id()?,
            new_parent: id_from_value(v.get("new_parent").unwrap_or(&Value::Null))?,
            index: index_of(v, "index")?,
        },
        "reorder" => Op::Reorder { id: id()?, index: index_of(v, "index")? },
        "batch" => Op::Batch(
            v.get("ops")
                .and_then(Value::as_array)
                .ok_or_else(|| StoreError::Corrupt("batch without ops".into()))?
                .iter()
                .map(op_from_json)
                .collect::<Result<_, _>>()?,
        ),
        other => return corrupt(format!("unknown op {other:?}")),
    })
}

/// Serializes an op to the bytes stored in the `history` table.
pub fn encode_op(op: &Op) -> Vec<u8> {
    serde_json::to_vec(&op_to_json(op)).expect("op JSON is serializable")
}

/// Parses bytes stored in the `history` table.
pub fn decode_op(bytes: &[u8]) -> Result<Op, StoreError> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| StoreError::Corrupt(e.to_string()))?;
    op_from_json(&v)
}

// ---------------------------------------------------------------------------------------------
// SQL
// ---------------------------------------------------------------------------------------------

const CREATE_TABLES: &str = "
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS nodes(
    id BLOB PRIMARY KEY,
    parent BLOB,
    sort_key INTEGER,
    kind TEXT,
    x REAL, y REAL, w REAL, h REAL,
    props TEXT
);
CREATE INDEX IF NOT EXISTS nodes_parent ON nodes(parent, sort_key);
CREATE TABLE IF NOT EXISTS history(
    seq INTEGER PRIMARY KEY,
    forward BLOB,
    inverse BLOB,
    undone INTEGER NOT NULL DEFAULT 0
);
";

fn id_blob(id: NodeId) -> [u8; 16] {
    id.0.to_be_bytes()
}

fn id_from_blob(b: &[u8]) -> Result<NodeId, StoreError> {
    let arr: [u8; 16] = b.try_into().map_err(|_| StoreError::Corrupt("node id blob is not 16 bytes".into()))?;
    Ok(NodeId(u128::from_be_bytes(arr)))
}

fn upsert_row(conn: &Connection, row: &NodeRow) -> rusqlite::Result<()> {
    let d = &row.data;
    let props = serde_json::to_string(&props_to_json(d)).expect("props JSON is serializable");
    conn.prepare_cached(
        "INSERT OR REPLACE INTO nodes(id, parent, sort_key, kind, x, y, w, h, props)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?
    .execute(params![
        id_blob(d.id),
        row.parent.map(id_blob),
        row.sort_key,
        kind_name(d.kind),
        d.x,
        d.y,
        d.w,
        d.h,
        props
    ])?;
    Ok(())
}

/// Reads the full data of one node from the `nodes` table (used by the paged scene loader).
pub(crate) fn read_node(conn: &Connection, id: NodeId) -> Result<Option<NodeData>, StoreError> {
    let row = conn
        .prepare_cached("SELECT kind, x, y, w, h, props FROM nodes WHERE id = ?1")?
        .query_row(params![id_blob(id)], |r| {
            Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?), r.get::<_, String>(5)?))
        })
        .optional()?;
    let Some((kind, bounds, props)) = row else { return Ok(None) };
    let props: Value = serde_json::from_str(&props).map_err(|e| StoreError::Corrupt(e.to_string()))?;
    node_from_parts(id, kind_from_name(&kind)?, bounds, &props).map(Some)
}

/// Decodes a node id stored as a 16-byte blob.
pub(crate) fn node_id_from_blob(b: &[u8]) -> Result<NodeId, StoreError> {
    id_from_blob(b)
}

fn set_meta(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)", params![key, value])?;
    Ok(())
}

fn get_meta(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| r.get(0)).optional()
}

/// Reads the schema version of an existing database without modifying it.
fn read_schema_version(conn: &Connection) -> Result<Option<i64>, StoreError> {
    let has_meta: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta')",
        [],
        |r| r.get(0),
    )?;
    if !has_meta {
        return Ok(None);
    }
    match get_meta(conn, "schema_version")? {
        None => Ok(None),
        Some(s) => s
            .parse::<i64>()
            .map(Some)
            .map_err(|_| StoreError::Corrupt(format!("bad schema_version {s:?}"))),
    }
}

// ---------------------------------------------------------------------------------------------
// Persistence thread
// ---------------------------------------------------------------------------------------------

/// How a queued edit changes the `history` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryAction {
    /// Append a new entry (discarding any undone entries).
    Append(u64),
    /// Node changes of an edit inside an open gesture: no history row yet, but the
    /// undone entries are discarded because `History::commit` clears redo.
    InGesture,
    /// Mark the newest not-undone entry as undone.
    Undo,
    /// Mark the most recently undone entry as not undone.
    Redo,
}

struct QueuedEdit {
    action: HistoryAction,
    edit: Edit,
}

impl QueuedEdit {
    fn seq(&self) -> Option<u64> {
        match self.action {
            HistoryAction::Append(s) => Some(s),
            _ => None,
        }
    }
}

enum Msg {
    Commit(QueuedEdit),
    /// Explicit retry request; failures are reported again.
    Retry,
    /// Flush the queue and report the outcome.
    Flush(Sender<Result<(), SaveError>>),
    Shutdown,
}

struct Shared {
    conn: Mutex<Connection>,
    next_seq: AtomicU64,
    /// Edits committed but not yet written.
    pending: AtomicUsize,
    /// Test hook: number of upcoming writes that fail after their statements ran.
    fail_writes: AtomicUsize,
}

fn lock(conn: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    conn.lock().unwrap_or_else(|p| p.into_inner())
}

fn write_edit(shared: &Shared, q: &QueuedEdit) -> Result<(), SaveError> {
    let fail = |e: rusqlite::Error| SaveError { seq: q.seq(), message: e.to_string() };
    let mut conn = lock(&shared.conn);
    let tx = conn.transaction().map_err(fail)?;
    for change in &q.edit.changes {
        match change {
            NodeChange::Upsert(row) => upsert_row(&tx, row).map_err(fail)?,
            NodeChange::Delete(id) => {
                tx.execute("DELETE FROM nodes WHERE id = ?1", params![id_blob(*id)]).map_err(fail)?;
            }
        }
    }
    match q.action {
        HistoryAction::Append(seq) => {
            // A new edit makes the undone entries unreachable (requirement 11.3).
            tx.execute("DELETE FROM history WHERE undone = 1", []).map_err(fail)?;
            tx.execute(
                "INSERT INTO history(seq, forward, inverse, undone) VALUES (?1, ?2, ?3, 0)",
                params![seq as i64, encode_op(&q.edit.forward), encode_op(&q.edit.inverse)],
            )
            .map_err(fail)?;
        }
        HistoryAction::InGesture => {
            tx.execute("DELETE FROM history WHERE undone = 1", []).map_err(fail)?;
        }
        HistoryAction::Undo => {
            tx.execute(
                "UPDATE history SET undone = 1 WHERE seq = (SELECT MAX(seq) FROM history WHERE undone = 0)",
                [],
            )
            .map_err(fail)?;
        }
        HistoryAction::Redo => {
            tx.execute(
                "UPDATE history SET undone = 0 WHERE seq = (SELECT MIN(seq) FROM history WHERE undone = 1)",
                [],
            )
            .map_err(fail)?;
        }
    }
    let injected = shared
        .fail_writes
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
        .is_ok();
    if injected {
        // Dropping the transaction rolls it back.
        return Err(SaveError { seq: q.seq(), message: "injected write failure".into() });
    }
    tx.commit().map_err(fail)
}

struct Worker {
    shared: Arc<Shared>,
    queue: VecDeque<QueuedEdit>,
    on_error: Box<dyn Fn(&SaveError) + Send>,
    /// True while a failure has been reported and not yet recovered from.
    reported: bool,
}

impl Worker {
    /// Writes queued edits in order. Stops at the first failure, leaving that edit queued.
    fn flush(&mut self, explicit: bool) -> Result<(), SaveError> {
        while let Some(front) = self.queue.front() {
            if let Err(e) = write_edit(&self.shared, front) {
                if explicit || !self.reported {
                    (self.on_error)(&e);
                }
                self.reported = true;
                return Err(e);
            }
            self.queue.pop_front();
            self.shared.pending.fetch_sub(1, Ordering::SeqCst);
        }
        self.reported = false;
        Ok(())
    }

    fn run(mut self, rx: mpsc::Receiver<Msg>) {
        loop {
            let msg = if self.queue.is_empty() {
                rx.recv().ok()
            } else {
                match rx.recv_timeout(RETRY_INTERVAL) {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => {
                        let _ = self.flush(false);
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => None,
                }
            };
            match msg {
                Some(Msg::Commit(q)) => {
                    self.queue.push_back(q);
                    let _ = self.flush(false);
                }
                Some(Msg::Retry) => {
                    let _ = self.flush(true);
                }
                Some(Msg::Flush(reply)) => {
                    let _ = reply.send(self.flush(true));
                }
                Some(Msg::Shutdown) | None => {
                    let _ = self.flush(false);
                    return;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------------------------

pub struct Store {
    shared: Arc<Shared>,
    tx: Sender<Msg>,
    thread: Option<JoinHandle<()>>,
}

impl Store {
    /// Opens (or creates) the document database at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Store, StoreError> {
        Self::open_with_handler(path, |_| {})
    }

    /// Like [`Store::open`], with a handler called from the persistence thread when a save fails.
    /// The failed edit stays queued and is retried automatically.
    pub fn open_with_handler(
        path: impl AsRef<Path>,
        on_error: impl Fn(&SaveError) + Send + 'static,
    ) -> Result<Store, StoreError> {
        let conn = Connection::open(path)?;
        // Refuse newer schemas before touching the file in any way.
        let existing = read_schema_version(&conn)?;
        if let Some(found) = existing {
            if found > SCHEMA_VERSION {
                return Err(StoreError::NewerSchema { found, supported: SCHEMA_VERSION });
            }
        }
        let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return corrupt(format!("could not enable WAL journal mode (got {mode:?})"));
        }
        conn.execute_batch("PRAGMA synchronous=NORMAL;")?;
        conn.execute_batch(CREATE_TABLES)?;
        if existing.is_none() {
            set_meta(&conn, "schema_version", &SCHEMA_VERSION.to_string())?;
        }
        let max_seq: i64 = conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM history", [], |r| r.get(0))?;

        let shared = Arc::new(Shared {
            conn: Mutex::new(conn),
            next_seq: AtomicU64::new(max_seq as u64 + 1),
            pending: AtomicUsize::new(0),
            fail_writes: AtomicUsize::new(0),
        });
        let (tx, rx) = mpsc::channel();
        let worker = Worker { shared: shared.clone(), queue: VecDeque::new(), on_error: Box::new(on_error), reported: false };
        let thread = std::thread::Builder::new()
            .name("stratum-persistence".into())
            .spawn(move || worker.run(rx))
            .map_err(|e| StoreError::Corrupt(format!("cannot start persistence thread: {e}")))?;
        Ok(Store { shared, tx, thread: Some(thread) })
    }

    pub fn schema_version(&self) -> Result<i64, StoreError> {
        let conn = lock(&self.shared.conn);
        Ok(read_schema_version(&conn)?.unwrap_or(SCHEMA_VERSION))
    }

    /// Replaces the stored document with `graph` and clears history. Synchronous.
    /// Use for new documents and imports; call before any [`Store::commit`].
    pub fn init_document(&self, graph: &SceneGraph) -> Result<(), StoreError> {
        let mut conn = lock(&self.shared.conn);
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM nodes", [])?;
        tx.execute("DELETE FROM history", [])?;
        let mut stack = vec![graph.root()];
        while let Some(id) = stack.pop() {
            upsert_row(&tx, &row_of(graph, id))?;
            stack.extend_from_slice(graph.children(id));
        }
        set_meta(&tx, "root", &id_to_hex(graph.root()))?;
        tx.commit()?;
        self.shared.next_seq.store(1, Ordering::SeqCst);
        Ok(())
    }

    /// Loads the scene graph as of the last committed transaction, or `None` if the store
    /// has no document yet. Edits still queued in memory are not included.
    pub fn load_graph(&self) -> Result<Option<SceneGraph>, StoreError> {
        let conn = lock(&self.shared.conn);
        let Some(root_hex) = get_meta(&conn, "root")? else { return Ok(None) };
        let root = id_from_value(&Value::String(root_hex))?;

        let mut stmt =
            conn.prepare("SELECT id, parent, kind, x, y, w, h, props FROM nodes ORDER BY parent, sort_key")?;
        let mut rows = stmt.query([])?;
        let mut by_parent: HashMap<NodeId, Vec<NodeData>> = HashMap::new();
        let mut page = PageSettings::default();
        let mut prototype = PrototypeSettings::default();
        while let Some(r) = rows.next()? {
            let id = id_from_blob(&r.get::<_, Vec<u8>>(0)?)?;
            let Some(parent) = r.get::<_, Option<Vec<u8>>>(1)? else {
                // The root row only carries the page settings (absent in older stores).
                if id == root {
                    let props: Value = serde_json::from_str(&r.get::<_, String>(7)?)
                        .map_err(|e| StoreError::Corrupt(e.to_string()))?;
                    page = props.get("page").map(page_from_json).unwrap_or_default();
                    prototype = props.get("prototype").map(prototype_from_json).transpose()?.unwrap_or_default();
                }
                continue;
            };
            let parent = id_from_blob(&parent)?;
            let kind = kind_from_name(&r.get::<_, String>(2)?)?;
            let props: Value = serde_json::from_str(&r.get::<_, String>(7)?)
                .map_err(|e| StoreError::Corrupt(e.to_string()))?;
            let data = node_from_parts(id, kind, (r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?), &props)?;
            by_parent.entry(parent).or_default().push(data);
        }

        let mut graph = SceneGraph::new(root);
        if page != PageSettings::default() {
            graph
                .apply(Op::SetProps { id: root, props: PropPatch { page: Some(page), ..Default::default() } })
                .map_err(|e| StoreError::Corrupt(format!("invalid stored page settings: {e:?}")))?;
        }
        if prototype != PrototypeSettings::default() {
            graph
                .apply(Op::SetProps { id: root, props: PropPatch { prototype: Some(prototype), ..Default::default() } })
                .map_err(|e| StoreError::Corrupt(format!("invalid stored prototype settings: {e:?}")))?;
        }
        let mut queue = VecDeque::from([root]);
        while let Some(pid) = queue.pop_front() {
            for (index, data) in by_parent.remove(&pid).unwrap_or_default().into_iter().enumerate() {
                let id = data.id;
                graph
                    .apply(Op::Create { node: data, parent: pid, index })
                    .map_err(|e| StoreError::Corrupt(format!("invalid stored tree: {e:?}")))?;
                queue.push_back(id);
            }
        }
        if !by_parent.is_empty() {
            return corrupt(format!("{} nodes unreachable from root", by_parent.values().map(Vec::len).sum::<usize>()));
        }
        Ok(Some(graph))
    }

    /// Queues a committed edit for persistence and returns its history sequence number.
    /// `graph` must be the scene graph after `forward` was applied. Non-blocking: the
    /// persistence thread writes the edit and its history row in one transaction right away.
    pub fn commit(&self, graph: &SceneGraph, forward: Op, inverse: Op) -> u64 {
        self.commit_edit(Edit::capture(graph, forward, inverse))
    }

    pub fn commit_edit(&self, edit: Edit) -> u64 {
        let seq = self.shared.next_seq.fetch_add(1, Ordering::SeqCst);
        self.shared.pending.fetch_add(1, Ordering::SeqCst);
        // The thread only exits on shutdown, so a send failure means the store is being dropped.
        let _ = self.tx.send(Msg::Commit(QueuedEdit { action: HistoryAction::Append(seq), edit }));
        seq
    }

    /// Persists the node changes of an edit made while a gesture is open. The gesture's
    /// history row is written by [`Store::commit_gesture_end`]. If the app dies mid-gesture,
    /// the stored nodes include the partial gesture and the history has no entry for it.
    pub fn commit_in_gesture(&self, graph: &SceneGraph, forward: Op, inverse: Op) {
        self.queue_action(HistoryAction::InGesture, Edit::capture(graph, forward, inverse));
    }

    /// Appends the collapsed entry returned by `History::end_gesture`. Its node changes were
    /// already written by [`Store::commit_in_gesture`]. Returns the history sequence number.
    pub fn commit_gesture_end(&self, entry: &HistoryEntry) -> u64 {
        self.commit_edit(Edit { forward: entry.forward.clone(), inverse: entry.inverse.clone(), changes: Vec::new() })
    }

    fn queue_action(&self, action: HistoryAction, edit: Edit) {
        self.shared.pending.fetch_add(1, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Commit(QueuedEdit { action, edit }));
    }

    /// Persists an undo: `graph` is the scene after `History::undo` applied `entry.inverse`.
    /// The entry is marked undone in the same transaction as the node changes.
    pub fn commit_undo(&self, graph: &SceneGraph, entry: &HistoryEntry) {
        let edit = Edit::capture(graph, entry.inverse.clone(), entry.forward.clone());
        self.queue_action(HistoryAction::Undo, edit);
    }

    /// Persists a redo: `graph` is the scene after `History::redo` applied `entry.forward`.
    pub fn commit_redo(&self, graph: &SceneGraph, entry: &HistoryEntry) {
        let edit = Edit::capture(graph, entry.forward.clone(), entry.inverse.clone());
        self.queue_action(HistoryAction::Redo, edit);
    }

    /// Restores the undo/redo stacks as of the last committed transaction.
    pub fn load_history(&self) -> Result<History, StoreError> {
        let conn = lock(&self.shared.conn);
        let mut stmt = conn.prepare("SELECT forward, inverse, undone FROM history ORDER BY seq ASC")?;
        let mut rows = stmt.query([])?;
        let (mut undo, mut redo) = (Vec::new(), Vec::new());
        while let Some(r) = rows.next()? {
            let entry = HistoryEntry {
                forward: decode_op(&r.get::<_, Vec<u8>>(0)?)?,
                inverse: decode_op(&r.get::<_, Vec<u8>>(1)?)?,
            };
            if r.get::<_, i64>(2)? != 0 {
                redo.push(entry);
            } else {
                undo.push(entry);
            }
        }
        // The next entry to redo is the oldest undone one, so it goes last.
        redo.reverse();
        Ok(History::from_entries(undo, redo))
    }

    /// Number of edits committed but not yet durably written (including failed ones awaiting retry).
    pub fn pending(&self) -> usize {
        self.shared.pending.load(Ordering::SeqCst)
    }

    /// Asks the persistence thread to retry queued edits now.
    pub fn retry_now(&self) {
        let _ = self.tx.send(Msg::Retry);
    }

    /// Blocks until the queue is written, or returns the error that left an edit queued.
    pub fn flush(&self) -> Result<(), SaveError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        if self.tx.send(Msg::Flush(reply_tx)).is_err() {
            return Err(SaveError { seq: None, message: "persistence thread stopped".into() });
        }
        reply_rx
            .recv()
            .unwrap_or_else(|_| Err(SaveError { seq: None, message: "persistence thread stopped".into() }))
    }

    /// Runs `f` with the database connection. Extension point for history restore and queries.
    pub fn with_connection<R>(&self, f: impl FnOnce(&Connection) -> R) -> R {
        f(&lock(&self.shared.conn))
    }

    /// Test hook: make the next `n` writes fail after executing, so they roll back.
    #[doc(hidden)]
    pub fn inject_write_failures(&self, n: usize) {
        self.shared.fail_writes.store(n, Ordering::SeqCst);
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU32;
    use std::time::Instant;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    struct TempDb(PathBuf);

    impl TempDb {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!("stratum-store-test-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            TempDb(dir.join("doc.sqlite"))
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    fn text_node(id: u128) -> NodeData {
        let mut d = NodeData::new(NodeId(id), NodeKind::Text, 1.25, -0.5, 10.0, 20.0);
        d.name = "T".into();
        d.fills = vec![Paint::Solid(Rgba { r: 0.1, g: 0.2, b: 0.3, a: 1.0 })];
        d.strokes = vec![Stroke { paint: Paint::Image { hash: "ab".into() }, width: 0.1 }];
        d.text = Some(TextProps {
            string: "hi".into(),
            family: "Inter".into(),
            size: 12.5,
            weight: 400,
            line_height: 1.2,
            letter_spacing: 0.0,
            align: TextAlign::Center,
            auto_width: true,
        });
        d
    }

    /// Applies `op` to `g`, commits it to `s`.
    fn commit(s: &Store, g: &mut SceneGraph, op: Op) -> u64 {
        let inv = g.apply(op.clone()).unwrap();
        s.commit(g, op, inv)
    }

    fn wait_pending_zero(s: &Store, limit: Duration) -> Duration {
        let start = Instant::now();
        while s.pending() > 0 && start.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(2));
        }
        start.elapsed()
    }

    fn history_count(s: &Store) -> i64 {
        s.with_connection(|c| c.query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0)).unwrap())
    }

    #[test]
    fn op_encoding_round_trips() {
        let mut p = PropPatch::default();
        p.x = Some(-0.0);
        p.text = Some(None);
        p.fills = Some(vec![Paint::Solid(Rgba { r: 0.1, g: 0.7, b: 1e-9, a: 1.0 })]);
        let op = Op::Batch(vec![
            Op::Create { node: text_node(5), parent: NodeId(0), index: 0 },
            Op::SetProps { id: NodeId(5), props: p },
            Op::Move { id: NodeId(5), dx: 0.1 + 0.2, dy: 3.0 },
            Op::Reparent { id: NodeId(5), new_parent: NodeId(1), index: 2 },
            Op::Reorder { id: NodeId(5), index: 1 },
            Op::Delete { id: NodeId(u128::MAX) },
        ]);
        assert_eq!(decode_op(&encode_op(&op)).unwrap(), op);
    }

    #[test]
    fn open_sets_wal_and_schema_version() {
        let db = TempDb::new();
        let s = Store::open(&db.0).unwrap();
        assert_eq!(s.schema_version().unwrap(), SCHEMA_VERSION);
        let mode: String = s.with_connection(|c| c.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap());
        assert_eq!(mode, "wal");
    }

    #[test]
    fn refuses_newer_schema_version() {
        let db = TempDb::new();
        drop(Store::open(&db.0).unwrap());
        let conn = Connection::open(&db.0).unwrap();
        conn.execute("UPDATE meta SET value = '999' WHERE key = 'schema_version'", []).unwrap();
        drop(conn);
        match Store::open(&db.0) {
            Err(StoreError::NewerSchema { found: 999, supported }) => assert_eq!(supported, SCHEMA_VERSION),
            other => panic!("expected NewerSchema, got {:?}", other.map(|_| ())),
        }
    }

    #[test]
    fn commits_persist_within_500ms_and_round_trip() {
        let db = TempDb::new();
        let mut g = SceneGraph::new(NodeId(0));
        {
            let s = Store::open(&db.0).unwrap();
            s.init_document(&g).unwrap();
            let f = NodeData::new(NodeId(1), NodeKind::Frame, 5.5, 6.5, 100.0, 100.0);
            commit(&s, &mut g, Op::Create { node: f, parent: NodeId(0), index: 0 });
            commit(&s, &mut g, Op::Create { node: text_node(2), parent: NodeId(1), index: 0 });
            let r = NodeData::new(NodeId(3), NodeKind::Rectangle, 0.1, 0.2, 3.0, 4.0);
            commit(&s, &mut g, Op::Create { node: r, parent: NodeId(0), index: 0 });
            commit(&s, &mut g, Op::Reorder { id: NodeId(3), index: 1 });
            commit(&s, &mut g, Op::Reparent { id: NodeId(3), new_parent: NodeId(1), index: 0 });
            commit(&s, &mut g, Op::Move { id: NodeId(1), dx: 0.3, dy: -1.1 });
            let took = wait_pending_zero(&s, Duration::from_millis(500));
            assert_eq!(s.pending(), 0, "not flushed within 500ms (took {took:?})");
            assert_eq!(history_count(&s), 6);
            // Read through an independent connection: data is durable, not just cached.
            let other = Connection::open(&db.0).unwrap();
            let n: i64 = other.query_row("SELECT COUNT(*) FROM nodes", [], |r| r.get(0)).unwrap();
            assert_eq!(n, 4);
        }
        let s = Store::open(&db.0).unwrap();
        assert_eq!(s.load_graph().unwrap().unwrap(), g);
    }

    fn vector_node(id: u128) -> NodeData {
        let mut d = NodeData::new(NodeId(id), NodeKind::Vector, 3.5, 4.5, 20.0, 10.0);
        d.path = Some(VectorPath {
            cmds: vec![
                PathCmd::MoveTo((0.25, 0.0)),
                PathCmd::CubicTo((5.0, 0.1), (10.0, 9.9), (20.0, 10.0)),
                PathCmd::Close,
            ],
            width: 20.0,
            height: 10.0,
        });
        d
    }

    #[test]
    fn vector_paths_persist_and_round_trip_through_ops() {
        let db = TempDb::new();
        let mut g = SceneGraph::new(NodeId(0));
        {
            let s = Store::open(&db.0).unwrap();
            s.init_document(&g).unwrap();
            commit(&s, &mut g, Op::Create { node: vector_node(1), parent: NodeId(0), index: 0 });
            let mut p = g.get(NodeId(1)).unwrap().path.clone().unwrap();
            p.cmds.push(PathCmd::MoveTo((1.0, 1.0)));
            commit(&s, &mut g, Op::SetProps { id: NodeId(1), props: PropPatch { path: Some(p), ..Default::default() } });
            wait_pending_zero(&s, Duration::from_millis(500));
        }
        let s = Store::open(&db.0).unwrap();
        assert_eq!(s.load_graph().unwrap().unwrap(), g);
        let op = Op::Batch(vec![
            Op::Create { node: vector_node(2), parent: NodeId(0), index: 0 },
            Op::SetProps { id: NodeId(2), props: PropPatch { path: vector_node(3).path, ..Default::default() } },
        ]);
        assert_eq!(decode_op(&encode_op(&op)).unwrap(), op);
        // A stored path that violates the invariants is reported as corruption, not loaded.
        let mut bad = op_to_json(&Op::Create { node: vector_node(4), parent: NodeId(0), index: 0 });
        bad["node"]["props"]["path"]["cmds"][0]["c"] = json!("L");
        assert!(op_from_json(&bad).is_err());
    }

    #[test]
    fn delete_and_inverse_persist() {
        let db = TempDb::new();
        let mut g = SceneGraph::new(NodeId(0));
        let s = Store::open(&db.0).unwrap();
        s.init_document(&g).unwrap();
        commit(&s, &mut g, Op::Create { node: NodeData::new(NodeId(1), NodeKind::Frame, 0.0, 0.0, 1.0, 1.0), parent: NodeId(0), index: 0 });
        commit(&s, &mut g, Op::Create { node: NodeData::new(NodeId(2), NodeKind::Rectangle, 0.0, 0.0, 1.0, 1.0), parent: NodeId(1), index: 0 });
        let inv = g.apply(Op::Delete { id: NodeId(1) }).unwrap();
        s.commit(&g, Op::Delete { id: NodeId(1) }, inv.clone());
        s.flush().unwrap();
        assert_eq!(s.load_graph().unwrap().unwrap(), g);
        let forward = g.apply(inv.clone()).unwrap();
        s.commit(&g, inv, forward);
        s.flush().unwrap();
        assert_eq!(s.load_graph().unwrap().unwrap(), g);
    }

    #[test]
    fn failed_write_rolls_back_reports_and_stays_queued_until_retry_succeeds() {
        let db = TempDb::new();
        let errors: Arc<Mutex<Vec<SaveError>>> = Arc::default();
        let sink = errors.clone();
        let s = Store::open_with_handler(&db.0, move |e| sink.lock().unwrap().push(e.clone())).unwrap();
        let mut g = SceneGraph::new(NodeId(0));
        s.init_document(&g).unwrap();

        s.inject_write_failures(2);
        let seq = commit(&s, &mut g, Op::Create { node: NodeData::new(NodeId(1), NodeKind::Frame, 0.0, 0.0, 1.0, 1.0), parent: NodeId(0), index: 0 });
        let err = s.flush().unwrap_err();
        assert_eq!(err.seq, Some(seq));
        assert_eq!(s.pending(), 1);
        // Rolled back: neither the node row nor the history row was written.
        assert_eq!(history_count(&s), 0);
        let nodes: i64 = s.with_connection(|c| c.query_row("SELECT COUNT(*) FROM nodes", [], |r| r.get(0)).unwrap());
        assert_eq!(nodes, 1);
        assert!(!errors.lock().unwrap().is_empty());
        assert_eq!(errors.lock().unwrap()[0].seq, Some(seq));

        // Failures are exhausted: the next retry (explicit flush) succeeds and the edit lands once.
        s.flush().unwrap();
        assert_eq!(s.pending(), 0);
        assert_eq!(history_count(&s), 1);
        assert_eq!(s.load_graph().unwrap().unwrap(), g);
    }

    #[test]
    fn automatic_retry_recovers_without_explicit_call() {
        let db = TempDb::new();
        let mut g = SceneGraph::new(NodeId(0));
        let s = Store::open(&db.0).unwrap();
        s.init_document(&g).unwrap();
        s.inject_write_failures(1);
        commit(&s, &mut g, Op::Create { node: NodeData::new(NodeId(1), NodeKind::Frame, 0.0, 0.0, 1.0, 1.0), parent: NodeId(0), index: 0 });
        wait_pending_zero(&s, Duration::from_secs(3));
        assert_eq!(s.pending(), 0);
        assert_eq!(history_count(&s), 1);
    }

    #[test]
    fn page_settings_persist_and_old_rows_load_with_defaults() {
        let db = TempDb::new();
        let mut g = SceneGraph::new(NodeId(0));
        let page = PageSettings {
            color: Rgba { r: 0.1, g: 0.2, b: 0.3, a: 1.0 },
            opacity: 0.4,
            visible: false,
            show_in_exports: true,
        };
        {
            let s = Store::open(&db.0).unwrap();
            s.init_document(&g).unwrap();
            commit(&s, &mut g, Op::SetProps { id: NodeId(0), props: PropPatch { page: Some(page), ..Default::default() } });
            wait_pending_zero(&s, Duration::from_millis(500));
        }
        let s = Store::open(&db.0).unwrap();
        assert_eq!(s.load_graph().unwrap().unwrap().page_settings(), page);
        // A root row written before page settings existed has no "page" key.
        s.with_connection(|c| c.execute("UPDATE nodes SET props = json_remove(props, '$.page') WHERE parent IS NULL", []).unwrap());
        assert_eq!(s.load_graph().unwrap().unwrap().page_settings(), PageSettings::default());
        // The history patch round-trips.
        let op = Op::SetProps { id: NodeId(0), props: PropPatch { page: Some(page), ..Default::default() } };
        assert_eq!(decode_op(&encode_op(&op)).unwrap(), op);
    }

    #[test]
    fn prototype_data_persists_and_old_rows_load_without_it() {
        let db = TempDb::new();
        let mut g = SceneGraph::new(NodeId(0));
        let frame = |i: u128| NodeData::new(NodeId(i), NodeKind::Frame, 0.0, 0.0, 50.0, 50.0);
        let mut it = vec![
            Interaction {
                id: "a".into(),
                trigger: Trigger::AfterDelay { ms: 250 },
                action: Action::Navigate { target: NodeId(2) },
                transition: Transition { kind: TransitionKind::SlideIn { dir: Direction::Down }, duration_ms: 123, easing: Easing::Linear },
            },
            Interaction { id: "b".into(), trigger: Trigger::OnHover, action: Action::OpenUrl { url: "https://x.y".into() }, transition: Transition::default() },
        ];
        let proto = PrototypeSettings {
            flows: vec![Flow { id: "f".into(), name: "Main".into(), start: NodeId(1) }],
            device: Some(Device { preset: "Phone".into(), w: 390.0, h: 844.0 }),
            background: Rgba { r: 0.5, g: 0.25, b: 0.75, a: 1.0 },
        };
        {
            let s = Store::open(&db.0).unwrap();
            s.init_document(&g).unwrap();
            commit(&s, &mut g, Op::Create { node: frame(1), parent: NodeId(0), index: 0 });
            commit(&s, &mut g, Op::Create { node: frame(2), parent: NodeId(0), index: 1 });
            commit(&s, &mut g, Op::SetProps { id: NodeId(1), props: PropPatch { interactions: Some(it.clone()), ..Default::default() } });
            commit(&s, &mut g, Op::SetProps { id: NodeId(0), props: PropPatch { prototype: Some(proto.clone()), ..Default::default() } });
            wait_pending_zero(&s, Duration::from_millis(500));
        }
        let s = Store::open(&db.0).unwrap();
        let back = s.load_graph().unwrap().unwrap();
        assert_eq!(back, g);
        assert_eq!(back.get(NodeId(1)).unwrap().interactions, it);
        assert_eq!(back.prototype_settings(), &proto);
        // Rows written before prototyping existed carry neither key.
        s.with_connection(|c| c.execute("UPDATE nodes SET props = json_remove(props, '$.interactions', '$.prototype')", []).unwrap());
        let old = s.load_graph().unwrap().unwrap();
        assert!(old.get(NodeId(1)).unwrap().interactions.is_empty());
        assert_eq!(old.prototype_settings(), &PrototypeSettings::default());
        // History patches round-trip, and a Create carrying interactions does too.
        it.truncate(1);
        let op = Op::Batch(vec![
            Op::SetProps { id: NodeId(1), props: PropPatch { interactions: Some(it), ..Default::default() } },
            Op::SetProps { id: NodeId(0), props: PropPatch { prototype: Some(proto), ..Default::default() } },
            Op::Create { node: back.get(NodeId(1)).unwrap().clone(), parent: NodeId(0), index: 0 },
        ]);
        assert_eq!(decode_op(&encode_op(&op)).unwrap(), op);
    }
}