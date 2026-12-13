//! Browser-facing wrapper around HarfRust's WebAssembly shaper.
//!
//! The JavaScript side passes a font binary, some text and variable-axis
//! positions; this module shapes the text and turns the positioned glyph
//! outlines and color paint operations into SVG layers.

use std::collections::HashMap;
use std::fmt::Write as _;

use harfrust::font::glyph::color::{Brush, CompositeMode, PaintSink};
use harfrust::font::glyph::outline::{DrawMemory, DrawOptions, PathSink};
use harfrust::font::Variation;
use harfrust::{shape, Buffer, Direction, Font, GlyphId, ShapeOptions, Shaper, ShaperFont, Tag};
use serde::Serialize;
use skrifa::raw::types::{BoundingBox, Matrix};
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
        render(
            &self.font,
            text,
            font_size,
            axis_tags,
            axis_values,
            direction,
        )
    }
}

/// Shapes `text` and returns `{"layers": ..., "viewBox": ..., "width": ...,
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
    let mut layers = Vec::new();
    let mut color_cache = HashMap::new();
    let mut pen_x = 0.0f32;
    let mut pen_y = 0.0f32;
    let mut glyph_count = 0u32;

    for (info, position) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
        pen.origin_x = pen_x + position.x_offset as f32;
        pen.origin_y = pen_y + position.y_offset as f32;
        let glyph_id = GlyphId::new(info.glyph_id);
        if let Some(color) = font.color_glyphs().get(glyph_id) {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                color_cache.entry(info.glyph_id)
            {
                let extents = color.extents().map_err(|error| {
                    JsValue::from_str(&format!("measuring color glyph failed: {error}"))
                })?;
                let mut sink = ColorSink {
                    font: &font,
                    operations: Vec::new(),
                    error: None,
                };
                color.paint(&mut sink).map_err(|error| {
                    JsValue::from_str(&format!("painting color glyph failed: {error}"))
                })?;
                if let Some(error) = sink.error {
                    return Err(JsValue::from_str(&error));
                }
                entry.insert((extents, sink.operations));
            }
            let (extents, operations) = &color_cache[&info.glyph_id];
            pen.point(extents.x_bearing, extents.y_bearing);
            pen.point(
                extents.x_bearing + extents.width,
                extents.y_bearing - extents.height,
            );
            layers.push(Layer::Color {
                x: pen.origin_x * scale,
                y: -pen.origin_y * scale,
                scale,
                bounds: [
                    extents.x_bearing,
                    -extents.y_bearing,
                    extents.width,
                    extents.height,
                ],
                operations: operations.clone(),
            });
            glyph_count += 1;
        } else if let Some(outline) = outlines.get(glyph_id) {
            let mut glyph_pen = PathPen::new(scale);
            glyph_pen.origin_x = pen.origin_x;
            glyph_pen.origin_y = pen.origin_y;
            outline
                .draw(&DrawOptions::default(), DrawMemory::Scratch, &mut glyph_pen)
                .map_err(|error| JsValue::from_str(&format!("drawing glyph failed: {error}")))?;
            if let Some((x1, y1, x2, y2)) = glyph_pen.bounds {
                pen.bounds = Some(match pen.bounds {
                    Some((a, b, c, d)) => (a.min(x1), b.min(y1), c.max(x2), d.max(y2)),
                    None => (x1, y1, x2, y2),
                });
            }
            if let Some(Layer::Path { d }) = layers.last_mut() {
                d.push_str(&glyph_pen.path);
            } else {
                layers.push(Layer::Path { d: glyph_pen.path });
            }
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

    serde_json::to_string(&serde_json::json!({
        "layers": layers,
        "viewBox": format!("{min_x:.2} {min_y:.2} {width:.2} {height:.2}"),
        "width": width,
        "height": height,
        "glyphCount": glyph_count
    }))
    .map_err(|error| JsValue::from_str(&error.to_string()))
}

fn empty_result() -> String {
    r#"{"layers":[],"viewBox":"0 0 1 1","width":1.0,"height":1.0,"glyphCount":0}"#.to_string()
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Layer {
    Path {
        d: String,
    },
    Color {
        x: f32,
        y: f32,
        scale: f32,
        bounds: [f32; 4],
        operations: Vec<PaintOperation>,
    },
}

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum PaintOperation {
    Transform {
        matrix: [f32; 6],
    },
    ClipPath {
        d: String,
    },
    ClipBox {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
    Pop,
    Fill {
        color: String,
        opacity: f32,
    },
    FillPath {
        d: String,
        color: String,
        opacity: f32,
    },
}

struct ColorSink<'a> {
    font: &'a Font,
    operations: Vec<PaintOperation>,
    error: Option<String>,
}

impl ColorSink<'_> {
    fn solid(&mut self, palette_index: u16, alpha: f32) -> Option<(String, f32)> {
        if palette_index == 0xffff {
            Some(("currentColor".to_string(), alpha))
        } else if let Some(color) = self
            .font
            .palettes()
            .get(0)
            .and_then(|p| p.colors().get(palette_index as usize))
            .copied()
        {
            Some((
                format!("#{:02x}{:02x}{:02x}", color.red, color.green, color.blue),
                alpha * f32::from(color.alpha) / 255.0,
            ))
        } else {
            self.error = Some(format!("invalid color palette index {palette_index}"));
            None
        }
    }
}

impl PaintSink for ColorSink<'_> {
    fn push_transform(&mut self, matrix: Matrix<f32>) {
        self.operations.push(PaintOperation::Transform {
            matrix: [
                matrix.xx, -matrix.yx, -matrix.xy, matrix.yy, matrix.dx, -matrix.dy,
            ],
        });
    }

    fn pop_transform(&mut self) {
        self.operations.push(PaintOperation::Pop);
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        let mut pen = PathPen::new(1.0);
        if let Some(outline) = self.font.outline_glyphs().get(glyph) {
            if let Err(error) = outline.draw(&DrawOptions::default(), DrawMemory::Scratch, &mut pen)
            {
                self.error = Some(format!("drawing color clip failed: {error}"));
            }
        } else {
            self.error = Some(format!("color clip glyph {glyph:?} has no outline"));
        }
        self.operations
            .push(PaintOperation::ClipPath { d: pen.path });
    }

    fn push_clip_box(&mut self, rect: BoundingBox<f32>) {
        self.operations.push(PaintOperation::ClipBox {
            x: rect.x_min,
            y: -rect.y_max,
            width: rect.x_max - rect.x_min,
            height: rect.y_max - rect.y_min,
        });
    }

    fn pop_clip(&mut self) {
        self.operations.push(PaintOperation::Pop);
    }

    fn fill(&mut self, brush: Brush<'_>) {
        match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => {
                if let Some((color, opacity)) = self.solid(palette_index, alpha) {
                    self.operations
                        .push(PaintOperation::Fill { color, opacity });
                }
            }
            _ => self.error = Some("COLR gradients are not yet supported".to_string()),
        }
    }

    fn fill_glyph(&mut self, glyph: GlyphId, transform: Option<Matrix<f32>>, brush: Brush<'_>) {
        if let (
            None,
            Brush::Solid {
                palette_index,
                alpha,
            },
        ) = (transform, &brush)
        {
            let mut pen = PathPen::new(1.0);
            if let Some(outline) = self.font.outline_glyphs().get(glyph) {
                if let Err(error) =
                    outline.draw(&DrawOptions::default(), DrawMemory::Scratch, &mut pen)
                {
                    self.error = Some(format!("drawing color glyph failed: {error}"));
                    return;
                }
            } else {
                self.error = Some(format!("color glyph {glyph:?} has no outline"));
                return;
            }
            if let Some((color, opacity)) = self.solid(*palette_index, *alpha) {
                self.operations.push(PaintOperation::FillPath {
                    d: pen.path,
                    color,
                    opacity,
                });
            }
        } else {
            self.push_clip_glyph(glyph);
            if let Some(transform) = transform {
                self.push_transform(transform);
            }
            self.fill(brush);
            if transform.is_some() {
                self.pop_transform();
            }
            self.pop_clip();
        }
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        if mode != CompositeMode::SrcOver {
            self.error = Some(format!("COLR composite mode {mode:?} is not yet supported"));
        }
    }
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
        let axes = font_axes(include_bytes!(
            "../../../base-fonts/NotoNastaliqUrdu-VF.ttf"
        ))
        .unwrap();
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
        let font = include_bytes!("../../../base-fonts/OpenSans-Regular.ttf");
        assert!(font_axes(font).unwrap().is_empty());
    }

    #[test]
    fn paints_shadow_layers_in_palette_order() {
        let bytes = include_bytes!("../../../shadow/DrShadow-Wasm.ttf");
        let font = Font::new(bytes.to_vec(), 0).unwrap();
        let glyph_id = skrifa::FontRef::new(bytes)
            .unwrap()
            .charmap()
            .map('A')
            .unwrap();
        let glyph = font.color_glyphs().get(glyph_id).unwrap();
        let mut sink = ColorSink {
            font: &font,
            operations: Vec::new(),
            error: None,
        };
        glyph.paint(&mut sink).unwrap();
        assert!(sink.error.is_none());
        let colors: Vec<&str> = sink
            .operations
            .iter()
            .map(|op| match op {
                PaintOperation::FillPath { color, d, .. } => {
                    assert!(!d.is_empty());
                    color.as_str()
                }
                _ => panic!("expected solid color path"),
            })
            .collect();
        assert_eq!(colors, ["#f1eb29"]);
        let shadow = font.color_glyphs().get(GlyphId::new(30)).unwrap();
        let mut shadow_sink = ColorSink {
            font: &font,
            operations: Vec::new(),
            error: None,
        };
        shadow.paint(&mut shadow_sink).unwrap();
        assert!(
            matches!(&shadow_sink.operations[..], [PaintOperation::FillPath { color, .. }] if color == "#274c00")
        );
    }

    #[test]
    fn preserves_color_transforms_and_reports_unsupported_compositing() {
        let bytes = include_bytes!("../../../shadow/DrShadow-Wasm.ttf");
        let font = Font::new(bytes.to_vec(), 0).unwrap();
        let mut sink = ColorSink {
            font: &font,
            operations: Vec::new(),
            error: None,
        };
        sink.push_transform(Matrix::from_elements([1.0, 2.0, 3.0, 4.0, 5.0, 6.0]));
        sink.push_clip_box(BoundingBox {
            x_min: 1.0,
            y_min: 2.0,
            x_max: 5.0,
            y_max: 8.0,
        });
        sink.fill(Brush::Solid {
            palette_index: 0xffff,
            alpha: 0.5,
        });
        sink.pop_clip();
        sink.pop_transform();
        assert!(matches!(&sink.operations[..], [
            PaintOperation::Transform { matrix },
            PaintOperation::ClipBox { x: 1.0, y: -8.0, width: 4.0, height: 6.0 },
            PaintOperation::Fill { color, opacity: 0.5 },
            PaintOperation::Pop, PaintOperation::Pop,
        ] if *matrix == [1.0, -2.0, -3.0, 4.0, 5.0, -6.0] && color == "currentColor"));
        sink.push_layer(CompositeMode::Multiply);
        assert!(sink.error.unwrap().contains("Multiply"));
    }
}
