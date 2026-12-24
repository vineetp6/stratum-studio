//! Layout tool commands: align, distribute, flip and tidy up the current selection.
//! The geometry lives in `stratum_core::layout_tools`; each command applies its result as one
//! batch through `apply_edit`, so a tool is one undo step.

use serde::Deserialize;
use specta::Type;
use stratum_core::layout_tools::{self as tools, LayoutError};
use stratum_core::scene::{NodeId, Op, SceneGraph};
use tauri::{AppHandle, State};

use crate::commands::{apply_edit, failed, format_id, lock_selection, lock_session, parse_id, AppState, CommandResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AlignKind {
    Left,
    CenterH,
    Right,
    Top,
    CenterV,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AlignTarget {
    Selection,
    Parent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum LayoutAxis {
    Horizontal,
    Vertical,
}

impl From<AlignKind> for tools::Align {
    fn from(k: AlignKind) -> Self {
        match k {
            AlignKind::Left => Self::Left,
            AlignKind::CenterH => Self::CenterH,
            AlignKind::Right => Self::Right,
            AlignKind::Top => Self::Top,
            AlignKind::CenterV => Self::CenterV,
            AlignKind::Bottom => Self::Bottom,
        }
    }
}

impl From<AlignTarget> for tools::AlignTo {
    fn from(t: AlignTarget) -> Self {
        match t {
            AlignTarget::Selection => Self::Selection,
            AlignTarget::Parent => Self::Parent,
        }
    }
}

impl From<LayoutAxis> for tools::Axis {
    fn from(a: LayoutAxis) -> Self {
        match a {
            LayoutAxis::Horizontal => Self::Horizontal,
            LayoutAxis::Vertical => Self::Vertical,
        }
    }
}

/// Runs a layout tool over the selection and applies the result as one edit. A tool that
/// changes nothing is not recorded in the history.
fn run_tool(
    app: &AppHandle,
    state: &State<'_, AppState>,
    tool: impl FnOnce(&SceneGraph, &[NodeId]) -> Result<Vec<Op>, LayoutError>,
) -> CommandResult<()> {
    let selected = lock_selection(state).clone();
    let ids = selected.iter().map(|s| parse_id(s)).collect::<CommandResult<Vec<_>>>()?;
    let ops = {
        let guard = lock_session(state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        tool(&session.graph, &ids).map_err(failed)?
    };
    if ops.is_empty() {
        return Ok(());
    }
    let changed = ops
        .iter()
        .filter_map(|op| match op {
            Op::SetProps { id, .. } => Some(format_id(*id)),
            _ => None,
        })
        .collect();
    apply_edit(app, state, Op::Batch(ops), changed)
}

/// Aligns the selection to its bounds or to the parent frame.
#[tauri::command]
#[specta::specta]
pub fn align_selection(
    app: AppHandle,
    state: State<'_, AppState>,
    kind: AlignKind,
    to: AlignTarget,
) -> CommandResult<()> {
    run_tool(&app, &state, |g, ids| tools::align(g, ids, kind.into(), to.into()))
}

/// Spaces three or more selected nodes evenly along an axis.
#[tauri::command]
#[specta::specta]
pub fn distribute_selection(app: AppHandle, state: State<'_, AppState>, axis: LayoutAxis) -> CommandResult<()> {
    run_tool(&app, &state, |g, ids| tools::distribute(g, ids, axis.into()))
}

/// Mirrors the selection within its bounds.
#[tauri::command]
#[specta::specta]
pub fn flip_selection(app: AppHandle, state: State<'_, AppState>, axis: LayoutAxis) -> CommandResult<()> {
    run_tool(&app, &state, |g, ids| tools::flip(g, ids, axis.into()))
}

/// Arranges the selection into evenly spaced rows.
#[tauri::command]
#[specta::specta]
pub fn tidy_up_selection(app: AppHandle, state: State<'_, AppState>) -> CommandResult<()> {
    run_tool(&app, &state, tools::tidy_up)
}
