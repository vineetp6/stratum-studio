//! Canonical `.stratum.json` serializer and validating parser.
//!
//! The JSON writer and parser are hand-written so key order, number format and node order
//! are fully controlled. Nodes are written as a flat map keyed by node id; each container
//! lists its ordered `children`.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use crate::vector::{PathCmd, VectorPath};
use crate::scene::{
    Action, Device, Direction, Easing, Flow, Interaction, NodeData, NodeId, NodeKind, Op, PageSettings, Paint, PropPatch,
    PrototypeSettings, Rgba, SceneGraph, Stroke, Styles, TextAlign, TextProps, TextStyle, Transition, TransitionKind, Trigger,
    check_styles_shape, ColorStyle, check_variables_shape, Mode, VarCollection, VarKind, VarValue, Variable, Variables,
};

/// Highest format version this build reads and the version it writes.
pub const FORMAT_VERSION: u64 = 1;

/// A page entry pointing at a node of the scene graph.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub id: NodeId,
    pub name: String,
    pub root: NodeId,
}

/// A design file: one scene graph plus its page list.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub graph: SceneGraph,
    pub pages: Vec<Page>,
}

/// Rejection of a Stratum_File, naming where and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub path: String,
    pub reason: String,
}

impl ParseError {
    fn new(path: impl Into<String>, reason: impl Into<String>) -> Self {
        ParseError { path: path.into(), reason: reason.into() }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.reason)
    }
}

impl std::error::Error for ParseError {}

// ---------------------------------------------------------------------------
// JSON value, writer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Json {
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(BTreeMap<String, Json>),
    Null,
}

fn fmt_num(v: f64) -> String {
    // `Display` for f64 is the shortest round-tripping form and never uses an exponent.
    // Negative zero and non-finite values (which the schema cannot represent) become `0`.
    if !v.is_finite() || v == 0.0 {
        "0".to_string()
    } else {
        format!("{v}")
    }
}

fn write_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_json(out: &mut String, v: &Json, depth: usize) {
    match v {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Num(n) => out.push_str(&fmt_num(*n)),
        Json::Str(s) => write_str(out, s),
        Json::Arr(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                out.push_str(&"  ".repeat(depth + 1));
                write_json(out, item, depth + 1);
                out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
            }
            out.push_str(&"  ".repeat(depth));
            out.push(']');
        }
        Json::Obj(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            let n = map.len();
            // BTreeMap<String, _> iterates in byte-wise lexicographic key order.
            for (i, (k, item)) in map.iter().enumerate() {
                out.push_str(&"  ".repeat(depth + 1));
                write_str(out, k);
                out.push_str(": ");
                write_json(out, item, depth + 1);
                out.push_str(if i + 1 < n { ",\n" } else { "\n" });
            }
            out.push_str(&"  ".repeat(depth));
            out.push('}');
        }
    }
}

// ---------------------------------------------------------------------------
// Document -> JSON
// ---------------------------------------------------------------------------

fn id_str(id: NodeId) -> String {
    format!("{:032x}", id.0)
}

fn obj(entries: Vec<(&str, Json)>) -> Json {
    Json::Obj(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn kind_str(k: NodeKind) -> &'static str {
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
        NodeKind::Instance => "instance",
    }
}

fn align_str(a: TextAlign) -> &'static str {
    match a {
        TextAlign::Left => "left",
        TextAlign::Center => "center",
        TextAlign::Right => "right",
    }
}

fn paint_json(p: &Paint) -> Json {
    match p {
        Paint::Solid(c) => obj(vec![
            ("type", Json::Str("solid".into())),
            (
                "color",
                obj(vec![
                    ("a", Json::Num(c.a)),
                    ("b", Json::Num(c.b)),
                    ("g", Json::Num(c.g)),
                    ("r", Json::Num(c.r)),
                ]),
            ),
        ]),
        Paint::Image { hash } => {
            obj(vec![("type", Json::Str("image".into())), ("hash", Json::Str(hash.clone()))])
        }
    }
}

fn page_json(p: &PageSettings) -> Json {
    obj(vec![
        (
            "color",
            obj(vec![("b", Json::Num(p.color.b)), ("g", Json::Num(p.color.g)), ("r", Json::Num(p.color.r))]),
        ),
        ("opacity", Json::Num(p.opacity)),
        ("showInExports", Json::Bool(p.show_in_exports)),
        ("visible", Json::Bool(p.visible)),
    ])
}

fn parse_page(v: &Json, path: &str) -> Result<PageSettings, ParseError> {
    let m = as_obj(v, path)?;
    only_keys(m, &["color", "opacity", "showInExports", "visible"], path)?;
    let mut p = PageSettings::default();
    if let Some(c) = m.get("color") {
        let cp = field(path, "color");
        let cm = as_obj(c, &cp)?;
        only_keys(cm, &["r", "g", "b"], &cp)?;
        for (k, slot) in [("r", &mut p.color.r), ("g", &mut p.color.g), ("b", &mut p.color.b)] {
            if cm.contains_key(k) {
                *slot = req_num(cm, k, &cp)?;
            }
        }
    }
    if m.contains_key("opacity") {
        p.opacity = req_num(m, "opacity", path)?;
    }
    if let Some(b) = m.get("showInExports") {
        p.show_in_exports = as_bool(b, &field(path, "showInExports"))?;
    }
    if let Some(b) = m.get("visible") {
        p.visible = as_bool(b, &field(path, "visible"))?;
    }
    Ok(p)
}

fn interaction_json(i: &Interaction) -> Json {
    let action = match &i.action {
        Action::Navigate { target } => obj(vec![("target", Json::Str(id_str(*target))), ("type", Json::Str("navigate".into()))]),
        Action::Back => obj(vec![("type", Json::Str("back".into()))]),
        Action::OpenUrl { url } => obj(vec![("type", Json::Str("openUrl".into())), ("url", Json::Str(url.clone()))]),
        Action::ScrollTo { target } => obj(vec![("target", Json::Str(id_str(*target))), ("type", Json::Str("scrollTo".into()))]),
    };
    let trigger = match i.trigger {
        Trigger::OnClick => obj(vec![("type", Json::Str("onClick".into()))]),
        Trigger::OnHover => obj(vec![("type", Json::Str("onHover".into()))]),
        Trigger::WhilePressing => obj(vec![("type", Json::Str("whilePressing".into()))]),
        Trigger::AfterDelay { ms } => obj(vec![("ms", Json::Num(f64::from(ms))), ("type", Json::Str("afterDelay".into()))]),
    };
    let t = &i.transition;
    let mut tf = vec![
        ("durationMs", Json::Num(f64::from(t.duration_ms))),
        ("easing", Json::Str(t.easing.name().into())),
        ("kind", Json::Str(t.kind.name().into())),
    ];
    if let Some(d) = t.kind.direction() {
        tf.push(("direction", Json::Str(d.name().into())));
    }
    obj(vec![("action", action), ("id", Json::Str(i.id.clone())), ("transition", obj(tf)), ("trigger", trigger)])
}

fn prototype_json(p: &PrototypeSettings) -> Json {
    let c = p.background;
    let mut fields = vec![
        ("background", obj(vec![("b", Json::Num(c.b)), ("g", Json::Num(c.g)), ("r", Json::Num(c.r))])),
        (
            "flows",
            Json::Arr(
                p.flows
                    .iter()
                    .map(|f| {
                        obj(vec![
                            ("id", Json::Str(f.id.clone())),
                            ("name", Json::Str(f.name.clone())),
                            ("start", Json::Str(id_str(f.start))),
                        ])
                    })
                    .collect(),
            ),
        ),
    ];
    if let Some(d) = &p.device {
        fields.push(("device", obj(vec![("h", Json::Num(d.h)), ("preset", Json::Str(d.preset.clone())), ("w", Json::Num(d.w))])));
    }
    obj(fields)
}

fn rgba_json(c: &Rgba) -> Json {
    obj(vec![("a", Json::Num(c.a)), ("b", Json::Num(c.b)), ("g", Json::Num(c.g)), ("r", Json::Num(c.r))])
}

fn styles_json(s: &Styles) -> Json {
    let colors = s
        .colors
        .iter()
        .map(|c| obj(vec![("color", rgba_json(&c.color)), ("id", Json::Str(c.id.clone())), ("name", Json::Str(c.name.clone()))]))
        .collect();
    let texts = s
        .texts
        .iter()
        .map(|t| {
            obj(vec![
                ("align", Json::Str(align_str(t.align).into())),
                ("family", Json::Str(t.family.clone())),
                ("id", Json::Str(t.id.clone())),
                ("letterSpacing", Json::Num(t.letter_spacing)),
                ("lineHeight", Json::Num(t.line_height)),
                ("name", Json::Str(t.name.clone())),
                ("size", Json::Num(t.size)),
                ("weight", Json::Num(f64::from(t.weight))),
            ])
        })
        .collect();
    obj(vec![("colors", Json::Arr(colors)), ("texts", Json::Arr(texts))])
}

fn parse_styles(v: &Json, path: &str) -> Result<Styles, ParseError> {
    let m = as_obj(v, path)?;
    only_keys(m, &["colors", "texts"], path)?;
    let mut s = Styles::default();
    if let Some(c) = m.get("colors") {
        let cp = field(path, "colors");
        for (i, item) in as_arr(c, &cp)?.iter().enumerate() {
            let p = format!("{cp}[{i}]");
            let im = as_obj(item, &p)?;
            only_keys(im, &["color", "id", "name"], &p)?;
            let kp = field(&p, "color");
            let km = as_obj(req(im, "color", &p)?, &kp)?;
            only_keys(km, &["a", "b", "g", "r"], &kp)?;
            s.colors.push(ColorStyle {
                id: as_str(req(im, "id", &p)?, &field(&p, "id"))?.to_string(),
                name: as_str(req(im, "name", &p)?, &field(&p, "name"))?.to_string(),
                color: Rgba { r: req_num(km, "r", &kp)?, g: req_num(km, "g", &kp)?, b: req_num(km, "b", &kp)?, a: req_num(km, "a", &kp)? },
            });
        }
    }
    if let Some(t) = m.get("texts") {
        let tp = field(path, "texts");
        for (i, item) in as_arr(t, &tp)?.iter().enumerate() {
            let p = format!("{tp}[{i}]");
            let im = as_obj(item, &p)?;
            only_keys(im, &["align", "family", "id", "letterSpacing", "lineHeight", "name", "size", "weight"], &p)?;
            // Shares the alignment and weight rules of text properties.
            let mut probe = BTreeMap::new();
            probe.insert("string".to_string(), Json::Str(String::new()));
            for k in ["align", "family", "letterSpacing", "lineHeight", "size", "weight"] {
                probe.insert(k.to_string(), req(im, k, &p)?.clone());
            }
            let t = parse_text(&Json::Obj(probe), &p)?;
            s.texts.push(TextStyle {
                id: as_str(req(im, "id", &p)?, &field(&p, "id"))?.to_string(),
                name: as_str(req(im, "name", &p)?, &field(&p, "name"))?.to_string(),
                family: t.family,
                size: t.size,
                weight: t.weight,
                line_height: t.line_height,
                letter_spacing: t.letter_spacing,
                align: t.align,
            });
        }
    }
    check_styles_shape(&s).map_err(|e| ParseError::new(path, e))?;
    Ok(s)
}

fn var_value_json(v: &VarValue) -> Json {
    match v {
        VarValue::Color(c) => rgba_json(c),
        VarValue::Number(n) => Json::Num(*n),
        VarValue::Str(s) => Json::Str(s.clone()),
        VarValue::Bool(b) => Json::Bool(*b),
    }
}

fn variables_json(v: &Variables) -> Json {
    let collections = v
        .collections
        .iter()
        .map(|c| {
            let modes = c
                .modes
                .iter()
                .map(|m| obj(vec![("id", Json::Str(m.id.clone())), ("name", Json::Str(m.name.clone()))]))
                .collect();
            let variables = c
                .variables
                .iter()
                .map(|var| {
                    let values = var.values.iter().map(|(k, val)| (k.clone(), var_value_json(val))).collect();
                    obj(vec![
                        ("id", Json::Str(var.id.clone())),
                        ("kind", Json::Str(var.kind.name().into())),
                        ("name", Json::Str(var.name.clone())),
                        ("values", Json::Obj(values)),
                    ])
                })
                .collect();
            obj(vec![
                ("activeMode", Json::Str(c.active_mode.clone())),
                ("id", Json::Str(c.id.clone())),
                ("modes", Json::Arr(modes)),
                ("name", Json::Str(c.name.clone())),
                ("variables", Json::Arr(variables)),
            ])
        })
        .collect();
    obj(vec![("collections", Json::Arr(collections))])
}

fn parse_var_value(v: &Json, kind: VarKind, path: &str) -> Result<VarValue, ParseError> {
    Ok(match kind {
        VarKind::Color => {
            let km = as_obj(v, path)?;
            only_keys(km, &["a", "b", "g", "r"], path)?;
            VarValue::Color(Rgba { r: req_num(km, "r", path)?, g: req_num(km, "g", path)?, b: req_num(km, "b", path)?, a: req_num(km, "a", path)? })
        }
        VarKind::Number => VarValue::Number(as_num(v, path)?),
        VarKind::String => VarValue::Str(as_str(v, path)?.to_string()),
        VarKind::Boolean => VarValue::Bool(as_bool(v, path)?),
    })
}

fn parse_variables(v: &Json, path: &str) -> Result<Variables, ParseError> {
    let m = as_obj(v, path)?;
    only_keys(m, &["collections"], path)?;
    let mut out = Variables::default();
    let cp = field(path, "collections");
    for (i, item) in as_arr(req(m, "collections", path)?, &cp)?.iter().enumerate() {
        let p = format!("{cp}[{i}]");
        let cm = as_obj(item, &p)?;
        only_keys(cm, &["activeMode", "id", "modes", "name", "variables"], &p)?;
        let mut c = VarCollection {
            id: as_str(req(cm, "id", &p)?, &field(&p, "id"))?.to_string(),
            name: as_str(req(cm, "name", &p)?, &field(&p, "name"))?.to_string(),
            modes: Vec::new(),
            active_mode: as_str(req(cm, "activeMode", &p)?, &field(&p, "activeMode"))?.to_string(),
            variables: Vec::new(),
        };
        let mp = field(&p, "modes");
        for (j, mi) in as_arr(req(cm, "modes", &p)?, &mp)?.iter().enumerate() {
            let q = format!("{mp}[{j}]");
            let mm = as_obj(mi, &q)?;
            only_keys(mm, &["id", "name"], &q)?;
            c.modes.push(Mode {
                id: as_str(req(mm, "id", &q)?, &field(&q, "id"))?.to_string(),
                name: as_str(req(mm, "name", &q)?, &field(&q, "name"))?.to_string(),
            });
        }
        let vp = field(&p, "variables");
        for (j, vi) in as_arr(req(cm, "variables", &p)?, &vp)?.iter().enumerate() {
            let q = format!("{vp}[{j}]");
            let vm = as_obj(vi, &q)?;
            only_keys(vm, &["id", "kind", "name", "values"], &q)?;
            let kp = field(&q, "kind");
            let ks = as_str(req(vm, "kind", &q)?, &kp)?;
            let kind = VarKind::from_name(ks).ok_or_else(|| ParseError::new(kp, format!("unknown variable type \"{ks}\"")))?;
            let valp = field(&q, "values");
            let mut values = BTreeMap::new();
            for (mode, jv) in as_obj(req(vm, "values", &q)?, &valp)? {
                values.insert(mode.clone(), parse_var_value(jv, kind, &field(&valp, mode))?);
            }
            c.variables.push(Variable {
                id: as_str(req(vm, "id", &q)?, &field(&q, "id"))?.to_string(),
                name: as_str(req(vm, "name", &q)?, &field(&q, "name"))?.to_string(),
                kind,
                values,
            });
        }
        out.collections.push(c);
    }
    check_variables_shape(&out).map_err(|e| ParseError::new(path, e))?;
    Ok(out)
}

fn parse_interactions(v: &Json, path: &str) -> Result<Vec<Interaction>, ParseError> {
    let mut out = Vec::new();
    for (i, item) in as_arr(v, path)?.iter().enumerate() {
        let p = format!("{path}[{i}]");
        let m = as_obj(item, &p)?;
        only_keys(m, &["action", "id", "transition", "trigger"], &p)?;
        let id = as_str(req(m, "id", &p)?, &field(&p, "id"))?.to_string();

        let ap = field(&p, "action");
        let am = as_obj(req(m, "action", &p)?, &ap)?;
        let target = |am: &BTreeMap<String, Json>| -> Result<NodeId, ParseError> {
            let tp = field(&ap, "target");
            parse_id(as_str(req(am, "target", &ap)?, &tp)?, &tp)
        };
        let action = match as_str(req(am, "type", &ap)?, &field(&ap, "type"))? {
            "navigate" => {
                only_keys(am, &["target", "type"], &ap)?;
                Action::Navigate { target: target(am)? }
            }
            "scrollTo" => {
                only_keys(am, &["target", "type"], &ap)?;
                Action::ScrollTo { target: target(am)? }
            }
            "back" => {
                only_keys(am, &["type"], &ap)?;
                Action::Back
            }
            "openUrl" => {
                only_keys(am, &["type", "url"], &ap)?;
                Action::OpenUrl { url: as_str(req(am, "url", &ap)?, &field(&ap, "url"))?.to_string() }
            }
            other => return Err(ParseError::new(field(&ap, "type"), format!("unknown action \"{other}\""))),
        };

        let mut trigger = Trigger::default();
        if let Some(t) = m.get("trigger") {
            let tp = field(&p, "trigger");
            let tm = as_obj(t, &tp)?;
            trigger = match as_str(req(tm, "type", &tp)?, &field(&tp, "type"))? {
                "onClick" | "onHover" | "whilePressing" => {
                    only_keys(tm, &["type"], &tp)?;
                    match as_str(req(tm, "type", &tp)?, &tp)? {
                        "onClick" => Trigger::OnClick,
                        "onHover" => Trigger::OnHover,
                        _ => Trigger::WhilePressing,
                    }
                }
                "afterDelay" => {
                    only_keys(tm, &["ms", "type"], &tp)?;
                    Trigger::AfterDelay { ms: parse_ms(req(tm, "ms", &tp)?, &field(&tp, "ms"))? }
                }
                other => return Err(ParseError::new(field(&tp, "type"), format!("unknown trigger \"{other}\""))),
            };
        }

        let mut transition = Transition::default();
        if let Some(t) = m.get("transition") {
            let tp = field(&p, "transition");
            let tm = as_obj(t, &tp)?;
            only_keys(tm, &["direction", "durationMs", "easing", "kind"], &tp)?;
            if let Some(d) = tm.get("durationMs") {
                transition.duration_ms = parse_ms(d, &field(&tp, "durationMs"))?;
            }
            if let Some(e) = tm.get("easing") {
                let ep = field(&tp, "easing");
                transition.easing = Easing::from_name(as_str(e, &ep)?)
                    .ok_or_else(|| ParseError::new(ep, "unknown easing"))?;
            }
            let dir = match tm.get("direction") {
                Some(d) => {
                    let dp = field(&tp, "direction");
                    Some(Direction::from_name(as_str(d, &dp)?).ok_or_else(|| ParseError::new(dp, "unknown direction"))?)
                }
                None => None,
            };
            if let Some(k) = tm.get("kind") {
                let kp = field(&tp, "kind");
                transition.kind = TransitionKind::from_name(as_str(k, &kp)?, dir)
                    .ok_or_else(|| ParseError::new(kp, "unknown kind, or direction missing or not allowed"))?;
            } else if dir.is_some() {
                return Err(ParseError::new(field(&tp, "direction"), "direction needs a kind"));
            }
        }
        out.push(Interaction { id, trigger, action, transition });
    }
    Ok(out)
}

fn parse_ms(v: &Json, path: &str) -> Result<u32, ParseError> {
    let n = as_num(v, path)?;
    if n.fract() != 0.0 || !(0.0..=f64::from(crate::scene::MAX_PROTOTYPE_MS)).contains(&n) {
        return Err(ParseError::new(path, format!("expected an integer from 0 to {}", crate::scene::MAX_PROTOTYPE_MS)));
    }
    Ok(n as u32)
}

fn parse_prototype(v: &Json, path: &str) -> Result<PrototypeSettings, ParseError> {
    let m = as_obj(v, path)?;
    only_keys(m, &["background", "device", "flows"], path)?;
    let mut p = PrototypeSettings::default();
    if let Some(c) = m.get("background") {
        let cp = field(path, "background");
        let cm = as_obj(c, &cp)?;
        only_keys(cm, &["r", "g", "b"], &cp)?;
        for (k, slot) in [("r", &mut p.background.r), ("g", &mut p.background.g), ("b", &mut p.background.b)] {
            if cm.contains_key(k) {
                *slot = req_num(cm, k, &cp)?;
            }
        }
    }
    if let Some(d) = m.get("device") {
        let dp = field(path, "device");
        let dm = as_obj(d, &dp)?;
        only_keys(dm, &["h", "preset", "w"], &dp)?;
        p.device = Some(Device {
            preset: as_str(req(dm, "preset", &dp)?, &field(&dp, "preset"))?.to_string(),
            w: req_num(dm, "w", &dp)?,
            h: req_num(dm, "h", &dp)?,
        });
    }
    if let Some(f) = m.get("flows") {
        let fp = field(path, "flows");
        for (i, item) in as_arr(f, &fp)?.iter().enumerate() {
            let p2 = format!("{fp}[{i}]");
            let fm = as_obj(item, &p2)?;
            only_keys(fm, &["id", "name", "start"], &p2)?;
            let sp = field(&p2, "start");
            p.flows.push(Flow {
                id: as_str(req(fm, "id", &p2)?, &field(&p2, "id"))?.to_string(),
                name: as_str(req(fm, "name", &p2)?, &field(&p2, "name"))?.to_string(),
                start: parse_id(as_str(req(fm, "start", &p2)?, &sp)?, &sp)?,
            });
        }
    }
    Ok(p)
}

fn path_json(p: &VectorPath) -> Json {
    let pt = |k: &str, (x, y): (f64, f64)| [(format!("{k}x"), Json::Num(x)), (format!("{k}y"), Json::Num(y))];
    let cmds = p
        .cmds
        .iter()
        .map(|c| {
            let mut m: BTreeMap<String, Json> = BTreeMap::new();
            let (op, pts): (&str, Vec<[(String, Json); 2]>) = match *c {
                PathCmd::MoveTo(a) => ("move", vec![pt("", a)]),
                PathCmd::LineTo(a) => ("line", vec![pt("", a)]),
                PathCmd::CubicTo(a, b, e) => ("cubic", vec![pt("c1", a), pt("c2", b), pt("", e)]),
                PathCmd::Close => ("close", vec![]),
            };
            m.insert("op".into(), Json::Str(op.into()));
            for pair in pts {
                m.extend(pair);
            }
            Json::Obj(m)
        })
        .collect();
    obj(vec![("commands", Json::Arr(cmds)), ("height", Json::Num(p.height)), ("width", Json::Num(p.width))])
}

fn parse_path(v: &Json, path: &str) -> Result<VectorPath, ParseError> {
    let m = as_obj(v, path)?;
    only_keys(m, &["commands", "height", "width"], path)?;
    let cp = field(path, "commands");
    let mut cmds = Vec::new();
    for (i, c) in as_arr(req(m, "commands", path)?, &cp)?.iter().enumerate() {
        let p = format!("{cp}[{i}]");
        let cm = as_obj(c, &p)?;
        let num2 = |kx: &str, ky: &str| -> Result<(f64, f64), ParseError> { Ok((req_num(cm, kx, &p)?, req_num(cm, ky, &p)?)) };
        let op = as_str(req(cm, "op", &p)?, &field(&p, "op"))?;
        let (allowed, cmd): (&[&str], PathCmd) = match op {
            "move" => (&["op", "x", "y"], PathCmd::MoveTo(num2("x", "y")?)),
            "line" => (&["op", "x", "y"], PathCmd::LineTo(num2("x", "y")?)),
            "cubic" => (
                &["op", "c1x", "c1y", "c2x", "c2y", "x", "y"],
                PathCmd::CubicTo(num2("c1x", "c1y")?, num2("c2x", "c2y")?, num2("x", "y")?),
            ),
            "close" => (&["op"], PathCmd::Close),
            other => return Err(ParseError::new(field(&p, "op"), format!("unknown path command \"{other}\""))),
        };
        only_keys(cm, allowed, &p)?;
        cmds.push(cmd);
    }
    let vp = VectorPath { cmds, width: req_num(m, "width", path)?, height: req_num(m, "height", path)? };
    vp.validate().map_err(|e| ParseError::new(path, e))?;
    Ok(vp)
}

fn node_json(d: &NodeData, children: &[NodeId]) -> Json {
    let mut m = BTreeMap::new();
    let mut put = |k: &str, v: Json| {
        m.insert(k.to_string(), v);
    };
    if d.kind.is_container() {
        put("children", Json::Arr(children.iter().map(|c| Json::Str(id_str(*c))).collect()));
    }
    // Component fields are written only when set, so files without components are unchanged.
    if let Some(c) = d.component.filter(|_| d.kind == NodeKind::Instance) {
        put("component", Json::Str(id_str(c)));
    }
    put("cornerRadius", Json::Num(d.corner_radius));
    put("fills", Json::Arr(d.fills.iter().map(paint_json).collect()));
    // Style references are written only when set, so files without styles are unchanged.
    if let Some(s) = &d.fill_style {
        put("fillStyle", Json::Str(s.clone()));
    }
    // Written only when something is bound, so files without variables are unchanged.
    if !d.bindings.is_empty() {
        put("bindings", obj(d.bindings.iter().map(|(k, v)| (k.as_str(), Json::Str(v.clone()))).collect()));
    }
    put("h", Json::Num(d.h));
    if matches!(d.kind, NodeKind::Line | NodeKind::Arrow) && d.flip {
        put("flip", Json::Bool(true));
    }
    if d.kind == NodeKind::Star {
        put("innerRatio", Json::Num(d.inner_ratio));
    }
    if d.is_component && d.kind == NodeKind::Frame {
        put("isComponent", Json::Bool(true));
    }
    put("kind", Json::Str(kind_str(d.kind).into()));
    put("locked", Json::Bool(d.locked));
    put("name", Json::Str(d.name.clone()));
    put("opacity", Json::Num(d.opacity));
    if !d.overrides.is_empty() {
        put("overrides", Json::Arr(d.overrides.iter().map(|o| Json::Str(o.clone())).collect()));
    }
    if let Some(p) = d.path.as_ref().filter(|_| d.kind == NodeKind::Vector) {
        put("path", path_json(p));
    }
    if matches!(d.kind, NodeKind::Polygon | NodeKind::Star) {
        put("pointCount", Json::Num(f64::from(d.point_count)));
    }
    if let Some(s) = d.source {
        put("source", Json::Str(id_str(s)));
    }
    if let Some(s) = &d.stroke_style {
        put("strokeStyle", Json::Str(s.clone()));
    }
    if let Some(s) = d.text_style.as_ref().filter(|_| d.kind == NodeKind::Text) {
        put("textStyle", Json::Str(s.clone()));
    }
    put(
        "strokes",
        Json::Arr(
            d.strokes
                .iter()
                .map(|s| obj(vec![("paint", paint_json(&s.paint)), ("width", Json::Num(s.width))]))
                .collect(),
        ),
    );
    if let Some(t) = &d.text {
        let mut fields = vec![
                ("align", Json::Str(align_str(t.align).into())),
                ("family", Json::Str(t.family.clone())),
                ("letterSpacing", Json::Num(t.letter_spacing)),
                ("lineHeight", Json::Num(t.line_height)),
                ("size", Json::Num(t.size)),
                ("string", Json::Str(t.string.clone())),
                ("weight", Json::Num(f64::from(t.weight))),
        ];
        // Written only when set, so files without auto-width text are unchanged.
        if t.auto_width {
            fields.push(("autoWidth", Json::Bool(true)));
        }
        put("text", obj(fields));
    }
    put("visible", Json::Bool(d.visible));
    put("w", Json::Num(d.w));
    put("x", Json::Num(d.x));
    put("y", Json::Num(d.y));
    Json::Obj(m)
}

/// Serializes `doc` to its canonical form: sorted keys, LF, two-space indent, trailing newline.
pub fn to_canonical_json(doc: &Document) -> String {
    let g = &doc.graph;
    let mut nodes = BTreeMap::new();
    let mut stack = vec![g.root()];
    while let Some(id) = stack.pop() {
        let data = g.get(id).expect("listed node exists");
        let children = g.children(id);
        let mut nj = node_json(data, children);
        // Optional: omitted when default so documents without page settings stay unchanged.
        if id == g.root() && data.page != PageSettings::default() {
            if let Json::Obj(m) = &mut nj {
                m.insert("page".into(), page_json(&data.page));
            }
        }
        if let Json::Obj(m) = &mut nj {
            if id == g.root() && data.prototype != PrototypeSettings::default() {
                m.insert("prototype".into(), prototype_json(&data.prototype));
            }
            if !data.interactions.is_empty() {
                m.insert("interactions".into(), Json::Arr(data.interactions.iter().map(interaction_json).collect()));
            }
            if id == g.root() && data.styles != Styles::default() {
                m.insert("styles".into(), styles_json(&data.styles));
            }
            if id == g.root() && data.variables != Variables::default() {
                m.insert("variables".into(), variables_json(&data.variables));
            }
        }
        nodes.insert(id_str(id), nj);
        stack.extend_from_slice(children);
    }
    let pages = doc
        .pages
        .iter()
        .map(|p| {
            obj(vec![
                ("id", Json::Str(id_str(p.id))),
                ("name", Json::Str(p.name.clone())),
                ("root", Json::Str(id_str(p.root))),
            ])
        })
        .collect();
    let top = obj(vec![
        ("formatVersion", Json::Num(FORMAT_VERSION as f64)),
        ("nodes", Json::Obj(nodes)),
        ("pages", Json::Arr(pages)),
        ("root", Json::Str(id_str(g.root()))),
    ]);
    let mut out = String::new();
    write_json(&mut out, &top, 0);
    out.push('\n');
    out
}

// ---------------------------------------------------------------------------
// JSON parser
// ---------------------------------------------------------------------------

const MAX_DEPTH: usize = 128;

struct Parser<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn err<T>(&self, reason: impl Into<String>) -> Result<T, ParseError> {
        let before = &self.s[..self.pos];
        let line = before.matches('\n').count() + 1;
        let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        Err(ParseError::new(format!("line {line}, column {col}"), reason))
    }

    fn peek(&self) -> Option<u8> {
        self.s.as_bytes().get(self.pos).copied()
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, b: u8) -> Result<(), ParseError> {
        if self.peek() == Some(b) {
            self.pos += 1;
            Ok(())
        } else {
            self.err(format!("expected '{}'", b as char))
        }
    }

    fn lit(&mut self, word: &str, v: Json) -> Result<Json, ParseError> {
        if self.s[self.pos..].starts_with(word) {
            self.pos += word.len();
            Ok(v)
        } else {
            self.err("invalid literal")
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, ParseError> {
        if depth > MAX_DEPTH {
            return self.err("nesting too deep");
        }
        self.ws();
        match self.peek() {
            None => self.err("unexpected end of input"),
            Some(b'{') => {
                self.pos += 1;
                let mut m = BTreeMap::new();
                self.ws();
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Ok(Json::Obj(m));
                }
                loop {
                    self.ws();
                    let key_pos = self.pos;
                    let k = self.string()?;
                    self.ws();
                    self.expect(b':')?;
                    let v = self.value(depth + 1)?;
                    if m.insert(k.clone(), v).is_some() {
                        self.pos = key_pos;
                        return self.err(format!("duplicate key \"{k}\""));
                    }
                    self.ws();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(Json::Obj(m));
                        }
                        _ => return self.err("expected ',' or '}'"),
                    }
                }
            }
            Some(b'[') => {
                self.pos += 1;
                let mut a = Vec::new();
                self.ws();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(Json::Arr(a));
                }
                loop {
                    a.push(self.value(depth + 1)?);
                    self.ws();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(Json::Arr(a));
                        }
                        _ => return self.err("expected ',' or ']'"),
                    }
                }
            }
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.lit("true", Json::Bool(true)),
            Some(b'f') => self.lit("false", Json::Bool(false)),
            Some(b'n') => self.lit("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => self.err("unexpected character"),
        }
    }

    fn number(&mut self) -> Result<Json, ParseError> {
        let start = self.pos;
        let b = self.s.as_bytes();
        let digits = |p: &mut usize| {
            let s = *p;
            while *p < b.len() && b[*p].is_ascii_digit() {
                *p += 1;
            }
            *p - s
        };
        let mut p = self.pos;
        if b[p] == b'-' {
            p += 1;
        }
        if p < b.len() && b[p] == b'0' {
            p += 1;
        } else if digits(&mut p) == 0 {
            return self.err("invalid number");
        }
        if p < b.len() && b[p] == b'.' {
            p += 1;
            if digits(&mut p) == 0 {
                return self.err("invalid number");
            }
        }
        if p < b.len() && (b[p] == b'e' || b[p] == b'E') {
            p += 1;
            if p < b.len() && (b[p] == b'+' || b[p] == b'-') {
                p += 1;
            }
            if digits(&mut p) == 0 {
                return self.err("invalid number");
            }
        }
        self.pos = p;
        match self.s[start..p].parse::<f64>() {
            Ok(v) if v.is_finite() => Ok(Json::Num(v)),
            _ => {
                self.pos = start;
                self.err("number out of range")
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, ParseError> {
        let h = self.s.get(self.pos..self.pos + 4).filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()));
        match h {
            Some(h) => {
                self.pos += 4;
                Ok(u32::from_str_radix(h, 16).expect("hex checked"))
            }
            None => self.err("invalid \\u escape"),
        }
    }

    fn string(&mut self) -> Result<String, ParseError> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            let Some(c) = self.s[self.pos..].chars().next() else {
                return self.err("unterminated string");
            };
            match c {
                '"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                '\\' => {
                    self.pos += 1;
                    let Some(e) = self.peek() else { return self.err("unterminated string") };
                    self.pos += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{08}'),
                        b'f' => out.push('\u{0c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let cp = if (0xD800..0xDC00).contains(&hi) {
                                if !self.s[self.pos..].starts_with("\\u") {
                                    return self.err("unpaired surrogate");
                                }
                                self.pos += 2;
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return self.err("unpaired surrogate");
                                }
                                0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                            } else {
                                hi
                            };
                            match char::from_u32(cp) {
                                Some(ch) => out.push(ch),
                                None => return self.err("invalid unicode escape"),
                            }
                        }
                        _ => return self.err("invalid escape"),
                    }
                }
                c if (c as u32) < 0x20 => return self.err("control character in string"),
                c => {
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }
}

fn parse_json(s: &str) -> Result<Json, ParseError> {
    let mut p = Parser { s, pos: 0 };
    let v = p.value(0)?;
    p.ws();
    if p.pos != s.len() {
        return p.err("trailing characters after document");
    }
    Ok(v)
}

// ---------------------------------------------------------------------------
// Schema validation: JSON -> Document
// ---------------------------------------------------------------------------

type Map = BTreeMap<String, Json>;

fn field(path: &str, key: &str) -> String {
    format!("{path}.{key}")
}

fn as_obj<'a>(v: &'a Json, path: &str) -> Result<&'a Map, ParseError> {
    match v {
        Json::Obj(m) => Ok(m),
        _ => Err(ParseError::new(path, "expected an object")),
    }
}

fn as_arr<'a>(v: &'a Json, path: &str) -> Result<&'a [Json], ParseError> {
    match v {
        Json::Arr(a) => Ok(a),
        _ => Err(ParseError::new(path, "expected an array")),
    }
}

fn as_str<'a>(v: &'a Json, path: &str) -> Result<&'a str, ParseError> {
    match v {
        Json::Str(s) => Ok(s),
        _ => Err(ParseError::new(path, "expected a string")),
    }
}

fn as_num(v: &Json, path: &str) -> Result<f64, ParseError> {
    match v {
        Json::Num(n) => Ok(*n),
        _ => Err(ParseError::new(path, "expected a number")),
    }
}

fn as_bool(v: &Json, path: &str) -> Result<bool, ParseError> {
    match v {
        Json::Bool(b) => Ok(*b),
        _ => Err(ParseError::new(path, "expected a boolean")),
    }
}

fn req<'a>(m: &'a Map, key: &str, path: &str) -> Result<&'a Json, ParseError> {
    m.get(key).ok_or_else(|| ParseError::new(field(path, key), "missing required field"))
}

fn only_keys(m: &Map, allowed: &[&str], path: &str) -> Result<(), ParseError> {
    match m.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(ParseError::new(field(path, k), "unknown field")),
        None => Ok(()),
    }
}

fn req_num(m: &Map, key: &str, path: &str) -> Result<f64, ParseError> {
    as_num(req(m, key, path)?, &field(path, key))
}

fn parse_id(s: &str, path: &str) -> Result<NodeId, ParseError> {
    if s.len() == 32 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
        Ok(NodeId(u128::from_str_radix(s, 16).expect("hex checked")))
    } else {
        Err(ParseError::new(path, "expected a node id of 32 lowercase hex digits"))
    }
}

fn parse_paint(v: &Json, path: &str) -> Result<Paint, ParseError> {
    let m = as_obj(v, path)?;
    let ty = as_str(req(m, "type", path)?, &field(path, "type"))?;
    match ty {
        "solid" => {
            only_keys(m, &["type", "color"], path)?;
            let cp = field(path, "color");
            let c = as_obj(req(m, "color", path)?, &cp)?;
            only_keys(c, &["r", "g", "b", "a"], &cp)?;
            Ok(Paint::Solid(Rgba {
                r: req_num(c, "r", &cp)?,
                g: req_num(c, "g", &cp)?,
                b: req_num(c, "b", &cp)?,
                a: req_num(c, "a", &cp)?,
            }))
        }
        "image" => {
            only_keys(m, &["type", "hash"], path)?;
            let hp = field(path, "hash");
            let h = as_str(req(m, "hash", path)?, &hp)?;
            if h.len() == 64 && h.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
                Ok(Paint::Image { hash: h.to_string() })
            } else {
                Err(ParseError::new(hp, "expected a SHA-256 hash of 64 lowercase hex digits"))
            }
        }
        other => Err(ParseError::new(field(path, "type"), format!("unknown paint type \"{other}\""))),
    }
}

fn parse_paints(v: &Json, path: &str) -> Result<Vec<Paint>, ParseError> {
    as_arr(v, path)?.iter().enumerate().map(|(i, p)| parse_paint(p, &format!("{path}[{i}]"))).collect()
}

fn parse_strokes(v: &Json, path: &str) -> Result<Vec<Stroke>, ParseError> {
    as_arr(v, path)?
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let p = format!("{path}[{i}]");
            let m = as_obj(s, &p)?;
            only_keys(m, &["paint", "width"], &p)?;
            Ok(Stroke {
                paint: parse_paint(req(m, "paint", &p)?, &field(&p, "paint"))?,
                width: req_num(m, "width", &p)?,
            })
        })
        .collect()
}

fn parse_text(v: &Json, path: &str) -> Result<TextProps, ParseError> {
    let m = as_obj(v, path)?;
    only_keys(m, &["align", "autoWidth", "family", "letterSpacing", "lineHeight", "size", "string", "weight"], path)?;
    let ap = field(path, "align");
    let align = match as_str(req(m, "align", path)?, &ap)? {
        "left" => TextAlign::Left,
        "center" => TextAlign::Center,
        "right" => TextAlign::Right,
        other => return Err(ParseError::new(ap, format!("unknown alignment \"{other}\""))),
    };
    let w = req_num(m, "weight", path)?;
    if w.fract() != 0.0 || !(0.0..=f64::from(u16::MAX)).contains(&w) {
        return Err(ParseError::new(field(path, "weight"), "expected an integer from 0 to 65535"));
    }
    Ok(TextProps {
        string: as_str(req(m, "string", path)?, &field(path, "string"))?.to_string(),
        family: as_str(req(m, "family", path)?, &field(path, "family"))?.to_string(),
        size: req_num(m, "size", path)?,
        weight: w as u16,
        line_height: req_num(m, "lineHeight", path)?,
        letter_spacing: req_num(m, "letterSpacing", path)?,
        align,
        auto_width: match m.get("autoWidth") {
            Some(v) => as_bool(v, &field(path, "autoWidth"))?,
            None => false,
        },
    })
}

fn parse_shape_fields(
    m: &BTreeMap<String, Json>,
    kind: NodeKind,
    d: &mut NodeData,
    path: &str,
) -> Result<(), ParseError> {
    let allowed = |key: &str, ok: bool| -> Result<(), ParseError> {
        if m.contains_key(key) && !ok {
            return Err(ParseError::new(field(path, key), "not valid for this node kind"));
        }
        Ok(())
    };
    allowed("pointCount", matches!(kind, NodeKind::Polygon | NodeKind::Star))?;
    allowed("innerRatio", kind == NodeKind::Star)?;
    allowed("flip", matches!(kind, NodeKind::Line | NodeKind::Arrow))?;
    if let Some(v) = m.get("pointCount") {
        let p = field(path, "pointCount");
        let n = as_num(v, &p)?;
        let (lo, hi) = (f64::from(crate::shape::MIN_POINTS), f64::from(crate::shape::MAX_POINTS));
        if n.fract() != 0.0 || !(lo..=hi).contains(&n) {
            return Err(ParseError::new(p, format!("expected an integer from {lo} to {hi}")));
        }
        d.point_count = n as u32;
    }
    if let Some(v) = m.get("innerRatio") {
        let p = field(path, "innerRatio");
        let n = as_num(v, &p)?;
        if !(n > 0.0 && n < 1.0) {
            return Err(ParseError::new(p, "expected a number between 0 and 1 (exclusive)"));
        }
        d.inner_ratio = n;
    }
    if let Some(v) = m.get("flip") {
        d.flip = as_bool(v, &field(path, "flip"))?;
    }
    Ok(())
}

fn parse_node(id: NodeId, v: &Json, path: &str) -> Result<(NodeData, Vec<NodeId>), ParseError> {
    let m = as_obj(v, path)?;
    only_keys(
        m,
        &[
            "bindings", "children", "component", "cornerRadius", "fillStyle", "fills", "flip", "h", "innerRatio", "interactions",
            "isComponent", "kind", "locked", "name", "opacity", "overrides", "page", "path", "pointCount", "prototype",
            "source", "strokeStyle", "strokes", "styles", "text", "textStyle", "variables", "visible", "w", "x", "y",
        ],
        path,
    )?;
    let kp = field(path, "kind");
    let kind = match as_str(req(m, "kind", path)?, &kp)? {
        "frame" => NodeKind::Frame,
        "rectangle" => NodeKind::Rectangle,
        "ellipse" => NodeKind::Ellipse,
        "text" => NodeKind::Text,
        "line" => NodeKind::Line,
        "arrow" => NodeKind::Arrow,
        "polygon" => NodeKind::Polygon,
        "star" => NodeKind::Star,
        "vector" => NodeKind::Vector,
        "instance" => NodeKind::Instance,
        other => return Err(ParseError::new(kp, format!("unknown node kind \"{other}\""))),
    };
    let mut d = NodeData::new(id, kind, 0.0, 0.0, 0.0, 0.0);
    d.x = req_num(m, "x", path)?;
    d.y = req_num(m, "y", path)?;
    d.w = req_num(m, "w", path)?;
    d.h = req_num(m, "h", path)?;
    d.name = as_str(req(m, "name", path)?, &field(path, "name"))?.to_string();
    d.visible = as_bool(req(m, "visible", path)?, &field(path, "visible"))?;
    d.locked = as_bool(req(m, "locked", path)?, &field(path, "locked"))?;
    d.opacity = req_num(m, "opacity", path)?;
    d.corner_radius = req_num(m, "cornerRadius", path)?;
    d.fills = parse_paints(req(m, "fills", path)?, &field(path, "fills"))?;
    d.strokes = parse_strokes(req(m, "strokes", path)?, &field(path, "strokes"))?;

    parse_shape_fields(m, kind, &mut d, path)?;
    match (kind == NodeKind::Instance, m.get("component")) {
        (true, Some(c)) => {
            let p = field(path, "component");
            d.component = Some(parse_id(as_str(c, &p)?, &p)?);
        }
        (true, None) => return Err(ParseError::new(field(path, "component"), "instances require a component")),
        (false, Some(_)) => return Err(ParseError::new(field(path, "component"), "only instances may have a component")),
        (false, None) => {}
    }
    if let Some(v) = m.get("isComponent") {
        let p = field(path, "isComponent");
        d.is_component = as_bool(v, &p)?;
        if d.is_component && kind != NodeKind::Frame {
            return Err(ParseError::new(p, "only frames may be components"));
        }
    }
    if let Some(v) = m.get("source") {
        let p = field(path, "source");
        d.source = Some(parse_id(as_str(v, &p)?, &p)?);
    }
    if let Some(v) = m.get("overrides") {
        let p = field(path, "overrides");
        for (i, o) in as_arr(v, &p)?.iter().enumerate() {
            d.overrides.push(as_str(o, &format!("{p}[{i}]"))?.to_string());
        }
    }
    if let Some(p) = m.get("page") {
        d.page = parse_page(p, &field(path, "page"))?;
    }
    if let Some(p) = m.get("styles") {
        d.styles = parse_styles(p, &field(path, "styles"))?;
    }
    if let Some(p) = m.get("variables") {
        d.variables = parse_variables(p, &field(path, "variables"))?;
    }
    for (key, slot) in [("fillStyle", &mut d.fill_style), ("strokeStyle", &mut d.stroke_style), ("textStyle", &mut d.text_style)] {
        if let Some(v) = m.get(key) {
            let p = field(path, key);
            if key == "textStyle" && kind != NodeKind::Text {
                return Err(ParseError::new(p, "only text nodes may have a text style"));
            }
            *slot = Some(as_str(v, &p)?.to_string());
        }
    }
    if let Some(b) = m.get("bindings") {
        let bp = field(path, "bindings");
        for (k, v) in as_obj(b, &bp)? {
            d.bindings.insert(k.clone(), as_str(v, &field(&bp, k))?.to_string());
        }
    }
    if let Some(p) = m.get("prototype") {
        d.prototype = parse_prototype(p, &field(path, "prototype"))?;
    }
    if let Some(i) = m.get("interactions") {
        let ip = field(path, "interactions");
        d.interactions = parse_interactions(i, &ip)?;
        crate::scene::check_interactions_shape(&d.interactions).map_err(|e| ParseError::new(ip, e))?;
    }

    match (kind == NodeKind::Vector, m.get("path")) {
        (true, Some(p)) => d.path = Some(parse_path(p, &field(path, "path"))?),
        (true, None) => return Err(ParseError::new(field(path, "path"), "vector nodes require path data")),
        (false, Some(_)) => return Err(ParseError::new(field(path, "path"), "only vector nodes may have path data")),
        (false, None) => {}
    }

    match (kind == NodeKind::Text, m.get("text")) {
        (true, Some(t)) => d.text = Some(parse_text(t, &field(path, "text"))?),
        (true, None) => return Err(ParseError::new(field(path, "text"), "text nodes require text properties")),
        (false, Some(_)) => {
            return Err(ParseError::new(field(path, "text"), "only text nodes may have text properties"))
        }
        (false, None) => {}
    }

    let mut children = Vec::new();
    match m.get("children") {
        Some(c) => {
            let cp = field(path, "children");
            if !kind.is_container() {
                return Err(ParseError::new(cp, "only frames and instances may have children"));
            }
            for (i, c) in as_arr(c, &cp)?.iter().enumerate() {
                let p = format!("{cp}[{i}]");
                children.push(parse_id(as_str(c, &p)?, &p)?);
            }
        }
        None if kind.is_container() => {
            return Err(ParseError::new(field(path, "children"), "missing required field"))
        }
        None => {}
    }
    Ok((d, children))
}

fn full_patch(d: &NodeData) -> PropPatch {
    PropPatch {
        name: Some(d.name.clone()),
        x: Some(d.x),
        y: Some(d.y),
        w: Some(d.w),
        h: Some(d.h),
        visible: Some(d.visible),
        locked: Some(d.locked),
        opacity: Some(d.opacity),
        fills: Some(d.fills.clone()),
        strokes: Some(d.strokes.clone()),
        corner_radius: Some(d.corner_radius),
        text: None,
        point_count: None,
        inner_ratio: None,
        flip: None,
        path: None,
        page: Some(d.page),
        interactions: None,
        prototype: Some(d.prototype.clone()),
        is_component: None,
        component: None,
        source: None,
        overrides: None,
        styles: Some(d.styles.clone()),
        variables: Some(d.variables.clone()),
        fill_style: Some(d.fill_style.clone()),
        stroke_style: Some(d.stroke_style.clone()),
        text_style: None,
        bindings: None,
    }
}

/// Parses and validates a Stratum_File. Nothing is modified on error.
pub fn from_json(s: &str) -> Result<Document, ParseError> {
    let top = parse_json(s)?;
    let m = as_obj(&top, "$")?;

    // Version first, so a newer file with a different schema reports the mismatch.
    let vp = "formatVersion";
    let ver = as_num(req(m, vp, "$").map_err(|_| ParseError::new(vp, "missing format version"))?, vp)?;
    if ver.fract() != 0.0 || ver < 1.0 {
        return Err(ParseError::new(vp, "expected a positive integer"));
    }
    if ver > FORMAT_VERSION as f64 {
        return Err(ParseError::new(
            vp,
            format!("file format version {ver} is newer than the supported version {FORMAT_VERSION}"),
        ));
    }
    only_keys(m, &["formatVersion", "nodes", "pages", "root"], "$")?;

    let root_id = parse_id(as_str(req(m, "root", "$")?, "root")?, "root")?;
    let nodes_json = as_obj(req(m, "nodes", "$")?, "nodes")?;

    let mut parsed: BTreeMap<NodeId, (NodeData, Vec<NodeId>, String)> = BTreeMap::new();
    for (key, v) in nodes_json {
        let path = format!("nodes.{key}");
        let id = parse_id(key, &path)?;
        let (d, ch) = parse_node(id, v, &path)?;
        parsed.insert(id, (d, ch, path));
    }

    let Some((root_data, _, root_path)) = parsed.get(&root_id) else {
        return Err(ParseError::new("root", "root node is not present in nodes"));
    };
    if root_data.kind != NodeKind::Frame {
        return Err(ParseError::new(field(root_path, "kind"), "root node must be a frame"));
    }

    // Style references must name a style in the root's lists.
    for (d, _, path) in parsed.values() {
        let colour = |key: &str, r: &Option<String>| match r {
            Some(s) if root_data.styles.color(s).is_none() => {
                Err(ParseError::new(field(path, key), format!("colour style \"{s}\" does not exist")))
            }
            _ => Ok(()),
        };
        colour("fillStyle", &d.fill_style)?;
        colour("strokeStyle", &d.stroke_style)?;
        if let Some(s) = d.text_style.as_ref().filter(|s| root_data.styles.text(s).is_none()) {
            return Err(ParseError::new(field(path, "textStyle"), format!("text style \"{s}\" does not exist")));
        }
        for (prop, var) in &d.bindings {
            let bp = field(path, "bindings");
            if d.id == root_id {
                return Err(ParseError::new(bp, "the root node cannot have bindings"));
            }
            crate::scene::check_binding(&root_data.variables, d.kind, prop, var).map_err(|e| ParseError::new(field(&bp, prop), e))?;
        }
    }

    let mut graph = SceneGraph::new(root_id);
    graph
        .apply(Op::SetProps { id: root_id, props: full_patch(root_data) })
        .map_err(|e| ParseError::new(root_path.clone(), format!("{e:?}")))?;

    // Preorder walk from the root, creating nodes parent-first.
    let mut seen: HashSet<NodeId> = HashSet::new();
    seen.insert(root_id);
    let mut stack = vec![root_id];
    while let Some(pid) = stack.pop() {
        let (_, children, ppath) = &parsed[&pid];
        for (i, cid) in children.iter().enumerate() {
            let cpath = format!("{}.children[{i}]", ppath);
            let Some((cdata, _, _)) = parsed.get(cid) else {
                return Err(ParseError::new(cpath, "child id is not present in nodes"));
            };
            if !seen.insert(*cid) {
                return Err(ParseError::new(cpath, "node appears more than once in the hierarchy"));
            }
            if cdata.prototype != PrototypeSettings::default() {
                return Err(ParseError::new(field(&parsed[cid].2, "prototype"), "only the root node may have prototype settings"));
            }
            if cdata.page != PageSettings::default() {
                return Err(ParseError::new(field(&parsed[cid].2, "page"), "only the root node may have page settings"));
            }
            if cdata.styles != Styles::default() {
                return Err(ParseError::new(field(&parsed[cid].2, "styles"), "only the root node may have styles"));
            }
            if cdata.variables != Variables::default() {
                return Err(ParseError::new(field(&parsed[cid].2, "variables"), "only the root node may have variables"));
            }
            graph
                .apply(Op::Create { node: cdata.clone(), parent: pid, index: i })
                .map_err(|e| ParseError::new(cpath, format!("{e:?}")))?;
            stack.push(*cid);
        }
    }
    if let Some((_, _, path)) = parsed.iter().find(|(id, _)| !seen.contains(id)).map(|(_, v)| v) {
        return Err(ParseError::new(path.clone(), "node is not reachable from the root"));
    }
    // Instances must point at an existing main component and may not sit inside it.
    for (id, (d, _, path)) in &parsed {
        if let Some(c) = d.component {
            if !graph.get(c).is_some_and(|m| m.is_component && m.kind == NodeKind::Frame) {
                return Err(ParseError::new(field(path, "component"), "component must be an existing component frame"));
            }
            if graph.parent(*id).is_some_and(|p| graph.instance_cycle(c, p)) {
                return Err(ParseError::new(field(path, "component"), "an instance cannot be placed inside its own component"));
            }
        }
    }

    if !root_data.interactions.is_empty() {
        return Err(ParseError::new(field(root_path, "interactions"), "the root node cannot have interactions"));
    }
    if let Err((id, reason)) = graph.check_prototype() {
        let path = parsed.get(&id).map_or_else(|| "nodes".to_string(), |(_, _, p)| p.clone());
        let key = if id == graph.root() { "prototype" } else { "interactions" };
        return Err(ParseError::new(field(&path, key), reason));
    }

    let pages_json = as_arr(req(m, "pages", "$")?, "pages")?;
    let mut pages = Vec::new();
    for (i, p) in pages_json.iter().enumerate() {
        let path = format!("pages[{i}]");
        let pm = as_obj(p, &path)?;
        only_keys(pm, &["id", "name", "root"], &path)?;
        let ip = field(&path, "id");
        let rp = field(&path, "root");
        let id = parse_id(as_str(req(pm, "id", &path)?, &ip)?, &ip)?;
        let root = parse_id(as_str(req(pm, "root", &path)?, &rp)?, &rp)?;
        if !graph.contains(root) {
            return Err(ParseError::new(rp, "page root is not present in nodes"));
        }
        pages.push(Page { id, name: as_str(req(pm, "name", &path)?, &field(&path, "name"))?.to_string(), root });
    }

    Ok(Document { graph, pages })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Document {
        let mut g = SceneGraph::new(NodeId(0));
        let mut f = NodeData::new(NodeId(1), NodeKind::Frame, 0.0, -0.0, 200.0, 100.5);
        f.name = "Card \"A\"\n".into();
        f.fills.push(Paint::Solid(Rgba { r: 0.1, g: 0.2, b: 0.3, a: 1.0 }));
        g.apply(Op::Create { node: f, parent: NodeId(0), index: 0 }).unwrap();
        let mut t = NodeData::new(NodeId(2), NodeKind::Text, 4.0, 5.0, 50.0, 12.0);
        t.text = Some(TextProps {
            string: "héllo".into(),
            family: "Inter".into(),
            size: 12.0,
            weight: 400,
            line_height: 1.25,
            letter_spacing: 0.0,
            align: TextAlign::Center,
            auto_width: true,
        });
        g.apply(Op::Create { node: t, parent: NodeId(1), index: 0 }).unwrap();
        let mut r = NodeData::new(NodeId(3), NodeKind::Rectangle, 1e-7, 1e21, 1.0, 1.0);
        r.strokes.push(Stroke { paint: Paint::Image { hash: "a".repeat(64) }, width: 2.0 });
        g.apply(Op::Create { node: r, parent: NodeId(0), index: 1 }).unwrap();
        Document { graph: g, pages: vec![Page { id: NodeId(9), name: "Page 1".into(), root: NodeId(1) }] }
    }

    #[test]
    fn round_trips_and_is_canonical() {
        let doc = sample();
        let json = to_canonical_json(&doc);
        assert!(json.ends_with("}\n") && !json.contains('\r'));
        let back = from_json(&json).unwrap();
        // Negative zero normalizes to zero, so compare through a second serialization.
        assert_eq!(to_canonical_json(&back), json);
        assert_eq!(from_json(&to_canonical_json(&back)).unwrap(), back);
        assert!(json.contains("\"y\": 0\n"));
        assert!(json.contains("\"x\": 0.0000001,"));
        assert!(json.contains("\"formatVersion\": 1,"));
    }

    #[test]
    fn new_shape_kinds_round_trip() {
        let mut g = SceneGraph::new(NodeId(0));
        let mut mk = |i: u128, kind: NodeKind, f: &dyn Fn(&mut NodeData)| {
            let mut d = NodeData::new(NodeId(i), kind, 1.0, 2.0, 30.0, 40.0);
            f(&mut d);
            g.apply(Op::Create { node: d, parent: NodeId(0), index: (i - 1) as usize }).unwrap();
        };
        mk(1, NodeKind::Line, &|d| {
            d.flip = true;
            d.strokes.push(Stroke { paint: Paint::Solid(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }), width: 2.0 });
        });
        mk(2, NodeKind::Arrow, &|_| {});
        mk(3, NodeKind::Polygon, &|d| d.point_count = 6);
        mk(4, NodeKind::Star, &|d| {
            d.point_count = 7;
            d.inner_ratio = 0.5;
        });
        let doc = Document { graph: g, pages: vec![] };
        let json = to_canonical_json(&doc);
        assert!(json.contains("\"flip\": true") && json.contains("\"pointCount\": 7") && json.contains("\"innerRatio\": 0.5"));
        let back = from_json(&json).unwrap();
        assert_eq!(back, doc);
        assert_eq!(to_canonical_json(&back), json);
        // Defaults apply when the optional fields are absent.
        let bare = json.replace("      \"pointCount\": 6,\n", "");
        assert_eq!(from_json(&bare).unwrap().graph.get(NodeId(3)).unwrap().point_count, 3);
        // Invalid values are rejected with a path.
        let bad = json.replace("\"pointCount\": 7", "\"pointCount\": 2");
        assert!(from_json(&bad).unwrap_err().path.ends_with(".pointCount"));
        let bad = json.replace("\"innerRatio\": 0.5", "\"innerRatio\": 1.5");
        assert!(from_json(&bad).unwrap_err().path.ends_with(".innerRatio"));
    }

    fn vector_doc() -> Document {
        let mut g = SceneGraph::new(NodeId(0));
        let mut d = NodeData::new(NodeId(1), NodeKind::Vector, 5.0, 6.0, 20.5, 10.25);
        d.path = Some(VectorPath {
            cmds: vec![
                PathCmd::MoveTo((0.5, 0.0)),
                PathCmd::CubicTo((5.0, 0.25), (10.0, 10.0), (20.5, 10.25)),
                PathCmd::LineTo((1.0, 2.0)),
                PathCmd::Close,
                PathCmd::MoveTo((3.0, 3.0)),
                PathCmd::LineTo((4.0, 4.5)),
            ],
            width: 20.5,
            height: 10.25,
        });
        g.apply(Op::Create { node: d, parent: NodeId(0), index: 0 }).unwrap();
        Document { graph: g, pages: vec![] }
    }

    #[test]
    fn vector_paths_round_trip() {
        let doc = vector_doc();
        let json = to_canonical_json(&doc);
        assert!(json.contains("\"formatVersion\": 1,") && json.contains("\"op\": \"cubic\""));
        let back = from_json(&json).unwrap();
        assert_eq!(back, doc);
        assert_eq!(to_canonical_json(&back), json);
        // Files without any vector node carry no path field.
        assert!(!to_canonical_json(&sample()).contains("\"path\""));
    }

    #[test]
    fn invalid_vector_paths_are_rejected() {
        let json = to_canonical_json(&vector_doc());
        let err = |s: String| from_json(&s).unwrap_err();
        // First command not a move.
        let bad = json.replacen("\"op\": \"move\"", "\"op\": \"line\"", 1);
        assert!(err(bad).path.ends_with(".path"));
        // Unknown command, missing field, extra field, non-finite/oversized number.
        assert!(err(json.replacen("\"cubic\"", "\"arc\"", 1)).path.ends_with(".op"));
        assert!(err(json.replacen("\"c1x\"", "\"c1z\"", 1)).path.contains(".commands["));
        assert!(err(json.replacen("\"op\": \"close\"", "\"op\": \"close\",\n          \"x\": 1", 1)).path.ends_with(".x"));
        assert!(err(json.replacen("\"width\": 20.5\n", "\"width\": 1e300\n", 1)).path.ends_with(".path"));
        // Missing path on a vector, and a path on a rectangle.
        let start = json.find("\"path\"").unwrap();
        let end = json[start..].find("\n      },\n").unwrap() + start + "\n      },\n".len();
        let missing = format!("{}{}", &json[..start], &json[end..]);
        assert!(err(missing).path.ends_with(".path"));
        assert!(err(json.replacen("\"kind\": \"vector\"", "\"kind\": \"rectangle\"", 1)).path.ends_with(".path"));
    }

    #[test]
    fn keys_are_sorted() {
        let json = to_canonical_json(&sample());
        let a = json.find("\"formatVersion\"").unwrap();
        let b = json.find("\"nodes\"").unwrap();
        let c = json.find("\"pages\"").unwrap();
        assert!(a < b && b < c);
    }

    #[test]
    fn rejects_newer_version() {
        let e = from_json("{\"formatVersion\": 2}").unwrap_err();
        assert_eq!(e.path, "formatVersion");
        assert!(e.reason.contains("newer"));
    }

    #[test]
    fn rejects_malformed_with_location() {
        let e = from_json("{\n  \"formatVersion\": 1,\n").unwrap_err();
        assert!(e.path.starts_with("line 3"));
        let json = to_canonical_json(&sample()).replace("\"kind\": \"text\"", "\"kind\": \"blob\"");
        let e = from_json(&json).unwrap_err();
        assert!(e.path.ends_with(".kind"), "{e}");
        let json = to_canonical_json(&sample()).replace("\"visible\": true", "\"visible\": 1");
        assert!(from_json(&json).unwrap_err().path.ends_with(".visible"));
    }

    #[test]
    fn rejects_dangling_and_unreachable_nodes() {
        let json = to_canonical_json(&sample());
        let child = id_str(NodeId(3));
        let bad = json.replacen(&format!("\"{child}\""), &format!("\"{}\"", id_str(NodeId(77))), 1);
        assert!(from_json(&bad).is_err());
    }

    fn custom_page() -> PageSettings {
        PageSettings {
            color: Rgba { r: 0.25, g: 0.5, b: 0.75, a: 1.0 },
            opacity: 0.5,
            visible: false,
            show_in_exports: true,
        }
    }

    #[test]
    fn page_settings_round_trip_and_default_omits_the_field() {
        let mut g = SceneGraph::new(NodeId(0));
        let plain = to_canonical_json(&Document { graph: g.clone(), pages: vec![] });
        assert!(!plain.contains("\"page\""), "default page settings are omitted");
        assert_eq!(from_json(&plain).unwrap().graph.page_settings(), PageSettings::default());

        g.apply(Op::SetProps { id: NodeId(0), props: PropPatch { page: Some(custom_page()), ..Default::default() } }).unwrap();
        let doc = Document { graph: g, pages: vec![] };
        let json = to_canonical_json(&doc);
        assert!(json.contains("\"showInExports\": true"));
        let back = from_json(&json).unwrap();
        assert_eq!(back.graph.page_settings(), custom_page());
        assert_eq!(to_canonical_json(&back), json);
    }

    #[test]
    fn page_settings_partial_and_misplaced_fields() {
        let mut g = SceneGraph::new(NodeId(0));
        g.apply(Op::SetProps { id: NodeId(0), props: PropPatch { page: Some(custom_page()), ..Default::default() } }).unwrap();
        let json = to_canonical_json(&Document { graph: g, pages: vec![] });
        // Missing page fields take their defaults.
        let start = json.find("\"page\"").unwrap();
        let end = json[start..].find("\"pointCount\"").map_or_else(|| json[start..].find("\"strokes\"").unwrap(), |e| e) + start;
        let partial = format!("{}\"page\": {{ \"opacity\": 0.25 }},\n    {}", &json[..start], &json[end..]);
        let p = from_json(&partial).unwrap().graph.page_settings();
        assert_eq!((p.opacity, p.visible, p.color), (0.25, true, PageSettings::default().color));
        // Unknown page key is rejected.
        let bad = json.replacen("\"showInExports\"", "\"bogus\"", 1);
        assert!(from_json(&bad).is_err());
    }

    fn proto_doc() -> Document {
        use crate::scene::{Device, Flow};
        let mut g = SceneGraph::new(NodeId(0));
        for (i, idx) in [(1u128, 0usize), (2, 1)] {
            g.apply(Op::Create { node: NodeData::new(NodeId(i), NodeKind::Frame, 0.0, 0.0, 100.0, 100.0), parent: NodeId(0), index: idx }).unwrap();
        }
        let mut r = NodeData::new(NodeId(3), NodeKind::Rectangle, 0.0, 0.0, 10.0, 10.0);
        let t = |kind, ms| Transition { kind, duration_ms: ms, easing: Easing::EaseInOut };
        r.interactions = vec![
            Interaction {
                id: "a".into(),
                trigger: Trigger::AfterDelay { ms: 1500 },
                action: Action::Navigate { target: NodeId(2) },
                transition: t(TransitionKind::Push { dir: Direction::Left }, 400),
            },
            Interaction { id: "b".into(), trigger: Trigger::OnHover, action: Action::Back, transition: Transition::default() },
            Interaction {
                id: "c".into(),
                trigger: Trigger::WhilePressing,
                action: Action::OpenUrl { url: "mailto:a@b.c".into() },
                transition: t(TransitionKind::Dissolve, 0),
            },
            Interaction {
                id: "d".into(),
                trigger: Trigger::OnClick,
                action: Action::ScrollTo { target: NodeId(1) },
                transition: t(TransitionKind::SlideOut { dir: Direction::Up }, 60_000),
            },
        ];
        g.apply(Op::Create { node: r, parent: NodeId(1), index: 0 }).unwrap();
        let proto = PrototypeSettings {
            flows: vec![Flow { id: "f".into(), name: "Main \"flow\"".into(), start: NodeId(1) }],
            device: Some(Device { preset: "iPhone 15".into(), w: 393.0, h: 852.0 }),
            background: Rgba { r: 1.0, g: 0.5, b: 0.0, a: 1.0 },
        };
        g.apply(Op::SetProps { id: NodeId(0), props: PropPatch { prototype: Some(proto), ..Default::default() } }).unwrap();
        Document { graph: g, pages: vec![] }
    }

    #[test]
    fn prototype_round_trips_and_defaults_are_omitted() {
        let plain = to_canonical_json(&sample());
        assert!(!plain.contains("\"prototype\"") && !plain.contains("\"interactions\""));
        let doc = proto_doc();
        let json = to_canonical_json(&doc);
        assert!(json.contains("\"afterDelay\"") && json.contains("\"direction\": \"left\""));
        let back = from_json(&json).unwrap();
        assert_eq!(back, doc);
        assert_eq!(to_canonical_json(&back), json);
    }

    #[test]
    fn invalid_prototype_data_is_rejected() {
        let json = to_canonical_json(&proto_doc());
        let err = |s: String| from_json(&s).unwrap_err();
        let bad = |from: &str, to: &str| {
            assert!(json.contains(from), "{from}");
            json.replacen(from, to, 1)
        };
        let n2 = id_str(NodeId(2));
        let n3 = id_str(NodeId(3));
        let n77 = id_str(NodeId(77));
        // Dangling or non-frame navigate target, dangling flow start, non-frame flow start.
        assert!(err(bad(&format!("\"target\": \"{n2}\""), &format!("\"target\": \"{n77}\""))).path.ends_with(".interactions"));
        assert!(err(bad(&format!("\"target\": \"{n2}\""), &format!("\"target\": \"{n3}\""))).path.ends_with(".interactions"));
        assert!(err(bad(&format!("\"start\": \"{}\"", id_str(NodeId(1))), &format!("\"start\": \"{n77}\""))).path.ends_with(".prototype"));
        assert!(err(bad(&format!("\"start\": \"{}\"", id_str(NodeId(1))), &format!("\"start\": \"{n3}\""))).path.ends_with(".prototype"));
        // Bad URL, out-of-range values, duplicate ids, unknown keys and names.
        assert!(err(bad("mailto:a@b.c", "ftp://x")).path.ends_with(".interactions"));
        assert!(err(bad("\"ms\": 1500", "\"ms\": 60001")).path.ends_with(".ms"));
        assert!(err(bad("\"durationMs\": 400", "\"durationMs\": -1")).path.ends_with(".durationMs"));
        assert!(err(bad("\"id\": \"b\"", "\"id\": \"a\"")).path.ends_with(".interactions"));
        assert!(err(bad("\"easing\": \"easeInOut\"", "\"easing\": \"bounce\"")).path.ends_with(".easing"));
        assert!(err(bad("\"type\": \"back\"", "\"type\": \"back\",\n            \"x\": 1")).path.ends_with(".x"));
        assert!(err(bad("\"preset\"", "\"presets\"")).path.contains("device"));
    }

    #[test]
    fn prototype_on_a_non_root_node_is_rejected() {
        let json = to_canonical_json(&proto_doc());
        let n1 = id_str(NodeId(1));
        let at = json.find(&format!("\"{n1}\": {{")).unwrap() + n1.len() + 5;
        let injected = format!("{}\n      \"prototype\": {{ \"device\": {{ \"h\": 1, \"preset\": \"p\", \"w\": 1 }} }},{}", &json[..at], &json[at..]);
        assert!(from_json(&injected).unwrap_err().path.ends_with(".prototype"));
        let root = id_str(NodeId(0));
        let at = json.find(&format!("\"{root}\": {{")).unwrap() + root.len() + 5;
        let injected = format!("{}\n      \"interactions\": [{{ \"action\": {{ \"type\": \"back\" }}, \"id\": \"x\" }}],{}", &json[..at], &json[at..]);
        assert!(from_json(&injected).unwrap_err().path.ends_with(".interactions"));
    }

    fn component_doc() -> Document {
        use crate::scene::create_instance_ops;
        let mut g = SceneGraph::new(NodeId(0));
        let mut f = NodeData::new(NodeId(1), NodeKind::Frame, 0.0, 0.0, 100.0, 100.0);
        f.is_component = true;
        g.apply(Op::Create { node: f, parent: NodeId(0), index: 0 }).unwrap();
        g.apply(Op::Create { node: NodeData::new(NodeId(2), NodeKind::Rectangle, 1.0, 2.0, 10.0, 10.0), parent: NodeId(1), index: 0 }).unwrap();
        let mut n = 100u128;
        let (ops, inst) = create_instance_ops(&g, NodeId(1), NodeId(0), 1, (200.0, 0.0), || {
            n += 1;
            NodeId(n)
        })
        .unwrap();
        g.apply(Op::Batch(ops)).unwrap();
        let copy = g.children(inst)[0];
        g.apply(Op::SetProps { id: copy, props: PropPatch { opacity: Some(0.5), ..Default::default() } }).unwrap();
        Document { graph: g, pages: vec![] }
    }

    #[test]
    fn components_and_instances_round_trip_and_are_omitted_when_unused() {
        let doc = component_doc();
        let json = to_canonical_json(&doc);
        for key in ["\"isComponent\": true", "\"kind\": \"instance\"", "\"component\":", "\"source\":", "\"overrides\": ["] {
            assert!(json.contains(key), "missing {key}");
        }
        let back = from_json(&json).unwrap();
        assert_eq!(back, doc);
        assert_eq!(to_canonical_json(&back), json);
        let plain = to_canonical_json(&sample());
        assert!(!["isComponent", "\"component\"", "\"source\"", "overrides"].iter().any(|k| plain.contains(k)));
    }

    #[test]
    fn invalid_component_links_are_rejected() {
        let json = to_canonical_json(&component_doc());
        let main = id_str(NodeId(1));
        // The component must exist and be a main component.
        let not_main = json.replacen("\"isComponent\": true,\n", "", 1);
        assert!(from_json(&not_main).unwrap_err().path.ends_with(".component"));
        let missing = json.replacen(&format!("\"component\": \"{main}\""), &format!("\"component\": \"{}\"", id_str(NodeId(77))), 1);
        assert!(from_json(&missing).unwrap_err().path.ends_with(".component"));
        // Only instances carry a component, and only frames can be components.
        let on_rect = json.replacen("\"kind\": \"instance\"", "\"kind\": \"rectangle\"", 1);
        assert!(from_json(&on_rect).is_err());
        let comp_rect = json.replacen("\"kind\": \"rectangle\"", "\"isComponent\": true,\n      \"kind\": \"rectangle\"", 1);
        assert!(from_json(&comp_rect).is_err());
        // An instance inside its own component is a cycle.
        let inner = id_str(NodeId(101));
        let looped = json.replacen(&format!("\"children\": [\n        \"{}\"\n      ]", id_str(NodeId(2))), &format!("\"children\": [\n        \"{}\",\n        \"{}\"\n      ]", id_str(NodeId(2)), inner), 1);
        assert_ne!(looped, json);
        assert!(from_json(&looped).is_err());
    }

    fn styles_doc() -> Document {
        use crate::scene::{ColorStyle, TextStyle};
        let mut doc = sample();
        let styles = Styles {
            colors: vec![ColorStyle { id: "c1".into(), name: "Brand".into(), color: Rgba { r: 0.1, g: 0.2, b: 0.3, a: 0.5 } }],
            texts: vec![TextStyle {
                id: "t1".into(),
                name: "Body".into(),
                family: "Noto Sans".into(),
                size: 14.0,
                weight: 500,
                line_height: 1.5,
                letter_spacing: 0.25,
                align: TextAlign::Right,
            }],
        };
        let g = &mut doc.graph;
        g.apply(Op::SetProps { id: NodeId(0), props: PropPatch { styles: Some(styles), ..Default::default() } }).unwrap();
        let props = PropPatch { fill_style: Some(Some("c1".into())), stroke_style: Some(Some("c1".into())), ..Default::default() };
        g.apply(Op::SetProps { id: NodeId(1), props }).unwrap();
        g.apply(Op::SetProps { id: NodeId(2), props: PropPatch { text_style: Some(Some("t1".into())), ..Default::default() } }).unwrap();
        doc
    }

    #[test]
    fn styles_round_trip_and_are_omitted_when_unused() {
        let doc = styles_doc();
        let json = to_canonical_json(&doc);
        for key in ["\"styles\":", "\"fillStyle\": \"c1\"", "\"strokeStyle\": \"c1\"", "\"textStyle\": \"t1\""] {
            assert!(json.contains(key), "missing {key}");
        }
        let back = from_json(&json).unwrap();
        assert_eq!(back, doc);
        assert_eq!(to_canonical_json(&back), json);
        let plain = to_canonical_json(&sample());
        assert!(!["styles", "fillStyle", "strokeStyle", "textStyle"].iter().any(|k| plain.contains(k)));
    }

    #[test]
    fn invalid_styles_and_references_are_rejected() {
        let json = to_canonical_json(&styles_doc());
        let err = |s: String| from_json(&s).unwrap_err();
        // References must exist.
        assert!(err(json.replacen("\"fillStyle\": \"c1\"", "\"fillStyle\": \"nope\"", 1)).path.ends_with(".fillStyle"));
        assert!(err(json.replacen("\"textStyle\": \"t1\"", "\"textStyle\": \"c1\"", 1)).path.ends_with(".textStyle"));
        // Style lists are validated.
        assert!(err(json.replacen("\"name\": \"Body\"", "\"name\": \"\"", 1)).path.ends_with(".styles"));
        assert!(err(json.replacen("\"id\": \"t1\"", "\"id\": \"c1\"", 1).replacen("\"textStyle\": \"t1\"", "\"textStyle\": \"c1\"", 1)).path.ends_with(".styles"));
        assert!(err(json.replacen("\"weight\": 500", "\"weight\": 450", 1)).path.ends_with(".styles"));
        assert!(err(json.replacen("\"a\": 0.5", "\"a\": 2", 1)).path.ends_with(".styles"));
        // Only the root holds styles, and only text nodes have a text style.
        let n1 = id_str(NodeId(1));
        let at = json.find(&format!("\"{n1}\": {{")).unwrap() + n1.len() + 5;
        let injected = format!("{}\n      \"styles\": {{ \"colors\": [{{ \"color\": {{ \"a\": 1, \"b\": 0, \"g\": 0, \"r\": 0 }}, \"id\": \"z\", \"name\": \"Z\" }}] }},{}", &json[..at], &json[at..]);
        assert!(err(injected).path.ends_with(".styles"));
        let on_frame = json.replacen("\"fillStyle\": \"c1\"", "\"textStyle\": \"t1\"", 1);
        assert!(err(on_frame).path.ends_with(".textStyle"));
    }

    fn variables_doc() -> Document {
        let mut doc = sample();
        let mut values = BTreeMap::new();
        values.insert("m1".to_string(), VarValue::Color(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
        values.insert("m2".to_string(), VarValue::Color(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.5 }));
        let num = |v: f64| [("m1".to_string(), VarValue::Number(v)), ("m2".to_string(), VarValue::Number(v * 2.0))].into_iter().collect();
        let txt = [("m1".to_string(), VarValue::Str("Hi \"you\"".into())), ("m2".to_string(), VarValue::Str(String::new()))].into_iter().collect();
        let flag = [("m1".to_string(), VarValue::Bool(true)), ("m2".to_string(), VarValue::Bool(false))].into_iter().collect();
        let vars = Variables {
            collections: vec![VarCollection {
                id: "col1".into(),
                name: "Theme".into(),
                modes: vec![Mode { id: "m1".into(), name: "Light".into() }, Mode { id: "m2".into(), name: "Dark".into() }],
                active_mode: "m2".into(),
                variables: vec![
                    Variable { id: "v1".into(), name: "brand/bg".into(), kind: VarKind::Color, values },
                    Variable { id: "v2".into(), name: "space".into(), kind: VarKind::Number, values: num(4.5) },
                    Variable { id: "v3".into(), name: "title".into(), kind: VarKind::String, values: txt },
                    Variable { id: "v4".into(), name: "dense".into(), kind: VarKind::Boolean, values: flag },
                ],
            }],
        };
        doc.graph.apply(Op::SetProps { id: NodeId(0), props: PropPatch { variables: Some(vars), ..Default::default() } }).unwrap();
        doc
    }

    #[test]
    fn variables_round_trip_and_are_omitted_when_empty() {
        let doc = variables_doc();
        let json = to_canonical_json(&doc);
        assert!(json.contains("\"variables\":") && json.contains("\"activeMode\": \"m2\"") && json.contains("\"kind\": \"boolean\""));
        let back = from_json(&json).unwrap();
        assert_eq!(back, doc);
        assert_eq!(to_canonical_json(&back), json);
        assert_eq!(back.graph.variables().resolved_value("v1"), Some(&VarValue::Color(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.5 })));
        // Files without variables (every older file) load and write no key.
        let plain = to_canonical_json(&sample());
        assert!(!plain.contains("variables"));
        assert_eq!(from_json(&plain).unwrap().graph.variables(), &Variables::default());
    }

    #[test]
    fn invalid_variables_are_rejected() {
        let json = to_canonical_json(&variables_doc());
        let err = |s: String| from_json(&s).unwrap_err();
        let bad = |from: &str, to: &str| {
            assert!(json.contains(from), "{from}");
            json.replacen(from, to, 1)
        };
        assert!(err(bad("\"activeMode\": \"m2\"", "\"activeMode\": \"nope\"")).path.ends_with(".variables"));
        assert!(err(bad("\"name\": \"Theme\"", "\"name\": \"\"")).path.ends_with(".variables"));
        assert!(err(bad("\"name\": \"Dark\"", "\"name\": \"Light\"")).path.ends_with(".variables"));
        assert!(err(bad("\"id\": \"v2\"", "\"id\": \"v1\"")).path.ends_with(".variables"));
        assert!(err(bad("\"name\": \"space\"", "\"name\": \"title\"")).path.ends_with(".variables"));
        assert!(err(bad("\"a\": 0.5", "\"a\": 2")).path.ends_with(".variables"));
        assert!(err(bad("\"kind\": \"number\"", "\"kind\": \"vector\"")).path.ends_with(".kind"));
        assert!(err(bad("\"kind\": \"number\"", "\"kind\": \"string\"")).path.contains("values"), "value type mismatch");
        // A mode without a value for it.
        assert!(err(bad("\"m2\": 9", "\"m3\": 9")).path.ends_with(".variables"));
        assert!(err(bad("\"modes\": [", "\"extra\": 1, \"modes\": [")).path.ends_with(".extra"));
        // Only the root holds variables.
        let n1 = id_str(NodeId(1));
        let at = json.find(&format!("\"{n1}\": {{")).unwrap() + n1.len() + 5;
        let injected = format!("{}\n      \"variables\": {{ \"collections\": [{{ \"activeMode\": \"q\", \"id\": \"z\", \"modes\": [{{ \"id\": \"q\", \"name\": \"M\" }}], \"name\": \"Z\", \"variables\": [] }}] }},{}", &json[..at], &json[at..]);
        assert!(err(injected).path.ends_with(".variables"));
    }

    fn bindings_doc() -> Document {
        let mut doc = variables_doc();
        let bind = |g: &mut SceneGraph, id: u128, pairs: &[(&str, &str)]| {
            let b = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            g.apply(Op::SetProps { id: NodeId(id), props: PropPatch { bindings: Some(b), ..Default::default() } }).unwrap();
        };
        bind(&mut doc.graph, 1, &[("fill", "v1"), ("width", "v2"), ("visible", "v4")]);
        bind(&mut doc.graph, 2, &[("text", "v3")]);
        doc
    }

    #[test]
    fn bindings_round_trip_and_are_omitted_when_empty() {
        let doc = bindings_doc();
        let json = to_canonical_json(&doc);
        assert!(json.contains("\"bindings\":") && json.contains("\"fill\": \"v1\""));
        let back = from_json(&json).unwrap();
        assert_eq!(back, doc);
        assert_eq!(to_canonical_json(&back), json);
        assert_eq!(back.graph.get(NodeId(2)).unwrap().bindings.get("text").map(String::as_str), Some("v3"));
        assert!(!to_canonical_json(&variables_doc()).contains("bindings"), "files without bindings are unchanged");
    }

    #[test]
    fn invalid_bindings_are_rejected() {
        let json = to_canonical_json(&bindings_doc());
        let err = |from: &str, to: &str| {
            assert!(json.contains(from), "{from}");
            from_json(&json.replacen(from, to, 1)).unwrap_err()
        };
        assert!(err("\"fill\": \"v1\"", "\"fill\": \"nope\"").path.contains("bindings"), "unknown variable");
        assert!(err("\"fill\": \"v1\"", "\"fill\": \"v2\"").path.contains("bindings"), "type mismatch");
        assert!(err("\"fill\": \"v1\"", "\"colour\": \"v1\"").path.contains("bindings"), "unknown property");
        assert!(err("\"text\": \"v3\"", "\"text\": \"v1\"").path.contains("bindings"));
    }}
