//! Export commands (PNG, JPEG, SVG, PDF).

use std::path::Path;

use stratum_core::blob::BlobStore;
use stratum_core::scene::SceneGraph;
use stratum_render::export::{encode_jpeg, encode_png, render_to_rgba_with_blobs, ExportTarget};
use stratum_render::pdf::export_pdf;
use stratum_render::svg::export_svg;
use tauri::{Manager, State};
use tauri_plugin_dialog::DialogExt;

use crate::commands::{failed, lock_session, parse_id, AppState, CommandResult};

/// Resolves `node_ids` (or the whole page when `None`) to an export target.
fn parse_target(graph: &SceneGraph, node_ids: Option<Vec<String>>) -> CommandResult<ExportTarget> {
    let Some(ids) = node_ids else { return Ok(ExportTarget::Page) };
    if ids.is_empty() {
        return Err(failed("no nodes to export"));
    }
    let ids = ids.iter().map(|s| parse_id(s)).collect::<CommandResult<Vec<_>>>()?;
    if let Some(missing) = ids.iter().find(|id| !graph.contains(**id)) {
        return Err(failed(format!("node {:032x} does not exist", missing.0)));
    }
    Ok(ExportTarget::Nodes(ids))
}

/// Writes `node_ids` (or the whole page) as an SVG file at `path`. No GPU is needed.
pub fn export_graph_svg(
    graph: &SceneGraph,
    blobs: Option<&BlobStore>,
    path: &Path,
    node_ids: Option<Vec<String>>,
) -> CommandResult<()> {
    let target = parse_target(graph, node_ids)?;
    let svg = export_svg(graph, &target, blobs).map_err(failed)?;
    std::fs::write(path, svg).map_err(failed)
}

/// Writes `node_ids` (or the whole page) as a PDF file at `path`, one page per frame.
pub fn export_graph_pdf(
    graph: &SceneGraph,
    blobs: Option<&BlobStore>,
    path: &Path,
    node_ids: Option<Vec<String>>,
) -> CommandResult<()> {
    let target = parse_target(graph, node_ids)?;
    let pdf = export_pdf(graph, &target, blobs).map_err(failed)?;
    std::fs::write(path, pdf).map_err(failed)
}

/// Renders `node_ids` (or the whole page when `None`) and writes the encoded image to `path`.
///
/// `format` is `"png"` or `"jpeg"`; `quality` (1..=100, default 90) applies to JPEG only.
pub fn export_graph_image(
    graph: &SceneGraph,
    blobs: Option<BlobStore>,
    path: &Path,
    format: &str,
    scale: f64,
    quality: Option<u8>,
    node_ids: Option<Vec<String>>,
) -> CommandResult<()> {
    let jpeg = match format.to_ascii_lowercase().as_str() {
        "png" => false,
        "jpeg" | "jpg" => true,
        other => return Err(failed(format!("unsupported image format `{other}`"))),
    };
    let target = parse_target(graph, node_ids)?;
    let image = render_to_rgba_with_blobs(graph, &target, scale, blobs).map_err(failed)?;
    let bytes = if jpeg { encode_jpeg(&image, quality.unwrap_or(90)) } else { encode_png(&image) }.map_err(failed)?;
    std::fs::write(path, bytes).map_err(failed)
}

/// Fails with the startup GPU error, if the renderer reported one.
pub(crate) fn ensure_gpu(app: &tauri::AppHandle) -> CommandResult<()> {
    if let Some(render) = app.try_state::<crate::render::RenderState>() {
        let err = render.gpu_error.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(e) = err {
            return Err(failed(format!("GPU unavailable: {}", e.message)));
        }
    }
    Ok(())
}

/// Exports the selection-independent `node_ids` (or the whole page) as a PNG or JPEG file.
/// Fails if no GPU is available.
#[tauri::command]
#[specta::specta]
pub fn export_image(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    path: String,
    format: String,
    scale: f64,
    quality: Option<u8>,
    node_ids: Option<Vec<String>>,
) -> CommandResult<()> {
    ensure_gpu(&app)?;
    let (graph, blobs) = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        (session.graph.clone(), session.blobs().clone())
    };
    export_graph_image(&graph, Some(blobs), Path::new(&path), &format, scale, quality, node_ids)
}

/// Exports `node_ids` (or the whole page) as an SVG file. Works without a GPU.
#[tauri::command]
#[specta::specta]
pub fn export_svg_file(state: State<'_, AppState>, path: String, node_ids: Option<Vec<String>>) -> CommandResult<()> {
    let (graph, blobs) = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        (session.graph.clone(), session.blobs().clone())
    };
    export_graph_svg(&graph, Some(&blobs), Path::new(&path), node_ids)
}

/// Exports `node_ids` (or the whole page) as a PDF file with one page per frame (1 px = 1 pt).
/// Works without a GPU.
#[tauri::command]
#[specta::specta]
pub fn export_pdf_file(state: State<'_, AppState>, path: String, node_ids: Option<Vec<String>>) -> CommandResult<()> {
    let (graph, blobs) = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        (session.graph.clone(), session.blobs().clone())
    };
    export_graph_pdf(&graph, Some(&blobs), Path::new(&path), node_ids)
}
/// Asks for a file to save to. Returns `None` when the user cancels.
///
/// Async so the blocking dialog runs off the main thread.
#[tauri::command]
#[specta::specta]
pub async fn pick_save_path(app: tauri::AppHandle, default_name: String, extension: String) -> CommandResult<Option<String>> {
    let picked = app
        .dialog()
        .file()
        .add_filter(extension.to_uppercase(), &[extension.as_str()])
        .set_file_name(default_name)
        .blocking_save_file();
    dialog_path(picked)
}

/// Asks for a folder. Returns `None` when the user cancels.
#[tauri::command]
#[specta::specta]
pub async fn pick_folder(app: tauri::AppHandle) -> CommandResult<Option<String>> {
    dialog_path(app.dialog().file().blocking_pick_folder())
}

fn dialog_path(p: Option<tauri_plugin_dialog::FilePath>) -> CommandResult<Option<String>> {
    match p {
        None => Ok(None),
        Some(p) => Ok(Some(p.into_path().map_err(failed)?.to_string_lossy().into_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stratum_core::scene::NodeId;

    #[test]
    fn rejects_unknown_format_and_bad_ids() {
        let g = SceneGraph::new(NodeId(0));
        let p = Path::new("unused");
        assert!(export_graph_image(&g, None, p, "gif", 1.0, None, None).is_err());
        assert!(export_graph_image(&g, None, p, "png", 1.0, None, Some(vec![])).is_err());
        assert!(export_graph_image(&g, None, p, "png", 1.0, None, Some(vec!["zz".into()])).is_err());
        assert!(export_graph_image(&g, None, p, "png", 1.0, None, Some(vec![format!("{:032x}", 5)])).is_err());
        assert!(export_graph_svg(&g, None, p, Some(vec![])).is_err());
        assert!(export_graph_svg(&g, None, p, Some(vec![format!("{:032x}", 5)])).is_err());
        assert!(export_graph_svg(&g, None, p, None).is_err(), "empty page has nothing to export");
        assert!(export_graph_pdf(&g, None, p, Some(vec![])).is_err());
        assert!(export_graph_pdf(&g, None, p, None).is_err());
    }
}
