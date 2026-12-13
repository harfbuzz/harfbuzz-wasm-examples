#![warn(missing_docs)]
#![allow(dead_code)]
//! Interface to Harfbuzz's WASM exports
//!
//! This crate is designed to make it easier to write a
//! WASM shaper for your font using Rust. It binds the
//! functions exported by Harfbuzz into the WASM runtime,
//! and wraps them in an ergonomic interface using Rust
//! structures. For example, here is a basic shaping engine:
//!
//!
//! ```rust
//! #[wasm_bindgen]
//! pub fn shape(font_ref: u32, buf_ref: u32) -> i32 {
//!     let font = Font::from_ref(font_ref);
//!     let mut buffer = GlyphBuffer::from_ref(buf_ref);
//!     for mut item in buffer.glyphs.iter_mut() {
//!         // Map character to glyph
//!         item.codepoint = font.get_glyph(codepoint, 0);
//!         // Set advance width
//!         item.h_advance = font.get_glyph_h_advance(item.codepoint);
//!     }
//!     1
//! }
//! ```
use std::ffi::{c_int, CStr, CString};

// Re-export kurbo so users get the same version as this crate
#[cfg(feature = "kurbo")]
pub use kurbo;

use font_types::F2Dot14;

// We don't use #[wasm_bindgen] here because that makes
// assumptions about Javascript calling conventions. We
// really do just want to import some C symbols and run
// them in unsafe-land!
#[link(wasm_import_module = "env")]
extern "C" {
    fn script_get_horizontal_direction(script: u32) -> u32;

    fn blob_free(blob: *mut Blob);

    fn buffer_contents_realloc(contents: *mut BufferContents, size: u32) -> bool;
    fn buffer_contents_free(contents: *mut BufferContents);
    fn buffer_copy_contents(buffer: u32, contents: *mut BufferContents) -> bool;
    fn buffer_set_contents(buffer: u32, contents: *const BufferContents) -> bool;
    fn buffer_get_direction(buffer: u32) -> u32;
    fn buffer_get_script(buffer: u32) -> u32;
    fn buffer_reverse(buffer: u32);
    fn buffer_reverse_clusters(buffer: u32);

    fn face_create(blob: *const Blob, index: u32) -> u32;
    fn face_copy_table(face: u32, tag: u32, blob: *mut Blob) -> bool;
    fn face_get_upem(face: u32) -> u32;
    fn face_destroy(face: u32);

    fn font_create(face: u32) -> u32;
    //fn font_destroy(font: u32);
    fn font_get_face(font: u32) -> u32;
    fn font_get_scale(font: u32, x_scale: *mut i32, y_scale: *mut i32);
    fn font_get_glyph(font: u32, unicode: u32, uvs: u32) -> u32;
    fn font_get_glyph_h_advance(font: u32, glyph: u32) -> i32;
    fn font_get_glyph_v_advance(font: u32, glyph: u32) -> i32;
    fn font_get_glyph_extents(font: u32, glyph: u32, extents: *mut CGlyphExtents) -> bool;
    fn font_glyph_to_string(font: u32, glyph: u32, str: *const u8, len: u32);
    fn coords_free(coords: *mut CCoords);
    fn font_copy_coords(font: u32, coords: *mut CCoords) -> bool;
    fn font_set_coords(font: u32, coords: *const CCoords) -> bool;

    fn glyph_outline_free(outline: *mut CGlyphOutline);
    fn font_copy_glyph_outline(font: u32, glyph: u32, outline: *mut CGlyphOutline) -> bool;

    fn feature_copy_contents(features: u32, num_features: u32, output: *mut CFFeatures) -> bool;
    fn features_free(features: *mut CFFeatures);
    fn shape_with(
        font: u32,
        buffer: u32,
        features: u32,
        num_features: u32,
        shaper: *const u8,
    ) -> i32;

    fn debugprint(s: *const u8);
}

/// The `len` values that Harfbuzz put at `data`, or the empty slice if
/// there are none to be had.
///
/// Harfbuzz gives a length of 0 where it had nothing to copy or could not
/// make the copy. The pointer that comes with it may be null, which
/// `slice::from_raw_parts` is not to be given, or may name a block that
/// holds nothing of use: a length of 0 gives the empty slice whatever the
/// pointer is.
///
/// # Safety
///
/// If `data` is not null and `len` is not 0, then `data` must point to
/// `len` initialized values of `T` in one allocation, and nothing may
/// write those values or free the allocation for the lifetime `'a`, which
/// the caller chooses.
unsafe fn host_slice<'a, T>(data: *const T, len: usize) -> &'a [T] {
    let most = isize::MAX as usize / std::mem::size_of::<T>().max(1);
    // An alignment is a power of two.
    let aligned = data as usize & (std::mem::align_of::<T>() - 1) == 0;
    if data.is_null() || len == 0 || len > most || !aligned {
        return &[];
    }
    // SAFETY: `data` is not null and `len` is not 0, so the caller has
    // promised `len` initialized values of `T` in one allocation, neither
    // written nor freed while `'a` lasts. `data` is aligned for `T` and
    // the slice is at most `isize::MAX` bytes: both checked above. That
    // is all that `slice::from_raw_parts` asks for.
    unsafe { std::slice::from_raw_parts(data, len) }
}

/// The direction text runs in, as Harfbuzz numbers the directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Direction {
    /// Not a valid direction.
    Invalid = 0,
    /// Left to right.
    LeftToRight = 4,
    /// Right to left.
    RightToLeft = 5,
    /// Top to bottom.
    TopToBottom = 6,
    /// Bottom to top.
    BottomToTop = 7,
}

impl Direction {
    /// Convert the number that Harfbuzz uses for a direction.
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            4 => Self::LeftToRight,
            5 => Self::RightToLeft,
            6 => Self::TopToBottom,
            7 => Self::BottomToTop,
            _ => Self::Invalid,
        }
    }

    /// Whether this is a valid direction.
    pub fn is_valid(self) -> bool {
        ((self as u32) & !3) == 4
    }

    /// Whether text in this direction runs horizontally.
    pub fn is_horizontal(self) -> bool {
        ((self as u32) & !1) == 4
    }

    /// Whether text in this direction runs vertically.
    pub fn is_vertical(self) -> bool {
        ((self as u32) & !1) == 6
    }

    /// Whether this direction runs forwards.
    pub fn is_forward(self) -> bool {
        ((self as u32) & !2) == 4
    }

    /// Whether this direction runs backwards.
    pub fn is_backward(self) -> bool {
        ((self as u32) & !2) == 5
    }

    /// The direction opposite to this one.
    pub fn reverse(self) -> Self {
        Self::from_raw((self as u32) ^ 1)
    }

    /// The direction Harfbuzz lays a script out in horizontally.
    ///
    /// `script` is an ISO 15924 script tag, such as `b"Latn"`.
    pub fn for_script(script: [u8; 4]) -> Self {
        Self::from_raw(unsafe { script_get_horizontal_direction(u32::from_be_bytes(script)) })
    }
}

/// An opaque reference to a font at a given size and
/// variation. It is equivalent to the `hb_font_t` pointer
/// in Harfbuzz.
///
/// A font from [`Font::from_ref`] belongs to Harfbuzz, which destroys
/// it when the shaping is done. A font from [`Font::create`] belongs to
/// this module, and is destroyed when the `Font` is dropped.
#[derive(Debug)]
pub struct Font {
    ptr: u32,
    owned: bool,
}

impl Font {
    /// Initialize a `Font` struct from the reference provided
    /// by Harfbuzz to the `shape` function.
    pub fn from_ref(ptr: u32) -> Self {
        Self { ptr, owned: false }
    }

    /// Create a font from a face.
    ///
    /// The font is destroyed when it is dropped. Returns `None` if
    /// Harfbuzz could not make one.
    pub fn create(face: &Face) -> Option<Self> {
        let ptr = unsafe { font_create(face.ptr) };
        if ptr == 0 {
            None
        } else {
            Some(Self { ptr, owned: true })
        }
    }

    /// Call the given Harfbuzz shaper on a buffer reference.
    ///
    /// For example, `font.shape_with(buffer_ref, "ot")` will
    /// run standard OpenType shaping, allowing you to modify
    /// the buffer contents after glyph mapping, substitution
    /// and positioning has taken place.
    pub fn shape_with(&self, buffer_ref: u32, shaper: &str) {
        let c_shaper = CString::new(shaper).unwrap();
        unsafe {
            shape_with(self.ptr, buffer_ref, 0, 0, c_shaper.as_ptr() as *const u8);
        }
    }

    /// Return the font face object that this font belongs to.
    pub fn get_face(&self) -> Face {
        Face {
            ptr: unsafe { font_get_face(self.ptr) },
            owned: false,
        }
    }

    /// Map a Unicode codepoint to a glyph ID.
    ///
    /// The `uvs` parameter specifies a Unicode Variation
    /// Selector codepoint which is used in conjunction with
    /// [format 14 cmap tables](https://learn.microsoft.com/en-us/typography/opentype/spec/cmap#format-14-unicode-variation-sequences)
    /// to provide alternate glyph mappings for characters with
    /// Unicode Variation Sequences. Generally you will pass
    /// `0`.
    pub fn get_glyph(&self, unicode: u32, uvs: u32) -> u32 {
        unsafe { font_get_glyph(self.ptr, unicode, uvs) }
    }

    /// Get the extents for a given glyph ID, in its design position.
    pub fn get_glyph_extents(&self, glyph: u32) -> CGlyphExtents {
        let mut extents = CGlyphExtents::default();
        unsafe {
            font_get_glyph_extents(self.ptr, glyph, &mut extents);
        }
        extents
    }

    /// Get the default advance width for a given glyph ID.
    pub fn get_glyph_h_advance(&self, glyph: u32) -> i32 {
        unsafe { font_get_glyph_h_advance(self.ptr, glyph) }
    }

    /// Get the default vertical advance for a given glyph ID.
    pub fn get_glyph_v_advance(&self, glyph: u32) -> i32 {
        unsafe { font_get_glyph_v_advance(self.ptr, glyph) }
    }

    /// Get the name of a glyph.
    ///
    /// If no names are provided by the font, names of the form
    /// `gidXXX` are constructed.
    pub fn get_glyph_name(&self, glyph: u32) -> String {
        let mut s = [1u8; 32];
        unsafe {
            font_glyph_to_string(self.ptr, glyph, s.as_mut_ptr(), 32);
        }
        unsafe { CStr::from_ptr(s.as_ptr() as *const _) }
            .to_str()
            .unwrap()
            .to_string()
    }

    /// Get the X and Y scale factor applied to this font.
    ///
    /// This should be divided by the units per em value to
    /// provide a scale factor mapping from design units to
    /// user units. (See [`Face::get_upem`].)
    pub fn get_scale(&self) -> (i32, i32) {
        let mut x_scale: i32 = 0;
        let mut y_scale: i32 = 0;
        unsafe {
            font_get_scale(
                self.ptr,
                &mut x_scale as *mut c_int,
                &mut y_scale as *mut c_int,
            )
        };
        (x_scale, y_scale)
    }

    /// Get the font's normalized variation coordinates.
    ///
    /// The values are in the fixed-point form that
    /// `hb_font_get_var_coords_normalized` returns. The vector is empty
    /// if the font has no variation coordinates.
    pub fn get_coords(&self) -> Vec<f32> {
        let mut coords = CCoords {
            length: 0,
            coords: std::ptr::null_mut(),
        };
        unsafe { font_copy_coords(self.ptr, &mut coords) };
        // SAFETY: if `font_copy_coords` copied anything, `coords` names
        // exactly that many initialized values, in a block that it
        // allocated in this module. Only `coords` has the pointer:
        // nothing writes the block, and `coords_free` below frees it
        // after the last use of the slice.
        let result = unsafe { host_slice(coords.coords, coords.length as usize) }
            .iter()
            .map(|&x| F2Dot14::from_bits(x as i16).to_f32())
            .collect::<Vec<f32>>();
        unsafe { coords_free(&mut coords) };
        result
    }

    /// Set the font's normalized variation coordinates.
    ///
    /// The values are in the fixed-point form that
    /// `hb_font_set_var_coords_normalized` takes; an empty slice gives
    /// the font its default instance. Returns whether Harfbuzz took
    /// them.
    pub fn set_coords(&self, coords: &[i32]) -> bool {
        let coords = CCoords {
            length: coords.len() as u32,
            coords: coords.as_ptr() as *mut i32,
        };
        unsafe { font_set_coords(self.ptr, &coords) }
    }

    #[cfg(feature = "kurbo")]
    /// Get the outline of a glyph as a vector of bezier paths
    pub fn get_outline(&self, glyph: u32) -> Vec<kurbo::BezPath> {
        let mut outline = CGlyphOutline {
            n_points: 0,
            points: std::ptr::null_mut(),
            n_contours: 0,
            contours: std::ptr::null_mut(),
        };
        // SAFETY: `font_copy_glyph_outline` takes a font token, a glyph
        // and a pointer to a `glyph_outline_t` that it may read and write
        // for the call. `self.ptr` is the token this `Font` was made from,
        // and `&mut outline` is a live, exclusive `CGlyphOutline`, which
        // has the layout of `glyph_outline_t` (`repr(C)`: a count and a
        // pointer, twice, of 32 bits each in a module). The outline goes
        // in empty, so Harfbuzz frees nothing of ours.
        unsafe {
            font_copy_glyph_outline(self.ptr, glyph, &mut outline);
        }
        // SAFETY: Harfbuzz leaves both counts at 0 unless it made the
        // copy: then `n_contours` indices are at `contours` and `n_points`
        // points at `points`, each in a block that it allocated in this
        // module for this call. A point is two floats and a number, and
        // an index is a number: any bits are a value of those. A count of
        // 0 may come with any pointer, which `host_slice` then does not
        // look at. Only `outline` has the pointers: nothing writes the
        // blocks, and they are freed by `glyph_outline_free` at the end of
        // this function, after the last use of the two slices.
        let end_pts_of_contours: &[usize] =
            unsafe { host_slice(outline.contours, outline.n_contours) };
        let points: &[CGlyphOutlinePoint] = unsafe { host_slice(outline.points, outline.n_points) };
        let mut results: Vec<kurbo::BezPath> = vec![];
        let mut start_pt: usize = 0;
        for end_pt in end_pts_of_contours {
            let this_contour = &points[start_pt..*end_pt];
            start_pt = *end_pt;
            let mut path = kurbo::BezPath::new();
            let mut ix = 0;
            while ix < this_contour.len() {
                let point = &this_contour[ix];
                match point.pointtype {
                    MOVE_TO => path.move_to((point.x as f64, point.y as f64)),
                    LINE_TO => path.line_to((point.x as f64, point.y as f64)),
                    QUADRATIC_TO => {
                        ix += 1;
                        let end_pt = &this_contour[ix];
                        path.quad_to(
                            (point.x as f64, point.y as f64),
                            (end_pt.x as f64, end_pt.y as f64),
                        );
                    }
                    CUBIC_TO => {
                        ix += 1;
                        let mid_pt = &this_contour[ix];
                        ix += 1;
                        let end_pt = &this_contour[ix];
                        path.curve_to(
                            (point.x as f64, point.y as f64),
                            (mid_pt.x as f64, mid_pt.y as f64),
                            (end_pt.x as f64, end_pt.y as f64),
                        );
                    }
                    // A type that Harfbuzz did not have when this was
                    // written.
                    _ => {}
                }
                ix += 1;
            }
            path.close_path();
            results.push(path);
        }
        unsafe { glyph_outline_free(&mut outline) };
        results
    }
}

/*impl Drop for Font {
    fn drop(&mut self) {
        if self.owned {
            unsafe { font_destroy(self.ptr) }
        }
    }
}*/

/// An opaque reference to a font face, equivalent to the `hb_face_t` pointer
/// in Harfbuzz.
///
/// This is generally returned from [`Font::get_face`].
///
/// A face from [`Font::get_face`] belongs to Harfbuzz, which destroys it
/// when the shaping is done. A face from [`Face::create`] belongs to this
/// module, and is destroyed when the `Face` is dropped.
#[derive(Debug)]
pub struct Face {
    ptr: u32,
    owned: bool,
}

impl Face {
    /// Create a face from the contents of a blob.
    ///
    /// `index` selects the face in a font collection. Harfbuzz copies
    /// the data, so the blob may be dropped afterwards. The face is
    /// destroyed when it is dropped. Returns `None` if Harfbuzz could
    /// not make one.
    pub fn create(blob: &Blob, index: u32) -> Option<Self> {
        let ptr = unsafe { face_create(blob, index) };
        if ptr == 0 {
            None
        } else {
            Some(Self { ptr, owned: true })
        }
    }

    /// Get a blob containing the contents of the given binary font table.
    ///
    /// The blob is empty if the font has no such table.
    pub fn reference_table(&self, tag: &str) -> Blob {
        let mut tag_u: u32 = 0;
        let mut chars = tag.chars();
        tag_u |= (chars.next().unwrap() as u32) << 24;
        tag_u |= (chars.next().unwrap() as u32) << 16;
        tag_u |= (chars.next().unwrap() as u32) << 8;
        tag_u |= chars.next().unwrap() as u32;
        let mut blob = Blob {
            data: std::ptr::null_mut(),
            length: 0,
        };
        // SAFETY: `face_copy_table` takes a face token and a pointer to a
        // `blob_t` that it may read and write for the call. `self.ptr` is
        // the token this `Face` was made from, and `&mut blob` is a live,
        // exclusive `Blob`, which has the layout of `blob_t` (`repr(C)`:
        // a `u32` length, then the data pointer). The blob goes in empty,
        // so Harfbuzz frees nothing of ours. It leaves it empty, or with
        // `data` naming a block of `length` bytes that it allocated in
        // this module and filled with the table: the invariant of `Blob`.
        unsafe {
            face_copy_table(self.ptr, tag_u, &mut blob);
        }
        blob
    }

    /// Get the face's design units per em.
    pub fn get_upem(&self) -> u32 {
        unsafe { face_get_upem(self.ptr) }
    }
}

impl Drop for Face {
    fn drop(&mut self) {
        if self.owned {
            unsafe { face_destroy(self.ptr) }
        }
    }
}

/// Trait implemented by custom structs representing buffer items
pub trait BufferItem {
    /// Construct an item in your preferred representation out of the info and position data provided by Harfbuzz.
    fn from_c(info: CGlyphInfo, position: CGlyphPosition) -> Self;
    /// Return info and position data to Harfbuzz.
    fn to_c(self) -> (CGlyphInfo, CGlyphPosition);
}

/// Generic representation of a Harfbuzz buffer item.
///
/// By making this generic, we allow you to implement your own
/// representations of buffer items; for example, in your shaper,
/// you may want certain fields to keep track of the glyph's name,
/// extents, or shape, so you would want a custom struct to represent
/// buffer items. If you don't care about any of them, use the
/// supplied `GlyphBuffer` struct.
#[derive(Debug)]
pub struct Buffer<T: BufferItem> {
    _ptr: u32,
    /// Glyphs in the buffer
    pub glyphs: Vec<T>,
}

impl<T: BufferItem> Buffer<T> {
    /// Construct a buffer from the pointer Harfbuzz provides to the WASM.
    ///
    /// The `Buffer` struct implements Drop, meaning that when the shaping
    /// function is finished, the buffer contents are sent back to Harfbuzz.
    pub fn from_ref(ptr: u32) -> Self {
        let mut buffer = Buffer {
            _ptr: ptr,
            glyphs: Vec::new(),
        };
        buffer.reload();
        buffer
    }

    /// The direction of the buffer.
    pub fn get_direction(&self) -> Direction {
        Direction::from_raw(unsafe { buffer_get_direction(self._ptr) })
    }

    /// The script of the buffer, as an ISO 15924 tag such as `b"Latn"`.
    pub fn get_script(&self) -> [u8; 4] {
        u32_to_tag(unsafe { buffer_get_script(self._ptr) })
    }

    /// Reverse the order of the glyphs in the buffer.
    pub fn reverse(&mut self) {
        self.write_back();
        unsafe { buffer_reverse(self._ptr) };
        self.reload();
    }

    /// Reverse the order of the glyphs, and of the glyphs within each
    /// cluster.
    pub fn reverse_clusters(&mut self) {
        self.write_back();
        unsafe { buffer_reverse_clusters(self._ptr) };
        self.reload();
    }

    fn reload(&mut self) {
        let mut contents = BufferContents::new();
        let copied = unsafe { buffer_copy_contents(self._ptr, &mut contents) };
        if !copied {
            panic!("Couldn't copy buffer contents");
        }
        // SAFETY: `buffer_copy_contents` returned true, so `length` is 0
        // or `info` and `position` each name that many items, in a block
        // that Harfbuzz allocated in this module for this call and filled
        // in. Only `contents` has the pointers: nothing writes the blocks,
        // and they are freed when `contents` is dropped, after both have
        // been copied into vectors.
        let positions = contents.positions().to_vec();
        let infos = contents.infos().to_vec();
        self.glyphs = infos
            .into_iter()
            .zip(positions)
            .map(|(info, position)| T::from_c(info, position))
            .collect();
    }

    fn write_back(&mut self) {
        let glyphs = std::mem::take(&mut self.glyphs);
        let (mut infos, mut positions): (Vec<CGlyphInfo>, Vec<CGlyphPosition>) =
            glyphs.into_iter().map(|g| g.to_c()).unzip();
        let contents = BufferContents {
            length: positions.len() as u32,
            info: infos.as_mut_ptr(),
            position: positions.as_mut_ptr(),
        };
        let copied = unsafe { buffer_set_contents(self._ptr, &contents) };
        // The two arrays are Rust's, not Harfbuzz's: `BufferContents::drop`
        // must not give them back to the host.
        std::mem::forget(contents);
        if !copied {
            panic!("Couldn't set buffer contents");
        }
    }
}

impl<T: BufferItem> Drop for Buffer<T> {
    fn drop(&mut self) {
        self.write_back();
    }
}

/// Some data provided by Harfbuzz.
///
/// Harfbuzz allocates the memory for it in the module, and gets it back
/// when the `Blob` is dropped.
#[derive(Debug)]
#[repr(C)]
pub struct Blob {
    // INVARIANT: either `length` is 0, or `data` names a block of `length`
    // initialized bytes that Harfbuzz allocated in this module for this
    // `Blob` alone and that has not been freed. The fields are private so
    // that nothing outside this crate can make a `Blob` or change one.
    /// Length of the blob in bytes
    length: u32,
    /// A raw pointer to the contents
    data: *mut u8,
}

impl Blob {
    /// The contents.
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: by the invariant, if `length` is not 0 then `data` names
        // one block of `length` initialized bytes. Only this `Blob` knows
        // the block: nothing writes it, and it is freed in `drop`, which
        // takes `&mut self` and so cannot run while the slice borrows
        // `self`.
        unsafe { host_slice(self.data, self.length as usize) }
    }

    /// Length of the contents in bytes.
    pub fn len(&self) -> usize {
        self.length as usize
    }

    /// Whether there are no contents.
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }
}

impl Drop for Blob {
    fn drop(&mut self) {
        // SAFETY: `blob_free` takes a pointer to a `blob_t` that it may
        // read and write for the call, whose `data` is null or a block
        // that Harfbuzz allocated in this module and has not freed; it
        // frees the block and empties the structure, or does neither if
        // the call has used up its allowance of work. `self` is a live,
        // exclusive `Blob` with the layout of `blob_t` (`repr(C)`). By the
        // invariant `data` is such a block or the blob is empty, in which
        // case `data` is null: `reference_table` starts from null, and
        // Harfbuzz only stores a block together with a length that is
        // not 0. The block is freed once: `drop` runs once, nothing else
        // calls `blob_free`, and a `Blob` cannot be copied.
        unsafe { blob_free(self) }
    }
}

/// Glyph information in a buffer item provided by Harfbuzz
///
/// You'll only need to interact with this if you're writing
/// your own buffer item structure.
#[repr(C)]
#[derive(Debug, Clone)]
pub struct CGlyphInfo {
    pub codepoint: u32,
    pub mask: u32,
    pub cluster: u32,
    pub var1: u32,
    pub var2: u32,
}

/// Glyph positioning information in a buffer item provided by Harfbuzz
///
/// You'll only need to interact with this if you're writing
/// your own buffer item structure.
#[derive(Debug, Clone)]
#[repr(C)]
pub struct CGlyphPosition {
    pub x_advance: i32,
    pub y_advance: i32,
    pub x_offset: i32,
    pub y_offset: i32,
    pub var: u32,
}

/// Glyph extents
#[derive(Debug, Clone, Default)]
#[repr(C)]
pub struct CGlyphExtents {
    /// The scaled left side bearing of the glyph
    pub x_bearing: i32,
    /// The scaled coordinate of the top of the glyph
    pub y_bearing: i32,
    /// The width of the glyph
    pub width: i32,
    /// The height of the glyph
    pub height: i32,
}

#[repr(C)]
struct CCoords {
    length: u32,
    coords: *mut i32,
}

/// An OpenType feature passed to the shaper.
#[derive(Debug, Clone, Copy)]
pub struct Feature {
    /// The feature tag (e.g. `TAG(b'k', b'e', b'r', b'n')`)
    pub tag: [u8; 4],
    /// The feature value (0 = off, 1 = on, etc.)
    pub value: u32,
    /// Start index of the feature range, or `FEATURE_GLOBAL_START`
    pub start: u32,
    /// End index of the feature range, or `FEATURE_GLOBAL_END`
    pub end: u32,
}

/// Start index for features that apply globally.
pub const FEATURE_GLOBAL_START: u32 = 0;
/// End index for features that apply globally.
pub const FEATURE_GLOBAL_END: u32 = u32::MAX;

/// Room for the glyph info and position arrays of a Harfbuzz buffer.
///
/// Harfbuzz allocates the arrays in this module's memory, and frees the
/// room when the `BufferContents` is dropped.
#[derive(Debug)]
#[repr(C)]
pub struct BufferContents {
    length: u32,
    info: *mut CGlyphInfo,
    position: *mut CGlyphPosition,
}

impl BufferContents {
    /// Empty contents, with no room for any items.
    pub fn new() -> Self {
        Self {
            length: 0,
            info: std::ptr::null_mut(),
            position: std::ptr::null_mut(),
        }
    }

    /// Make room for `size` items, keeping the items that are there.
    ///
    /// Returns whether Harfbuzz could make the room. It always can when
    /// there is room for `size` items already.
    pub fn realloc(&mut self, size: u32) -> bool {
        unsafe { buffer_contents_realloc(self, size) }
    }

    /// The number of items there is room for.
    pub fn len(&self) -> usize {
        self.length as usize
    }

    /// Whether there is no room for any items.
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    // Only meaningful after a successful `buffer_copy_contents`, which
    // fills the room. `realloc` alone leaves it uninitialized.
    fn infos(&self) -> &[CGlyphInfo] {
        unsafe { host_slice(self.info, self.length as usize) }
    }

    // Only meaningful after a successful `buffer_copy_contents`, which
    // fills the room. `realloc` alone leaves it uninitialized.
    fn positions(&self) -> &[CGlyphPosition] {
        unsafe { host_slice(self.position, self.length as usize) }
    }
}

impl Default for BufferContents {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for BufferContents {
    fn drop(&mut self) {
        unsafe { buffer_contents_free(self) }
    }
}

#[derive(Debug)]
#[repr(C)]
struct CFFeatures {
    length: u32,
    features: *mut CFeature,
}

#[derive(Debug, Clone, Copy)]
#[repr(C)]
struct CFeature {
    tag: u32,
    value: u32,
    start: u32,
    end: u32,
}

/// Ergonomic representation of a Harfbuzz buffer item
///
/// Harfbuzz buffers are normally split into two arrays,
/// one representing glyph information and the other
/// representing glyph positioning. In Rust, this would
/// require lots of zipping and unzipping, so we zip them
/// together into a single structure for you.
#[derive(Debug, Clone, Copy)]
pub struct Glyph {
    /// The Unicode codepoint or glyph ID of the item
    pub codepoint: u32,
    /// The index of the cluster in the input text where this came from
    pub cluster: u32,
    /// The horizontal advance of the glyph
    pub x_advance: i32,
    /// The vertical advance of the glyph
    pub y_advance: i32,
    /// The horizontal offset of the glyph
    pub x_offset: i32,
    /// The vertical offset of the glyph
    pub y_offset: i32,
    /// You can use this for whatever you like
    pub flags: u32,
}
impl BufferItem for Glyph {
    fn from_c(info: CGlyphInfo, pos: CGlyphPosition) -> Self {
        Self {
            codepoint: info.codepoint,
            cluster: info.cluster,
            x_advance: pos.x_advance,
            y_advance: pos.y_advance,
            x_offset: pos.x_offset,
            y_offset: pos.y_offset,
            flags: 0,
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

// The types of an outline's points, as Harfbuzz numbers them. They are
// read as numbers: memory that the host wrote is not to be taken for a
// Rust enum, which may only ever hold the values it has.
const MOVE_TO: u32 = 0;
const LINE_TO: u32 = 1;
const QUADRATIC_TO: u32 = 2;
const CUBIC_TO: u32 = 3;

#[repr(C)]
#[derive(Clone, Debug)]
struct CGlyphOutlinePoint {
    x: f32,
    y: f32,
    pointtype: u32,
}

#[repr(C)]
struct CGlyphOutline {
    n_points: usize,
    points: *mut CGlyphOutlinePoint,
    n_contours: usize,
    contours: *mut usize,
}

/// Our default buffer item struct. See also [`Glyph`].
pub type GlyphBuffer = Buffer<Glyph>;

/// A collection of OpenType features passed to the shaper.
#[derive(Debug)]
pub struct Features {
    features: Vec<Feature>,
}

fn u32_to_tag(tag: u32) -> [u8; 4] {
    [
        ((tag >> 24) & 0xFF) as u8,
        ((tag >> 16) & 0xFF) as u8,
        ((tag >> 8) & 0xFF) as u8,
        (tag & 0xFF) as u8,
    ]
}

impl Features {
    /// Construct a `Features` from the raw pointer and count
    /// passed to the `shape` function by the WASM host.
    pub fn from_raw(ptr: u32, count: u32) -> Self {
        let mut c_features = CFFeatures {
            length: 0,
            features: std::ptr::null_mut(),
        };
        if count > 0 {
            unsafe {
                feature_copy_contents(ptr, count, &mut c_features);
            }
        }
        // SAFETY: `length` is 0, as it started, unless Harfbuzz put that
        // many features at `features`, in a block it allocated in this
        // module for this call. Only `c_features` has the pointer: nothing
        // writes the block, and it is freed by `features_free` below,
        // after the last use of the slice.
        let slice = unsafe { host_slice(c_features.features, c_features.length as usize) };
        let features: Vec<Feature> = slice
            .iter()
            .map(|f| Feature {
                tag: u32_to_tag(f.tag),
                value: f.value,
                start: f.start,
                end: f.end,
            })
            .collect();
        unsafe { features_free(&mut c_features) };
        Features { features }
    }

    /// Returns the number of features.
    pub fn len(&self) -> usize {
        self.features.len()
    }

    /// Returns true if there are no features.
    pub fn is_empty(&self) -> bool {
        self.features.is_empty()
    }

    /// Returns a slice of all features.
    pub fn as_slice(&self) -> &[Feature] {
        &self.features
    }

    /// Iterate over the features.
    pub fn iter(&self) -> impl Iterator<Item = &Feature> {
        self.features.iter()
    }
}

/// Write a string to the Harfbuzz debug log.
pub fn debug(s: &str) {
    let c_s = CString::new(s).unwrap();
    unsafe {
        debugprint(c_s.as_ptr() as *const u8);
    };
}
