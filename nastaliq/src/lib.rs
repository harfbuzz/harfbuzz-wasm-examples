#![deny(clippy::unwrap_used)]
mod attachment;
mod bariye;
mod collision;
mod dist;
mod glyph;
mod kerning;
mod spacing;

// Routines for interfacing with Harfbuzz
use harfbuzz_wasm::Font;
// With the Harfbuzz interface, we can choose how we want
// to represent a glyph. Here we use our own custom glyph
// representation so we can do clever things with it.
use glyph::{GulzarBuffer, GulzarGlyph};
// Kurbo is a library for doing mathematics on bezier curves.
use kurbo::{Affine, BezPath, Shape};
use std::collections::HashMap;

use wasm_bindgen::prelude::*;

const DEBUGGING: bool = false;
const DEBUG_SVG: bool = false;

#[macro_export]
macro_rules! debug {
    ($str:expr) => {
        if $crate::DEBUGGING {
            harfbuzz_wasm::debug(&$str);
        }
    };
}
#[macro_export]
macro_rules! dump_svg {
    ($buffer: expr, $highlight: expr) => {
        if $crate::DEBUG_SVG {
            $buffer.debug_svg($highlight);
        }
    };
}

use crate::{
    attachment::{perform_cursive_attachment, perform_mark_attachment},
    bariye::{mark_bari_ye, shift_bariye_dots},
    collision::{Collider, DotPosition, avoid_dots},
    kerning::kern,
    spacing::equalize_word_spacing,
};

// How much bigger than life the glyph outlines are made for the collision
// tests, so that glyphs which nearly touch are caught. Anything which wants
// the outline as drawn divides this back out.
pub const OUTLINE_SCALE: f64 = 1.12;

#[derive(Debug, Default, Copy, Clone, PartialEq)]
pub enum Category {
    #[default]
    Base,
    Mark,
    Other,
}

impl From<&str> for Category {
    fn from(value: &str) -> Self {
        match value {
            "Base" => Category::Base,
            "Mark" => Category::Mark,
            _ => Category::Other,
        }
    }
}

// The anchors of each glyph, read from the font's (non-standard) "ANKR"
// table: glyph name -> anchor name -> position in font units.
#[derive(Debug, Default)]
struct AnchorTable {
    glyphs: HashMap<String, HashMap<String, (i32, i32)>>,
    categories: HashMap<String, Category>,
}

impl AnchorTable {
    // Parses the "ANKR" table, a string with one line per glyph of the form
    // glyphname category anchor=x,y anchor2=x,y...
    fn parse(data: &str) -> Self {
        let mut table = Self::default();
        for line in data.lines() {
            let mut parts = line.split_whitespace();
            let Some(glyph_name) = parts.next() else {
                continue;
            };
            let Some(category) = parts.next() else {
                continue;
            };
            let mut glyph_anchors = HashMap::new();
            for anchor in parts {
                let mut anchor_parts = anchor.split('=');
                if let (Some(name), Some(coord)) = (anchor_parts.next(), anchor_parts.next()) {
                    let mut coord_parts = coord.split(',');
                    if let (Some(x), Some(y)) = (coord_parts.next(), coord_parts.next())
                        && let (Ok(x), Ok(y)) = (x.parse::<i32>(), y.parse::<i32>())
                    {
                        glyph_anchors.insert(name.to_string(), (x, y));
                    }
                }
            }
            table
                .categories
                .insert(glyph_name.to_string(), category.into());
            table.glyphs.insert(glyph_name.to_string(), glyph_anchors);
        }
        table
    }

    fn anchor(&self, glyph: &GulzarGlyph, name: &str) -> Option<(i32, i32)> {
        self.glyphs.get(&glyph.name)?.get(name).copied()
    }

    // The point where a glyph joins the glyph which follows it in the word.
    fn exit(&self, glyph: &GulzarGlyph) -> Option<(i32, i32)> {
        self.anchor(glyph, "exit")
    }

    // The point where a glyph joins the glyph which precedes it in the word.
    fn entry(&self, glyph: &GulzarGlyph) -> Option<(i32, i32)> {
        self.anchor(glyph, "entry")
    }

    // An anchor which `mark` can use to sit on `host`: one named, say, "top"
    // on the host and "_top" on the mark, which is how the font says the two
    // belong together. Returns the shared name.
    fn shared_anchor(&self, host: &GulzarGlyph, mark: &GulzarGlyph) -> Option<String> {
        let host_anchors = self.glyphs.get(&host.name)?;
        let mark_anchors = self.glyphs.get(&mark.name)?;
        let mut names: Vec<&str> = mark_anchors
            .keys()
            .filter_map(|name| name.strip_prefix('_'))
            .filter(|name| host_anchors.contains_key(*name))
            .collect();
        // Prefer the generic anchors, and order by name so that the choice
        // doesn't depend on the hash map's iteration order.
        names.sort_by_key(|name| match *name {
            "top" => (0, *name),
            "bottom" => (1, *name),
            _ => (2, *name),
        });
        names.first().map(|name| (*name).to_string())
    }
}

// Return a slightly scaled-up copy of a glyph's outline.
// We create this slightly bigger copy of the glyphs so that
// when we do collision tests between glyphs, they have a bit
// of breathing space around them.
fn get_scaled_outline(font: &Font, glyph: u32) -> Vec<BezPath> {
    let mut paths = font.get_outline(glyph);
    // Find a bounding box which encompasses all the paths by
    // taking the union of all of their bounding boxes.
    if let Some(big_bounds) = paths
        .iter()
        .map(|x| x.bounding_box())
        .reduce(|a, b| a.union(b))
    {
        // Scale up 10% around the center. (Affines are applied right to
        // left: move the centre to the origin, scale, and move it back.)
        let centre = big_bounds.center().to_vec2();
        let affine =
            Affine::translate(centre) * Affine::scale(OUTLINE_SCALE) * Affine::translate(-centre);
        for path in paths.iter_mut() {
            path.apply_affine(affine);
        }
    }
    paths
}

#[wasm_bindgen]
pub fn shape(
    _shape_plan: u32,
    font_ref: u32,
    buf_ref: u32,
    _features: u32,
    _num_features: u32,
) -> i32 {
    // OK, this is the main shaping routine. First, get hold
    // of Harfbuzz's copy of the font and use OpenType shaping.
    // This just gives glyph selection. No cursive attachment and
    // mark positioning, no kerning or collision mitigations yet.
    let font = Font::from_ref(font_ref);
    font.shape_with(buf_ref, "ot");

    // Find out how big things are.
    let face = font.get_face();
    let (x_scale, _y_scale) = font.get_scale();
    let upem = face.get_upem();
    let scale_factor: f32 = x_scale as f32 / upem as f32;
    debug!(&format!("Scale factor: {:}", scale_factor));

    // Now we load the anchor data from the font. Tags are case sensitive:
    // this table really is tagged "ANKR". It can be missing (or empty) in a
    // font which hasn't been given anchors, in which case nothing joins.
    let anchor_data = face.reference_table("ANKR");
    let anchor_string = if anchor_data.data.is_null() || anchor_data.length == 0 {
        ""
    } else {
        let bytes =
            unsafe { core::slice::from_raw_parts(anchor_data.data, anchor_data.length as usize) };
        core::str::from_utf8(bytes).unwrap_or_default()
    };
    let anchors = AnchorTable::parse(anchor_string);

    // Get the Buffer from Harfbuzz and fill in the information
    // we need.
    let mut buffer = GulzarBuffer::new(buf_ref, &font, &anchors, scale_factor);

    mark_bari_ye(&mut buffer, &font);
    // Positioning steps: cursive attachment goes first, then the marks are
    // hung off the glyphs it has placed.
    perform_cursive_attachment(&mut buffer, &font, &anchors);

    debug!("\n\nPerforming cursive attachment:\n\n");
    dump_svg!(buffer, &[]);
    perform_mark_attachment(&mut buffer, &anchors);
    debug!("\nPerforming mark attachment:\n\n");
    dump_svg!(buffer, &[]);
    debug!("Performing kerning:");
    kern(&mut buffer, scale_factor);
    // From here on we look for glyphs that collide. One collider does the
    // tests for the whole buffer, and keeps what it works out until a glyph
    // moves.
    let mut collider = Collider::new(buffer.glyphs(), scale_factor);
    shift_bariye_dots(&mut buffer, &font, &mut collider);
    avoid_dots(&mut buffer, &mut collider, scale_factor, DotPosition::Below);
    avoid_dots(&mut buffer, &mut collider, scale_factor, DotPosition::Above);

    // Last of all, even out the gaps between words. This only moves the spaces
    // and what follows them, so it has to come after everything that looks at
    // where a glyph's ink is.
    debug!("\nEqualizing word spacing:\n\n");
    equalize_word_spacing(&mut buffer);

    // And we are done. Hand the buffer back to harfbuzz.

    1
}
