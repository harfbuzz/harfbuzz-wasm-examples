mod bariye;
mod collision;
mod dist;
mod glyph;
mod kerning;

// Routines for interfacing with Harfbuzz
use harfbuzz_wasm::{Font, debug};
// With the Harfbuzz interface, we can choose how we want
// to represent a glyph. Here we use our own custom glyph
// representation so we can do clever things with it.
use glyph::{GulzarBuffer, GulzarGlyph};
// Kurbo is a library for doing mathematics on bezier curves.
use kurbo::{Affine, BezPath, Shape};
use std::collections::HashMap;

use wasm_bindgen::prelude::*;

use crate::{
    bariye::{mark_bari_ye, shift_bariye_dots},
    collision::{DotPosition, avoid_dots},
    kerning::kern,
};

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
        // Scale up 10% around the center.
        let center_vec = big_bounds.center().to_vec2();
        let affine = Affine::translate(center_vec * -1.0)
            * Affine::scale(1.12)
            * Affine::translate(center_vec);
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
    debug(&format!("Scale factor: {:}", scale_factor));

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
    // Okay, all glyphs affected by bari ye tail are marked.

    // Positioning steps: cursive attachment goes first
    perform_cursive_attachment(&mut buffer, &font, &anchors);

    // Let's move on to kerning.
    kern(&mut buffer, scale_factor);

    // We changed the advances so we should recompute.
    buffer.update_totals();

    shift_bariye_dots(&mut buffer, &font);

    // Let's do dot avoidance.
    avoid_dots(&mut buffer, scale_factor, &font, DotPosition::Below);
    avoid_dots(&mut buffer, scale_factor, &font, DotPosition::Above);

    // And we are done. Hand the buffer back to harfbuzz.

    1
}

// Performs rising cursive attachment, which is cursive attachment with the
// "right-to-left" lookup flag in OpenType: the last glyph of the word stays
// on the baseline and the glyphs before it rise, each one's "exit" anchor
// sitting on the "entry" anchor of the glyph which follows it.
//
// The buffer is in visual order (fina, medi, init, ...), so the glyph which
// follows a glyph in the word is its neighbour to the left. Marks (dots and
// the like) are skipped over: they don't break the joining chain.
fn perform_cursive_attachment(buffer: &mut GulzarBuffer, font: &Font, anchors: &AnchorTable) {
    let upem = font.get_face().get_upem() as f32;
    let (x_scale, y_scale) = font.get_scale();
    let scale_x = x_scale as f32 / upem;
    let scale_y = y_scale as f32 / upem;

    for i in 1..buffer.len() {
        let Some(child) = &buffer.get(i) else {
            continue;
        };
        // Only cursive glyphs join, and we need an exit anchor to know
        // where this glyph's join is.
        if !child.is_cursive_arabic() {
            continue;
        }
        let Some((exit_x, exit_y)) = anchors.exit(child) else {
            continue;
        };
        // The glyph it joins to is the nearest cursive glyph to its left.
        // Only marks may be stepped over: they share their base's cluster.
        // Anything else, a space say, breaks the joining chain.
        let cluster = buffer.get(i).unwrap().cluster;
        let mut parent_ix = None;
        for ix in (0..i).rev() {
            let glyph = &buffer.get(ix).unwrap();
            if glyph.is_cursive_arabic() {
                parent_ix = Some(ix);
                break;
            }
            if glyph.cluster != cluster {
                break;
            }
        }
        let Some(parent_ix) = parent_ix else {
            continue;
        };
        // No entry anchor means the two glyphs don't join.
        let Some((entry_x, entry_y)) = anchors.entry(buffer.get(parent_ix).unwrap()) else {
            continue;
        };

        // Where the parent has been positioned, including the rise it may
        // already have from being attached to a glyph further left; the
        // chain accumulates so that the whole word climbs from the last
        // glyph, which stays on the baseline.
        let Some(parent) = buffer.get(parent_ix) else {
            continue;
        };
        let parent_x = parent.x_total_advance + parent.x_offset;
        let parent_y = parent.y_offset;

        // Move the child so that its exit anchor sits on the parent's entry
        // anchor. Both anchors are in font units, so scale them to the
        // buffer's units first, rounding only the difference. In practice
        // the entry anchor sits at the parent's advance and the exit anchor
        // at the child's origin, so this mostly just raises the child.
        let dx = (entry_x - exit_x) as f32 * scale_x;
        let dy = (entry_y - exit_y) as f32 * scale_y;
        let Some(child) = buffer.get_mut(i) else {
            continue;
        };
        let child_x = child.x_total_advance + child.x_offset;
        child.x_offset += parent_x + dx.round() as i32 - child_x;
        child.y_offset = parent_y + dy.round() as i32;
    }
}
