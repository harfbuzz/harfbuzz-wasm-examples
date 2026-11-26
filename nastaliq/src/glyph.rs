use std::collections::BTreeMap;

use harfbuzz_wasm::{Buffer, BufferItem, CGlyphInfo, CGlyphPosition, Font};
use itertools::Itertools;
use kurbo::{Affine, BezPath, PathEl, PathSeg, Rect};

use crate::{AnchorTable, Category, get_scaled_outline};

#[allow(dead_code)]
pub enum Job {
    AdjustAdvance(i32),
    SetAdvance(i32),
    AdjustXOffset(i32),
    AdjustYOffset(i32),
    MarkInBariYe,
}

// This is the standard glyph representation but with a few more
// handy fields.
pub struct GulzarGlyph {
    pub codepoint: u32,
    pub name: String,
    pub paths: Vec<BezPath>,
    pub cluster: u32,
    pub x_advance: i32,
    pub x_total_advance: i32,
    pub y_advance: i32,
    pub x_offset: i32,
    pub y_offset: i32,
    pub in_bari_ye: bool,
    pub category: Category,
}

impl std::fmt::Debug for GulzarGlyph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format!("Glyph[{}", self.name))?;
        if self.codepoint != 0 {
            f.write_str(&format!("={}", self.codepoint))?;
        }
        f.write_str(&format!("+{}({:?})", self.x_advance, self.category))?;

        f.write_str("]")
        // f.debug_struct("GulzarGlyph")
        //     .field("codepoint", &self.codepoint)
        //     .field("name", &self.name)
        //     .field("cluster", &self.cluster)
        //     .field("x_advance", &self.x_advance)
        //     .field("y_advance", &self.y_advance)
        //     .field("x_offset", &self.x_offset)
        //     .field("y_offset", &self.y_offset)
        //     .field("in_bari_ye", &self.in_bari_ye)
        //     .field("category", &self.category)
        //     .finish()
    }
}

impl BufferItem for GulzarGlyph {
    fn from_c(info: CGlyphInfo, pos: CGlyphPosition) -> Self {
        Self {
            codepoint: info.codepoint,
            name: "".to_string(),
            paths: vec![],
            cluster: info.cluster,
            x_advance: pos.x_advance,
            x_total_advance: 0,
            y_advance: pos.y_advance,
            x_offset: pos.x_offset,
            y_offset: pos.y_offset,
            in_bari_ye: false,
            category: Category::Other,
        }
    }
    fn to_c(self) -> (CGlyphInfo, CGlyphPosition) {
        let info = CGlyphInfo {
            codepoint: self.codepoint,
            cluster: self.cluster,
            mask: 0,
            var1: 0,
            var2: 0,
        };
        let pos = CGlyphPosition {
            x_advance: self.x_advance,
            y_advance: self.y_advance,
            x_offset: self.x_offset,
            y_offset: self.y_offset,
            var: 0,
        };
        (info, pos)
    }
}

impl GulzarGlyph {
    // These routines will obviously need to be customized
    // for each font, but maybe in a production Nastaliq shaper
    // they would be driven from data in a font table.
    pub fn is_dot_below(&self) -> bool {
        self.name.ends_with("below-ar")
    }

    pub fn is_dot_above(&self) -> bool {
        self.name.ends_with("above-ar")
    }

    pub fn is_bari_ye(&self) -> bool {
        self.name.contains("yehbarree-ar.fina")
    }

    pub fn is_init(&self) -> bool {
        self.name.contains(".init")
    }

    pub fn is_isol(&self) -> bool {
        self.name.contains(".isol")
    }

    pub fn is_fina(&self) -> bool {
        self.name.contains(".fina")
    }

    // Not every joining form is needed by the shaper on its own, but these
    // predicates come as a set.
    #[allow(dead_code)]
    pub fn is_medi(&self) -> bool {
        self.name.contains(".medi")
    }

    // Unlike the tests above, this has to match the contextual variants too,
    // whose names carry their joining form as a component and then some
    // context (e.g. "behDotless-ar.medi.jeem"), because those are the glyphs
    // that actually take part in cursive joining.
    pub fn is_cursive_arabic(&self) -> bool {
        [".init", ".medi", ".fina", ".isol"]
            .iter()
            .any(|form| self.name.contains(form))
    }

    pub fn is_space(&self) -> bool {
        self.name.contains("space")
    }

    // This is the bounding box of the *positioned* glyph,
    // i.e. including the full running-total x advance.
    pub fn bounding_box(&self, font: &Font) -> Rect {
        let extents = font.get_glyph_extents(self.codepoint);
        let bl_x = extents.x_bearing + self.x_total_advance + self.x_offset;
        let bl_y = extents.y_bearing + extents.height + self.y_offset;
        let tr_x = bl_x + extents.width;
        let tr_y = bl_y - extents.height;
        Rect::from_points((bl_x as f64, bl_y as f64), (tr_x as f64, tr_y as f64))
    }

    // Similarly, kurbo representations of a glyph's paths
    // positioned absolutely.
    pub fn positioned_paths(&self) -> Vec<BezPath> {
        let mut paths = self.paths.clone(); // urgh
        let affine = Affine::translate((
            (self.x_total_advance + self.x_offset) as f64,
            self.y_offset as f64,
        ));
        for p in paths.iter_mut() {
            p.apply_affine(affine);
        }
        paths
    }

    // Terribly inefficient collision detector
    pub fn collides(&self, other: &GulzarGlyph, font: &Font) -> bool {
        // If the bounding boxes don't intersect, we can't collide.
        if self
            .bounding_box(font)
            .intersect(other.bounding_box(font))
            .area()
            == 0.0
        {
            return false;
        }
        let (sx, _sy) = font.get_scale();

        let my_paths = self.positioned_paths();
        let their_paths = other.positioned_paths();
        // We could do line sweep or something here, but proof of concept...
        for p1 in my_paths {
            for p2 in &their_paths {
                if intersects(&p1, p2, 50.0 * (sx as f64)) {
                    return true;
                }
            }
        }
        false
    }

    // Deliberately moves the job list, because we're done
    fn process_joblist(&mut self, jobs: Vec<Job>) {
        for job in jobs {
            match job {
                Job::AdjustAdvance(i) => self.x_advance += i,
                Job::SetAdvance(i) => self.x_advance = i,
                Job::AdjustXOffset(x) => self.x_offset += x,
                Job::AdjustYOffset(y) => self.y_offset += y,
                Job::MarkInBariYe => self.in_bari_ye = true,
            }
        }
    }
}

fn intersects(b1: &BezPath, b2: &BezPath, scale: f64) -> bool {
    let mut pts1 = vec![];
    let mut pts2 = vec![];
    b1.flatten(scale, |el| match el {
        PathEl::MoveTo(a) => pts1.push(a),
        PathEl::LineTo(a) => pts1.push(a),
        _ => {}
    });
    b2.flatten(scale, |el| match el {
        PathEl::MoveTo(a) => pts2.push(a),
        PathEl::LineTo(a) => pts2.push(a),
        _ => {}
    });
    for (&la1, &la2) in pts1.iter().circular_tuple_windows() {
        for (&lb1, &lb2) in pts2.iter().circular_tuple_windows() {
            let seg1 = PathSeg::Line(kurbo::Line::new(la1, la2));
            let seg2 = kurbo::Line::new(lb1, lb2);
            if !seg1.intersect_line(seg2).is_empty() {
                return true;
            }
        }
    }
    false
}

pub struct GulzarBuffer {
    buf: Buffer<GulzarGlyph>,
    scale: f32,
}
impl GulzarBuffer {
    pub fn len(&self) -> usize {
        self.buf.glyphs.len()
    }

    // We want to know three things: the name of each glyph,
    // their paths, and the running total advance, so this routine
    // just gets that information ready in the buffer to help us
    // for later.
    pub fn new(buffer_ref: u32, font: &Font, anchors: &AnchorTable, scale: f32) -> Self {
        let buf = Buffer::<GulzarGlyph>::from_ref(buffer_ref);
        let mut slf = GulzarBuffer { buf, scale };
        let mut cache: BTreeMap<u32, Vec<BezPath>> = BTreeMap::new();
        for item in slf.iter_mut() {
            item.name = font.get_glyph_name(item.codepoint);
        }
        for item in slf.iter_mut() {
            item.paths = cache
                .entry(item.codepoint)
                .or_insert_with(|| get_scaled_outline(font, item.codepoint))
                .clone(); // This clone is bad code, I know.
            item.category = *anchors
                .categories
                .get(&item.name)
                .unwrap_or(&Category::Other);
        }
        slf.update_totals();
        slf
    }

    // Normally Harfbuzz buffers give you the advance for each glyph
    // but it turns out to be quite useful for us to keep a running
    // total in the data structure representing each glyph.
    // We compute this total x advance by summing the advances.
    pub fn update_totals(&mut self) {
        let mut total_advance = 0;
        for item in self.buf.glyphs.iter_mut() {
            // Fill total advances
            item.x_total_advance = total_advance;
            total_advance += item.x_advance;
        }
    }

    pub fn next_base(&self, pos: usize) -> Option<(usize, &GulzarGlyph)> {
        let mut ix = pos + 1;
        while let Some(g) = self.buf.glyphs.get(ix) {
            // debug(&format!("considering {g:?}"));
            if g.is_space() {
                return None;
            }
            if g.category == Category::Base {
                return Some((ix, g));
            }
            ix += 1;
        }
        None
    }

    pub fn process_joblist(&mut self, jobs: Vec<Vec<Job>>) {
        for (glyph, joblist) in self.buf.glyphs.iter_mut().zip(jobs) {
            glyph.process_joblist(joblist);
        }
        self.update_totals();
    }

    pub fn get(&self, ix: usize) -> Option<&GulzarGlyph> {
        self.buf.glyphs.get(ix)
    }

    pub fn get_mut(&mut self, ix: usize) -> Option<&mut GulzarGlyph> {
        self.buf.glyphs.get_mut(ix)
    }
    pub fn iter(&self) -> impl Iterator<Item = &GulzarGlyph> {
        self.buf.glyphs.iter()
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut GulzarGlyph> {
        self.buf.glyphs.iter_mut()
    }

    /// Given a number in font units, return the scaled value for use in this buffer
    pub fn to_scaled_units(&self, u: i32) -> i32 {
        (self.scale * u as f32) as i32
    }

    pub fn create_joblist(&self) -> Vec<Vec<Job>> {
        let mut job_list: Vec<Vec<Job>> = vec![];
        for _ in 0..self.len() {
            job_list.push(vec![]);
        }
        job_list
    }
}
