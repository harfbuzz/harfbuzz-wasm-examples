#![deny(clippy::unwrap_used)]
mod attachment;
mod bariye;
#[cfg(test)]
mod bench;
mod collision;
mod dist;
mod glyph;
mod kerning;
#[cfg(test)]
mod pens;
mod profile;
mod spacing;

use fontdrasil::{
    coords::{CoordConverter, NormalizedCoord, UserCoord},
    types::Tag,
};
// Routines for interfacing with Harfbuzz
use harfbuzz_wasm::Font;
// With the Harfbuzz interface, we can choose how we want
// to represent a glyph. Here we use our own custom glyph
// representation so we can do clever things with it.
use glyph::{GulzarBuffer, GulzarGlyph};
// Kurbo is a library for doing mathematics on bezier curves.
use kurbo::{Affine, BezPath, Shape};
use read_fonts::{FontData, FontRead, tables::fvar::Fvar, types::GlyphId};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

use wasm_bindgen::prelude::*;

const DEBUGGING: bool = false;
const DEBUG_SVG: bool = false;

thread_local! {
    static PROFILES: RefCell<Option<Rc<ProfileTable>>> = const { RefCell::new(None) };
}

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
    profile::ProfileTable,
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
// table: glyph ID -> anchor name -> position in font units.
// Anchors are interpolated based on the weight axis (400-700 range).
#[derive(Debug, Default, Clone)]
struct AnchorTable {
    // Store by glyph ID for fast O(1) lookup during shaping
    glyphs: HashMap<GlyphId, HashMap<String, (i32, i32)>>,
    categories: HashMap<String, Category>,
}

impl AnchorTable {
    // Parses the binary ANKR table with weight interpolation.
    // Format: for each glyph:
    //   [glyph_id:u16][category:u8][anchor_count:u16]
    //   For each anchor: [name_len:u8][name:string][x400:i32][y400:i32][x700:i32][y700:i32]
    // Category encoding: 0=Base, 1=Mark, 2=Other
    fn parse_binary(data: &[u8], weight: f64, font: &Font) -> Self {
        let mut table = Self::default();
        let mut offset = 0;

        // Clamp weight to 400-700 range and compute interpolation factor
        let weight = weight.clamp(400.0, 700.0);
        let t = (weight - 400.0) / 300.0; // Interpolation factor 0.0 to 1.0

        while offset + 5 <= data.len() {
            // Read glyph ID, category, and anchor count
            let glyph_id = GlyphId::from(u16::from_le_bytes([data[offset], data[offset + 1]]));
            let category_code = data[offset + 2];
            let anchor_count = u16::from_le_bytes([data[offset + 3], data[offset + 4]]) as usize;
            offset += 5;

            // Convert category code to enum
            let category = match category_code {
                0 => Category::Base,
                1 => Category::Mark,
                _ => Category::Other,
            };

            // Get glyph name from font for category lookup
            let glyph_name = font.get_glyph_name(glyph_id.to_u32());
            table.categories.insert(glyph_name, category);

            let mut glyph_anchors = HashMap::new();

            for _ in 0..anchor_count {
                if offset >= data.len() {
                    break;
                }

                // Read anchor name length and name
                let name_len = data[offset] as usize;
                offset += 1;

                if offset + name_len > data.len() {
                    break;
                }

                let name = match std::str::from_utf8(&data[offset..offset + name_len]) {
                    Ok(s) => s.to_string(),
                    Err(_) => break,
                };
                offset += name_len;

                // Read coordinate pairs
                if offset + 16 > data.len() {
                    break;
                }

                let x400 = i32::from_le_bytes([
                    data[offset],
                    data[offset + 1],
                    data[offset + 2],
                    data[offset + 3],
                ]);
                let y400 = i32::from_le_bytes([
                    data[offset + 4],
                    data[offset + 5],
                    data[offset + 6],
                    data[offset + 7],
                ]);
                let x700 = i32::from_le_bytes([
                    data[offset + 8],
                    data[offset + 9],
                    data[offset + 10],
                    data[offset + 11],
                ]);
                let y700 = i32::from_le_bytes([
                    data[offset + 12],
                    data[offset + 13],
                    data[offset + 14],
                    data[offset + 15],
                ]);
                offset += 16;

                // Interpolate: pos = pos400 * (1 - t) + pos700 * t
                let x = (x400 as f64 * (1.0 - t) + x700 as f64 * t).round() as i32;
                let y = (y400 as f64 * (1.0 - t) + y700 as f64 * t).round() as i32;

                glyph_anchors.insert(name, (x, y));
            }

            if !glyph_anchors.is_empty() {
                table.glyphs.insert(glyph_id, glyph_anchors);
            }
        }

        table
    }

    fn anchor_by_id(&self, glyph_id: GlyphId, name: &str) -> Option<(i32, i32)> {
        self.glyphs.get(&glyph_id)?.get(name).copied()
    }

    // The point where a glyph joins the glyph which follows it in the word.
    fn exit(&self, _glyph: &GulzarGlyph, glyph_id: GlyphId) -> Option<(i32, i32)> {
        self.anchor_by_id(glyph_id, "exit")
    }

    // The point where a glyph joins the glyph which precedes it in the word.
    fn entry(&self, _glyph: &GulzarGlyph, glyph_id: GlyphId) -> Option<(i32, i32)> {
        self.anchor_by_id(glyph_id, "entry")
    }

    // An anchor which `mark` can use to sit on `host`: one named, say, "top"
    // on the host and "_top" on the mark, which is how the font says the two
    // belong together. Returns the shared name.
    fn shared_anchor(
        &self,
        _host: &GulzarGlyph,
        host_id: GlyphId,
        _mark: &GulzarGlyph,
        mark_id: GlyphId,
    ) -> Option<String> {
        let host_anchors = self.glyphs.get(&host_id)?;
        let mark_anchors = self.glyphs.get(&mark_id)?;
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
fn get_scaled_outline(font: &Font, glyph: u32, outline_scale: f64) -> Vec<BezPath> {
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
            Affine::translate(centre) * Affine::scale(outline_scale) * Affine::translate(-centre);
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
    let face = font.get_face();

    // Get our variable parameters from the font
    let mut coords = font.get_coords();
    let mut user_coords: HashMap<Tag, UserCoord> = HashMap::new();

    // Grab the fvar table
    let mut default_weight = 400.0;
    let fvar_data = face.reference_table("fvar");
    if let Ok(axes) = Fvar::read(FontData::new(fvar_data.as_slice())).and_then(|fvar| fvar.axes()) {
        let axes_length = axes.len();
        // Pad coords to axis length with zeros
        coords.extend(std::iter::repeat_n(0.0, axes_length - coords.len()));
        for (axis, coord) in axes.iter().zip(coords.iter()) {
            if axis.axis_tag() == Tag::new(b"wght") {
                default_weight = axis.default_value().to_f64();
            }
            let converter = CoordConverter::unmapped(
                UserCoord::new(axis.min_value().to_f64()),
                UserCoord::new(axis.default_value().to_f64()),
                UserCoord::new(axis.max_value().to_f64()),
            );
            let norm = NormalizedCoord::new(*coord as f64);
            user_coords.insert(axis.axis_tag(), norm.convert(&converter));
        }
    } else {
        debug!("Bad fvar table");
    }
    debug!(&format!("User coordinates: {:?}", user_coords));

    // Load the default-instance edge profiles once per WASM instance. The
    // instance is per face and survives between shape calls, so this is the
    // same lifetime as the anchor cache. The table is only valid at the
    // default weight, so it is used only when the current wght is the
    // default; anything else falls back to the live outlines.
    let profiles = PROFILES.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some(table) = cache.as_ref() {
            return Some(Rc::clone(table));
        }
        let data = face.reference_table("PRFL");
        if data.is_empty() {
            return None;
        }
        let table = Rc::new(ProfileTable::parse_binary(data.as_slice()));
        *cache = Some(Rc::clone(&table));
        Some(table)
    });
    let use_profiles = profiles.is_some()
        && user_coords
            .get(&Tag::new(b"wght"))
            .is_none_or(|weight| (weight.to_f64() - default_weight).abs() < 0.5);

    // Find out how big things are.
    let (x_scale, _y_scale) = font.get_scale();
    let upem = face.get_upem();
    let scale_factor: f32 = x_scale as f32 / upem as f32;
    debug!(&format!("Scale factor: {:}", scale_factor));

    // Extract the weight coordinate for anchor interpolation (WGHT axis)
    let weight = user_coords
        .get(&Tag::new(b"wght"))
        .map(|w| w.to_f64())
        .unwrap_or(400.0);
    debug!(&format!("Weight coordinate: {:}", weight));

    // Now we load the anchor data from the font - once. Tags are case sensitive:
    // this table really is tagged "ANKR". It can be missing (or empty) in a
    // font which hasn't been given anchors, in which case nothing joins.
    let anchor_data = face.reference_table("ANKR");
    let anchors = if anchor_data.is_empty() {
        AnchorTable::default()
    } else {
        AnchorTable::parse_binary(anchor_data.as_slice(), weight, &font)
    };

    // Get the Buffer from Harfbuzz and fill in the information
    // we need.
    let mut buffer = GulzarBuffer::new(
        buf_ref,
        &font,
        &anchors,
        scale_factor,
        user_coords[&Tag::new(b"OUTS")].to_f64() / 100.0,
    );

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
    let profile_table = if use_profiles {
        profiles.as_deref()
    } else {
        None
    };
    kern(
        &mut buffer,
        scale_factor,
        user_coords[&Tag::new(b"KERN")].to_f64(),
        profile_table,
    );
    // From here on we look for glyphs that collide. One collider does the
    // tests for the whole buffer, and keeps what it works out until a glyph
    // moves.
    let mut collider = Collider::new(
        buffer.glyphs(),
        scale_factor,
        user_coords[&Tag::new(b"DOTD")].to_f64(),
    );
    shift_bariye_dots(&mut buffer, &font, &mut collider);
    avoid_dots(
        &mut buffer,
        &mut collider,
        scale_factor,
        DotPosition::Below,
        user_coords[&Tag::new(b"DOTD")].to_f64() as f32,
    );
    avoid_dots(
        &mut buffer,
        &mut collider,
        scale_factor,
        DotPosition::Above,
        user_coords[&Tag::new(b"DOTD")].to_f64() as f32,
    );

    // Last of all, even out the gaps between words. This only moves the spaces
    // and what follows them, so it has to come after everything that looks at
    // where a glyph's ink is.
    debug!("\nEqualizing word spacing:\n\n");
    equalize_word_spacing(&mut buffer, user_coords[&Tag::new(b"SPAC")].to_f64());

    // And we are done. Hand the buffer back to harfbuzz.

    1
}
