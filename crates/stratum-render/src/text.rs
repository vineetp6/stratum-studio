//! Font registry and text layout (no shaping).
//!
//! Lines break at `\n` and, for fixed-width text, at spaces when a line would pass the
//! box width. Glyph advances come from the font, so positions are fractional and are
//! passed to the GPU unrounded.

use std::collections::HashMap;
use std::sync::Arc;

use skrifa::instance::{LocationRef, Size as FontSize};
use skrifa::{FontRef, MetadataProvider};
use stratum_core::scene::{TextAlign, TextProps};
use vello::peniko::{Blob, FontData};
use vello::Glyph;

/// Bundled default font (Noto Sans, SIL OFL 1.1; see `assets/README.md`).
pub(crate) const DEFAULT_FONT: &[u8] = include_bytes!("../assets/NotoSans-Variable.ttf");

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

/// One laid-out line: `(glyph id, x offset)` per character, and the line's visible width.
struct Line {
    glyphs: Vec<(u32, f32)>,
    width: f32,
    /// The line's characters (trailing spaces of a wrapped line removed).
    text: String,
}

struct Lines {
    font: LoadedFont,
    lines: Vec<Line>,
    line_height: f32,
    baseline: f32,
    coords: Vec<i16>,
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

    /// Breaks the text into lines. `wrap` is the width a line may not pass: words break at
    /// spaces, and a word longer than the box breaks between characters. `None` breaks only
    /// at `\n`.
    fn lines(&self, props: &TextProps, wrap: Option<f64>) -> Option<Lines> {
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
        let baseline = (line_h - content_h) / 2.0 + fm.ascent;
        let spacing = props.letter_spacing as f32;
        let limit = wrap.filter(|w| w.is_finite() && *w > 0.0).map(|w| w as f32);

        let mut lines = Vec::new();
        for para in props.string.split('\n') {
            // (is space, glyph id, advance including letter spacing)
            let chars: Vec<(bool, u32, f32)> = para
                .chars()
                .map(|ch| {
                    let gid = charmap.map(ch).unwrap_or_default();
                    (ch == ' ', gid.to_u32(), gm.advance_width(gid).unwrap_or(0.0) + spacing)
                })
                .collect();
            let para_chars: Vec<char> = para.chars().collect();
            let mut start = 0;
            loop {
                let mut pen = 0.0f32;
                let mut end = start;
                let mut last_break: Option<usize> = None;
                while end < chars.len() {
                    let (space, _, adv) = chars[end];
                    // Trailing spaces may overhang the box.
                    if let Some(l) = limit {
                        if !space && end > start && pen + adv - spacing > l + 1e-3 {
                            break;
                        }
                    }
                    pen += adv;
                    end += 1;
                    if space {
                        last_break = Some(end);
                    }
                }
                if end < chars.len() {
                    if let Some(b) = last_break.filter(|b| *b > start) {
                        end = b;
                    }
                }
                let line = &chars[start..end];
                let mut glyphs = Vec::with_capacity(line.len());
                let mut x = 0.0f32;
                for &(_, gid, adv) in line {
                    glyphs.push((gid, x));
                    x += adv;
                }
                // A wrapped line ignores its trailing spaces when measuring (and aligning).
                let counted = if end < chars.len() {
                    line.iter().rposition(|c| !c.0).map_or(0, |i| i + 1)
                } else {
                    line.len()
                };
                let sum: f32 = line[..counted].iter().map(|c| c.2).sum();
                let width = if counted == 0 { 0.0 } else { (sum - spacing).max(0.0) };
                let text: String = para_chars[start..start + counted].iter().collect();
                lines.push(Line { glyphs, width, text });
                if end >= chars.len() {
                    break;
                }
                start = end;
            }
        }
        let coords = location.coords().iter().map(|c| c.to_bits()).collect();
        Some(Lines { font: loaded.clone(), lines, line_height: line_h, baseline, coords })
    }

    /// Size `(width, height)` of the text. `wrap` is the box width to wrap at, or `None`
    /// for auto-width text. An empty string measures as one empty line.
    pub fn measure(&self, props: &TextProps, wrap: Option<f64>) -> (f64, f64) {
        let Some(l) = self.lines(props, wrap) else { return (0.0, 0.0) };
        let w = l.lines.iter().map(|l| l.width).fold(0.0f32, f32::max);
        (f64::from(w), f64::from(l.line_height) * l.lines.len() as f64)
    }

    /// Wrapped lines of `props` in a box of width `box_w` as `(text, baseline y)`, the baseline
    /// measured from the node's top edge. Uses the same breaking and line-height logic as
    /// [`FontLibrary::layout`], so vector exports match the renderer. Empty lines are kept.
    pub fn text_lines(&self, props: &TextProps, box_w: f64) -> Vec<(String, f32)> {
        let wrap = (!props.auto_width).then_some(box_w);
        let Some(l) = self.lines(props, wrap) else { return Vec::new() };
        let (lh, base) = (l.line_height, l.baseline);
        l.lines.into_iter().enumerate().map(|(row, line)| (line.text, row as f32 * lh + base)).collect()
    }

    /// Lays out `props` inside a box of width `box_w`. Fixed-width text wraps at `box_w`;
    /// auto-width text never wraps. Returns `None` when nothing is drawable.
    pub fn layout(&self, props: &TextProps, box_w: f64) -> Option<TextLayout> {
        let wrap = (!props.auto_width).then_some(box_w);
        let l = self.lines(props, wrap)?;
        let mut glyphs = Vec::new();
        for (row, line) in l.lines.into_iter().enumerate() {
            let x0 = match props.align {
                TextAlign::Left => 0.0,
                TextAlign::Center => (box_w as f32 - line.width) / 2.0,
                TextAlign::Right => box_w as f32 - line.width,
            };
            let y = row as f32 * l.line_height + l.baseline;
            glyphs.extend(line.glyphs.into_iter().map(|(id, x)| Glyph { id, x: x0 + x, y }));
        }
        if glyphs.is_empty() {
            return None;
        }
        Some(TextLayout { font: l.font.data, glyphs, coords: l.coords })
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
            auto_width: false,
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

    #[test]
    fn measure_gives_content_size() {
        let lib = FontLibrary::default();
        let (w1, h1) = lib.measure(&props("hello", TextAlign::Left), None);
        let (w2, h2) = lib.measure(&props("hello hello", TextAlign::Left), None);
        assert!(w1 > 20.0 && w2 > w1 * 1.8, "{w1} {w2}");
        assert_eq!((h1, h2), (30.0, 30.0));
        // Two paragraphs: two lines, width of the longer one.
        let (w3, h3) = lib.measure(&props("hello\nhi", TextAlign::Left), None);
        assert_eq!((w3, h3), (w1, 60.0));
        // An empty string is one empty line.
        assert_eq!(lib.measure(&props("", TextAlign::Left), None), (0.0, 30.0));
    }

    #[test]
    fn fixed_width_wraps_at_spaces_and_long_words() {
        let lib = FontLibrary::default();
        let p = props("hello hello hello", TextAlign::Left);
        let (one, _) = lib.measure(&p, None);
        let (w, h) = lib.measure(&p, Some(one / 2.0));
        assert_eq!(h, 90.0, "three words on three lines");
        assert!(w <= one / 2.0 + 1e-3);
        // Wrapped glyphs sit on separate rows.
        let l = lib.layout(&p, one / 2.0).unwrap();
        let rows: std::collections::BTreeSet<u32> = l.glyphs.iter().map(|g| g.y as u32).collect();
        assert_eq!(rows.len(), 3);
        // A single word longer than the box breaks between characters.
        let (_, h) = lib.measure(&props("abcdefghij", TextAlign::Left), Some(30.0));
        assert!(h > 30.0);
        // Auto-width text never wraps, whatever the box width.
        let mut auto = p.clone();
        auto.auto_width = true;
        let l = lib.layout(&auto, 10.0).unwrap();
        assert_eq!(l.glyphs.iter().map(|g| g.y as u32).collect::<std::collections::BTreeSet<_>>().len(), 1);
    }
}
