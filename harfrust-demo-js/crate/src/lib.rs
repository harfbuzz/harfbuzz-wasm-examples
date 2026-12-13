//! Browser-facing wrapper around HarfRust's WebAssembly shaper.
//!
//! The JavaScript side passes a font binary, some text and variable-axis
//! positions; this module shapes the text and turns the positioned glyph
//! outlines into a single SVG path.

use std::fmt::Write as _;

use harfrust::font::glyph::outline::{DrawMemory, DrawOptions, PathSink};
use harfrust::font::Variation;
use harfrust::{shape, Buffer, Direction, Font, GlyphId, ShapeOptions, Shaper, ShaperFont, Tag};
use serde::Serialize;
use skrifa::MetadataProvider;
use wasm_bindgen::prelude::*;

#[derive(Debug, Serialize)]
struct AxisInfo {
    tag: String,
    name: String,
    min: f32,
    default: f32,
    max: f32,
}

fn font_axes(font_data: &[u8]) -> Result<Vec<AxisInfo>, &'static str> {
    let font = skrifa::FontRef::from_index(font_data, 0).map_err(|_| "could not parse the font")?;
    Ok(font
        .axes()
        .iter()
        .map(|axis| {
            let tag = axis.tag().to_string();
            let name = font
                .localized_strings(axis.name_id())
                .english_or_first()
                .map(|name| name.chars().collect())
                .unwrap_or_else(|| tag.clone());
            AxisInfo {
                tag,
                name,
                min: axis.min_value(),
                default: axis.default_value(),
                max: axis.max_value(),
            }
        })
        .collect())
}

/// Returns JSON describing the font's variable axes in user-space coordinates.
#[wasm_bindgen]
pub fn get_font_axes(font_data: &[u8]) -> Result<String, JsValue> {
    let axes = font_axes(font_data).map_err(JsValue::from_str)?;
    serde_json::to_string(&axes).map_err(|error| JsValue::from_str(&error.to_string()))
}

/// A parsed font kept alive between calls, so the bytes are copied into
/// Wasm memory and parsed once, and HarfRust's table and compiled-Wasm-module
/// caches persist across re-shapes.
#[wasm_bindgen]
pub struct WasmFont {
    font: Font,
    axes: String,
}

#[wasm_bindgen]
impl WasmFont {
    #[wasm_bindgen(constructor)]
    pub fn new(font_data: &[u8]) -> Result<WasmFont, JsValue> {
        let axes = get_font_axes(font_data)?;
        let font = Font::new(font_data.to_vec(), 0)
            .ok_or_else(|| JsValue::from_str("could not parse the font"))?;
        Ok(WasmFont { font, axes })
    }

    /// Returns JSON describing the font's variable axes.
    pub fn axes(&self) -> String {
        self.axes.clone()
    }

    pub fn render_svg(
        &self,
        text: &str,
        font_size: f32,
        axis_tags: &[u8],
        axis_values: &[f32],
        direction: &str,
    ) -> Result<String, JsValue> {
        render(&self.font, text, font_size, axis_tags, axis_values, direction)
    }
}

/// Shapes `text` and returns `{"d": ..., "viewBox": ..., "width": ...,
/// "height": ..., "glyphCount": ...}`.
///
/// `axis_tags` is a sequence of four-byte OpenType axis tags and
/// `axis_values` holds the matching user-space positions.
#[allow(clippy::chunks_exact_to_as_chunks)]
fn render(
    base: &Font,
    text: &str,
    font_size: f32,
    axis_tags: &[u8],
    axis_values: &[f32],
    direction: &str,
) -> Result<String, JsValue> {
    let font_size = if font_size.is_finite() && font_size > 0.0 {
        font_size
    } else {
        48.0
    };

    let font = base.clone();

    let variations: Vec<Variation> = axis_tags
        .chunks_exact(4)
        .zip(axis_values)
        .map(|(tag, value)| {
            let tag: [u8; 4] = tag
                .try_into()
                .expect("chunks_exact(4) always yields four bytes");
            Variation::new(Tag::new(&tag), *value)
        })
        .collect();
    let font = if variations.is_empty() {
        font
    } else {
        font.instance_builder().variations(variations).build()
    };

    if text.is_empty() {
        return Ok(empty_result());
    }

    let shaper = ShaperFont::new(&font);
    let mut buffer = Buffer::new();
    buffer.push_str(text);
    if let Some(direction) = parse_direction(direction) {
        buffer.set_direction(direction);
    }
    buffer.guess_segment_properties();
    // Ask for the font's own module first; fonts without a usable `Wasm`
    // table are shaped with OpenType instead.
    shape(
        &shaper,
        &mut buffer,
        ShapeOptions::new().shapers(&[Shaper::Wasm, Shaper::Ot]),
    )
    .map_err(|error| JsValue::from_str(&format!("shaping failed: {error}")))?;

    let scale = font_size / f32::from(font.units_per_em());
    let outlines = font.outline_glyphs();
    let mut pen = PathPen::new(scale);
    let mut pen_x = 0.0f32;
    let mut pen_y = 0.0f32;
    let mut glyph_count = 0u32;

    for (info, position) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
        pen.origin_x = pen_x + position.x_offset as f32;
        pen.origin_y = pen_y + position.y_offset as f32;
        if let Some(outline) = outlines.get(GlyphId::new(info.glyph_id)) {
            outline
                .draw(&DrawOptions::default(), DrawMemory::Scratch, &mut pen)
                .map_err(|error| JsValue::from_str(&format!("drawing glyph failed: {error}")))?;
            glyph_count += 1;
        }
        pen_x += position.x_advance as f32;
        pen_y += position.y_advance as f32;
    }

    let (min_x, min_y, width, height) = match pen.bounds {
        Some((min_x, min_y, max_x, max_y)) => {
            let padding = (font_size * 0.06).max(1.0);
            (
                min_x - padding,
                min_y - padding,
                (max_x - min_x + 2.0 * padding).max(1.0),
                (max_y - min_y + 2.0 * padding).max(1.0),
            )
        }
        None => (0.0, 0.0, (pen_x.abs() * scale).max(1.0), font_size),
    };

    Ok(format!(
        r#"{{"d":"{}","viewBox":"{:.2} {:.2} {:.2} {:.2}","width":{:.2},"height":{:.2},"glyphCount":{}}}"#,
        pen.path, min_x, min_y, width, height, width, height, glyph_count
    ))
}

fn empty_result() -> String {
    r#"{"d":"","viewBox":"0 0 1 1","width":1.0,"height":1.0,"glyphCount":0}"#.to_string()
}

fn parse_direction(value: &str) -> Option<Direction> {
    match value.to_ascii_lowercase().as_str() {
        "ltr" | "left-to-right" => Some(Direction::LeftToRight),
        "rtl" | "right-to-left" => Some(Direction::RightToLeft),
        "ttb" | "top-to-bottom" => Some(Direction::TopToBottom),
        "btt" | "bottom-to-top" => Some(Direction::BottomToTop),
        _ => None,
    }
}

/// Emits SVG path commands, flipping the font's Y-up coordinates.
struct PathPen {
    scale: f32,
    origin_x: f32,
    origin_y: f32,
    path: String,
    bounds: Option<(f32, f32, f32, f32)>,
}

impl PathPen {
    fn new(scale: f32) -> Self {
        Self {
            scale,
            origin_x: 0.0,
            origin_y: 0.0,
            path: String::new(),
            bounds: None,
        }
    }

    fn point(&mut self, x: f32, y: f32) -> (f32, f32) {
        let x = (self.origin_x + x) * self.scale;
        let y = -(self.origin_y + y) * self.scale;
        self.bounds = Some(match self.bounds {
            None => (x, y, x, y),
            Some((min_x, min_y, max_x, max_y)) => {
                (min_x.min(x), min_y.min(y), max_x.max(x), max_y.max(y))
            }
        });
        (x, y)
    }
}

impl PathSink for PathPen {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        let _ = write!(self.path, "M{x:.2} {y:.2}");
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        let _ = write!(self.path, "L{x:.2} {y:.2}");
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (cx, cy) = self.point(cx, cy);
        let (x, y) = self.point(x, y);
        let _ = write!(self.path, "Q{cx:.2} {cy:.2} {x:.2} {y:.2}");
    }

    fn curve_to(&mut self, cx1: f32, cy1: f32, cx2: f32, cy2: f32, x: f32, y: f32) {
        let (cx1, cy1) = self.point(cx1, cy1);
        let (cx2, cy2) = self.point(cx2, cy2);
        let (x, y) = self.point(x, y);
        let _ = write!(
            self.path,
            "C{cx1:.2} {cy1:.2} {cx2:.2} {cy2:.2} {x:.2} {y:.2}"
        );
    }

    fn close(&mut self) {
        self.path.push('Z');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_variable_axis_metadata() {
        let axes = font_axes(include_bytes!("../../NotoNastaliqUrdu[wght].ttf")).unwrap();
        let weight = axes.iter().find(|axis| axis.tag == "wght").unwrap();
        assert_eq!(weight.name, "Weight");
        assert_eq!(
            (weight.min, weight.default, weight.max),
            (400.0, 400.0, 700.0)
        );
    }

    #[test]
    fn rejects_invalid_font() {
        assert!(font_axes(b"not a font").is_err());
    }

    #[test]
    fn static_font_has_no_axes() {
        let font =
            include_bytes!("../../../harfrust/tests/fonts/in-house/NotoNastaliqUrdu-Regular.ttf");
        assert!(font_axes(font).unwrap().is_empty());
    }
}
