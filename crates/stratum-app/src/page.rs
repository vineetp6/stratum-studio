//! Page settings (canvas background colour, opacity, visibility and "Show in exports").
//!
//! They live on the scene root node, so changes go through the normal `Op` path: they are
//! undoable, autosaved and written to the `.stratum` file. The renderer paints the page
//! colour at the page opacity as the canvas background (see `stratum_render::snapshot`).

use serde::{Deserialize, Serialize};
use specta::Type;
use stratum_core::scene::{Op, PageSettings, PropPatch, Rgba};
use tauri::{AppHandle, State};

use crate::commands::{apply_edit, failed, format_id, lock_session, AppState, CommandResult};

/// Page settings as sent to the frontend.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct PageSettingsInfo {
    /// Background colour as `#rrggbb`.
    pub color: String,
    /// Background opacity, 0 to 1.
    pub opacity: f64,
    /// Whether the background is shown. When hidden the canvas uses the default colour (#e5e5e5).
    pub visible: bool,
    pub show_in_exports: bool,
}

/// Partial update of the page settings. Absent fields stay unchanged.
#[derive(Debug, Clone, Default, Deserialize, Type)]
pub struct PageSettingsPatch {
    /// `#rrggbb` (an alpha part, if present, is ignored; use `opacity`).
    pub color: Option<String>,
    pub opacity: Option<f64>,
    pub visible: Option<bool>,
    pub show_in_exports: Option<bool>,
}

fn channel(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// #rrggbb for a colour (alpha ignored).
pub(crate) fn color_hex(c: &Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}", channel(c.r), channel(c.g), channel(c.b))
}

pub fn page_info(p: &PageSettings) -> PageSettingsInfo {
    PageSettingsInfo {
        color: color_hex(&p.color),
        opacity: p.opacity,
        visible: p.visible,
        show_in_exports: p.show_in_exports,
    }
}

pub(crate) fn parse_color(s: &str) -> CommandResult<Rgba> {
    let h = s.strip_prefix('#').ok_or_else(|| failed(format!("invalid color `{s}`")))?;
    if !(h.len() == 6 || h.len() == 8) || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(failed(format!("invalid color `{s}`")));
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).map(|v| f64::from(v) / 255.0).map_err(failed);
    Ok(Rgba { r: byte(0)?, g: byte(2)?, b: byte(4)?, a: 1.0 })
}

/// The settings that result from applying `patch` to `current`.
pub(crate) fn merge(current: PageSettings, patch: &PageSettingsPatch) -> CommandResult<PageSettings> {
    let mut next = current;
    if let Some(c) = &patch.color {
        next.color = parse_color(c)?;
    }
    if let Some(o) = patch.opacity {
        if !(0.0..=1.0).contains(&o) {
            return Err(failed("`opacity` must be between 0 and 1"));
        }
        next.opacity = o;
    }
    if let Some(v) = patch.visible {
        next.visible = v;
    }
    if let Some(v) = patch.show_in_exports {
        next.show_in_exports = v;
    }
    Ok(next)
}

#[tauri::command]
#[specta::specta]
pub fn get_page_settings(state: State<'_, AppState>) -> CommandResult<PageSettingsInfo> {
    let guard = lock_session(&state);
    let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
    Ok(page_info(&session.graph.page_settings()))
}

/// Updates the page settings as one undoable edit. A patch that changes nothing is not recorded.
#[tauri::command]
#[specta::specta]
pub fn set_page_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    patch: PageSettingsPatch,
) -> CommandResult<PageSettingsInfo> {
    let (root, current, next) = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        let current = session.graph.page_settings();
        (session.graph.root(), current, merge(current, &patch)?)
    };
    if next != current {
        let op = Op::SetProps { id: root, props: PropPatch { page: Some(next), ..Default::default() } };
        apply_edit(&app, &state, op, vec![format_id(root)])?;
    }
    Ok(page_info(&next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_applies_fields_and_validates() {
        let base = PageSettings::default();
        assert_eq!(page_info(&base).color, "#e5e5e5");
        let p = PageSettingsPatch {
            color: Some("#102030".into()),
            opacity: Some(0.5),
            visible: Some(false),
            show_in_exports: Some(true),
        };
        let next = merge(base, &p).unwrap();
        assert_eq!(page_info(&next), PageSettingsInfo { color: "#102030".into(), opacity: 0.5, visible: false, show_in_exports: true });
        assert_eq!(merge(base, &PageSettingsPatch::default()).unwrap(), base);
        assert!(merge(base, &PageSettingsPatch { color: Some("red".into()), ..Default::default() }).is_err());
        assert!(merge(base, &PageSettingsPatch { opacity: Some(1.5), ..Default::default() }).is_err());
    }
}
