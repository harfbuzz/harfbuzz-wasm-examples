use harfbuzz_wasm::kurbo::{Affine, BezPath};
use harfbuzz_wasm::{Buffer, BufferItem, CGlyphInfo, CGlyphPosition};

#[derive(Debug)]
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
    pub fn is_dot(&self) -> bool {
        self.name.ends_with("above-ar") || self.name.ends_with("below-ar")
    }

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
}
pub type GulzarBuffer = Buffer<GulzarGlyph>;
