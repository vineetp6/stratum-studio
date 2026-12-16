//! Font registry and single-pass text layout (no shaping, no wrapping).
//!
//! Lines break only at `\n`. Glyph advances come from the font, so positions are
//! fractional and are passed to the GPU unrounded.

use std::collections::HashMap;
use std::sync::Arc;

use skrifa::instance::{LocationRef, Size as FontSize};
use skrifa::{FontRef, MetadataProvider};
use stratum_core::scene::{TextAlign, TextProps};
use vello::peniko::{Blob, FontData};
use vello::Glyph;

/// Bundled default font (Noto Sans, SIL OFL 1.1; see `assets/README.md`).
const DEFAULT_FONT: &[u8] = include_bytes!("../assets/NotoSans-Variable.ttf");

/// A font file kept both as raw bytes (for metrics) and as a vello handle.
#[derive(Clone)]
struct LoadedFont {
    data: FontData,
    bytes: Arc<Vec<u8>>,
}

/// Maps family names to fonts. Unknown families fall back to the bundled default.
pub struct FontLibrary {
    default: LoadedFont,
    families: HashMap<String, LoadedFont>,
}

/// Positioned glyphs for one text node, relative to the node's top-left corner.
pub struct TextLayout {
    pub font: FontData,
    pub glyphs: Vec<Glyph>,
    /// Normalized variation coordinates for the requested weight.
    pub coords: Vec<i16>,
}

fn load(bytes: Vec<u8>) -> Option<LoadedFont> {
    FontRef::from_index(&bytes, 0).ok()?;
    let bytes = Arc::new(bytes);
    let data = FontData::new(Blob::new(bytes.clone()), 0);
    Some(LoadedFont { data, bytes })
}

impl Default for FontLibrary {
    fn default() -> Self {
        Self {
            default: load(DEFAULT_FONT.to_vec()).expect("bundled font is valid"),
            families: HashMap::new(),
        }
    }
}

impl FontLibrary {
    /// Registers a font file for `family`. Returns false if the data is not a font.
    pub fn add_font(&mut self, family: &str, bytes: Vec<u8>) -> bool {
        match load(bytes) {
            Some(f) => {
                self.families.insert(family.to_string(), f);
                true
            }
            None => false,
        }
    }

    fn lookup(&self, family: &str) -> &LoadedFont {
        self.families.get(family).unwrap_or(&self.default)
    }

    /// Lays out `props` inside a box of width `box_w`. Returns `None` when nothing is drawable.
    pub fn layout(&self, props: &TextProps, box_w: f64) -> Option<TextLayout> {
        if !(props.size.is_finite() && props.size > 0.0) {
            return None;
        }
        let loaded = self.lookup(&props.family);
        let font = FontRef::from_index(&loaded.bytes, 0).ok()?;
        let location = font.axes().location([("wght", f32::from(props.weight))]);
        let loc_ref = LocationRef::from(&location);
        let size = props.size as f32;
        let charmap = font.charmap();
        let gm = font.glyph_metrics(FontSize::new(size), loc_ref);
        let fm = font.metrics(FontSize::new(size), loc_ref);

        let line_h = (props.line_height * props.size).max(0.0) as f32;
        // Centre the font's ascent+descent box inside the line box.
        let content_h = fm.ascent - fm.descent;
        let baseline_in_line = (line_h - content_h) / 2.0 + fm.ascent;
        let spacing = props.letter_spacing as f32;

        let mut glyphs = Vec::new();
        for (row, line) in props.string.split('\n').enumerate() {
            let mut run: Vec<(u32, f32)> = Vec::new();
            let mut pen = 0.0f32;
            for ch in line.chars() {
                let gid = charmap.map(ch).unwrap_or_default();
                let adv = gm.advance_width(gid).unwrap_or(0.0);
                run.push((gid.to_u32(), pen));
                pen += adv + spacing;
            }
            let width = (pen - if run.is_empty() { 0.0 } else { spacing }).max(0.0);
            let x0 = match props.align {
                TextAlign::Left => 0.0,
                TextAlign::Center => (box_w as f32 - width) / 2.0,
                TextAlign::Right => box_w as f32 - width,
            };
            let y = row as f32 * line_h + baseline_in_line;
            glyphs.extend(run.into_iter().map(|(id, x)| Glyph { id, x: x0 + x, y }));
        }
        if glyphs.is_empty() {
            return None;
        }
        let coords = location.coords().iter().map(|c| c.to_bits()).collect();
        Some(TextLayout { font: loaded.data.clone(), glyphs, coords })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(s: &str, align: TextAlign) -> TextProps {
        TextProps {
            string: s.into(),
            family: "Missing".into(),
            size: 20.0,
            weight: 400,
            line_height: 1.5,
            letter_spacing: 0.0,
            align,
        }
    }

    #[test]
    fn lays_out_lines_and_alignment() {
        let lib = FontLibrary::default();
        let l = lib.layout(&props("ab\ncd", TextAlign::Left), 200.0).unwrap();
        assert_eq!(l.glyphs.len(), 4);
        assert_eq!(l.glyphs[0].x, 0.0);
        assert!(l.glyphs[1].x > 0.0);
        assert!((l.glyphs[2].y - l.glyphs[0].y - 30.0).abs() < 1e-4);
        let r = lib.layout(&props("ab", TextAlign::Right), 200.0).unwrap();
        assert!(r.glyphs[0].x > 100.0);
    }

    #[test]
    fn empty_text_has_no_layout() {
        let lib = FontLibrary::default();
        assert!(lib.layout(&props("", TextAlign::Left), 100.0).is_none());
    }
}
