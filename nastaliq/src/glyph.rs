use std::collections::BTreeMap;

use harfbuzz_wasm::{Buffer, BufferItem, CGlyphInfo, CGlyphPosition, Font};
use kurbo::{Affine, BezPath, Rect, Shape};
#[cfg(test)]
use skrifa::GlyphId;

use crate::{AnchorTable, Category, debug, dump_svg, get_scaled_outline};

const COLORS: [&str; 6] = ["red", "green", "blue", "yellow", "orange", "purple"];

#[allow(dead_code)]
pub enum Job {
    AdjustAdvance(i32),
    SetAdvance(i32),
    AdjustXOffset(i32),
    AdjustYOffset(i32),
    SetYOffset(i32),
    MarkInBariYe,
    MarkAdvancePadded,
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
    pub advance_padded: bool,
    pub category: Category,
}

impl std::fmt::Debug for GulzarGlyph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format!("Glyph[{}", self.name))?;
        if self.codepoint != 0 {
            f.write_str(&format!("={}", self.codepoint))?;
        }
        if self.x_offset != 0 || self.y_offset != 0 {
            f.write_str(&format!("@{},{}", self.x_offset, self.y_offset))?;
        }
        f.write_str(&format!("+{}", self.x_advance))?;
        f.write_str(&format!("({:?})", self.category))?;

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
            advance_padded: false,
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

    // The box around the glyph where it is, if it has an outline at all.
    pub fn positioned_bounding_box(&self) -> Option<Rect> {
        self.positioned_paths()
            .iter()
            .map(|path| path.bounding_box())
            .reduce(|a, b| a.union(b))
    }

    // Deliberately moves the job list, because we're done
    fn process_joblist(&mut self, jobs: Vec<Job>) {
        if jobs.is_empty() {
            return;
        }
        let mut debug_info = format!("Adjusting glyph {}: ", self.name);

        for job in jobs {
            match job {
                Job::AdjustAdvance(i) => {
                    debug_info.push_str(&format!("adjusting advance by {} ", i));
                    self.x_advance += i
                }
                Job::SetAdvance(i) => {
                    debug_info.push_str(&format!("setting advance to {} ", i));
                    self.x_advance = i
                }
                Job::AdjustXOffset(x) => {
                    debug_info.push_str(&format!("adjusting x offset by {} ", x));
                    self.x_offset += x
                }
                Job::AdjustYOffset(y) => {
                    debug_info.push_str(&format!("adjusting y offset by {} ", y));
                    self.y_offset += y
                }
                Job::SetYOffset(y) => {
                    debug_info.push_str(&format!("setting y offset to {} ", y));
                    self.y_offset = y
                }
                Job::MarkInBariYe => {
                    debug_info.push_str("marking in bari ye ");
                    self.in_bari_ye = true
                }
                Job::MarkAdvancePadded => {
                    debug_info.push_str("marking advance as padding ");
                    self.advance_padded = true
                }
            }
        }
        debug_info.push('\n');
        debug!(&debug_info);
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    pub fn from_font(
        font: &skrifa::FontRef,
        gid: GlyphId,
        location: Vec<skrifa::setting::VariationSetting>,
    ) -> Self {
        use skrifa::MetadataProvider;
        let glyph = font.outline_glyphs().get(gid).unwrap();
        let name = font.glyph_names().get(gid).unwrap();
        let location = font.axes().location(location);
        let x_advance = font
            .glyph_metrics(skrifa::prelude::Size::unscaled(), &location)
            .advance_width(gid)
            .unwrap_or_default() as i32;
        let settings =
            skrifa::outline::DrawSettings::unhinted(skrifa::prelude::Size::unscaled(), &location);
        let mut pen = crate::pens::BezGlyph::default();
        glyph.draw(settings, &mut pen).unwrap();
        Self {
            codepoint: gid.to_u32(),
            name: name.to_string(),
            paths: pen.0,
            cluster: 0,
            x_advance,
            x_total_advance: 0,
            y_advance: 0,
            x_offset: 0,
            y_offset: 0,
            in_bari_ye: false,
            advance_padded: false,
            category: Category::Base,
        }
    }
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
    pub fn new(
        buffer_ref: u32,
        font: &Font,
        anchors: &AnchorTable,
        scale: f32,
        outline_scale: f64,
    ) -> Self {
        let buf = Buffer::<GulzarGlyph>::from_ref(buffer_ref);
        let mut slf = GulzarBuffer { buf, scale };
        let mut cache: BTreeMap<u32, Vec<BezPath>> = BTreeMap::new();
        for item in slf.iter_mut() {
            item.name = font.get_glyph_name(item.codepoint);
        }
        for item in slf.iter_mut() {
            item.paths = cache
                .entry(item.codepoint)
                .or_insert_with(|| get_scaled_outline(font, item.codepoint, outline_scale))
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
        let active_indices = jobs
            .iter()
            .enumerate()
            .filter_map(|(i, g)| if !g.is_empty() { Some(i) } else { None })
            .collect::<Vec<usize>>();
        if active_indices.is_empty() {
            return;
        }
        for (glyph, joblist) in self.buf.glyphs.iter_mut().zip(jobs) {
            glyph.process_joblist(joblist);
        }
        self.update_totals();
        debug!("\n\n");
        dump_svg!(self, &active_indices);
    }

    pub fn get(&self, ix: usize) -> Option<&GulzarGlyph> {
        self.buf.glyphs.get(ix)
    }

    pub fn glyphs(&self) -> &[GulzarGlyph] {
        &self.buf.glyphs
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

    pub fn debug_svg(&self, highlight: &[usize]) {
        let Some(rect) = self
            .buf
            .glyphs
            .iter()
            .filter_map(|glyph| glyph.positioned_bounding_box())
            .reduce(|a, b| a.union(b))
        else {
            return; // Nothing to draw
        };
        // Glyph coordinates go up and SVG coordinates go down, so everything
        // is flipped with scale(1,-1), which puts a point at height y at -y.
        // The viewBox is in those same flipped coordinates, so its top is the
        // top of the glyphs, negated. A little padding keeps the outermost
        // strokes from being clipped.
        let pad = rect.width().max(rect.height()) * 0.05 + 10.0;
        let (view_x, view_y) = (rect.min_x() - pad, -rect.max_y() - pad);
        let (view_w, view_h) = (rect.width() + 2.0 * pad, rect.height() + 2.0 * pad);
        // A fixed size in pixels, in the proportions of the viewBox, so that
        // a browser shows the whole thing without having to be told.
        let width = 800.0;
        harfbuzz_wasm::debug(&format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{}" viewBox="{view_x} {view_y} {view_w} {view_h}"><g transform="scale(1,-1)">"#,
            width * view_h / view_w,
        ));
        for (i, glyph) in self.buf.glyphs.iter().enumerate() {
            for path in &glyph.positioned_paths() {
                let mut path = path.clone();
                round_path(&mut path);
                if let Some(highlight_index) = highlight.iter().position(|&x| x == i) {
                    let highlight_color = COLORS[highlight_index % COLORS.len()];
                    harfbuzz_wasm::debug(&format!(
                        r#"<path d="{}" fill="{}" />"#,
                        path.to_svg(),
                        highlight_color
                    ));
                } else {
                    harfbuzz_wasm::debug(&format!(r#"<path d="{}" />"#, path.to_svg()));
                }
            }
        }
        harfbuzz_wasm::debug("</g></svg>\n");
    }
}

fn round_point(point: &mut kurbo::Point) {
    point.x = (point.x * 1000.0).round() / 1000.0;
    point.y = (point.y * 1000.0).round() / 1000.0;
}
fn round_path(path: &mut BezPath) {
    // Round path elements to 2 dp
    for el in path.elements_mut() {
        match el {
            kurbo::PathEl::MoveTo(point) => round_point(point),
            kurbo::PathEl::LineTo(point) => round_point(point),
            kurbo::PathEl::QuadTo(point, point1) => {
                round_point(point);
                round_point(point1);
            }
            kurbo::PathEl::CurveTo(point, point1, point2) => {
                round_point(point);
                round_point(point1);
                round_point(point2);
            }
            kurbo::PathEl::ClosePath => {}
        }
    }
}
