use crate::{debug, dump_svg};
use kurbo::{BezPath, PathEl, Point, flatten};

use crate::glyph::{GulzarBuffer, GulzarGlyph};

const DOT_AVOIDANCE_DELTA: f32 = 50.0; // How much to move a colliding dot. Affects rendering speed.

// Two glyphs collide when their outlines come within this many font units of
// each other. The outlines are scaled up a little when they are read from the
// font (see get_scaled_outline), which gives them some of this breathing space
// already; this adds the rest, and unlike the scaling it is the same however
// big the glyphs are. Without it a dot can come to rest a hair's breadth from a
// stroke, because the two outlines only just fail to cross.
const MARGIN: f64 = 50.0;

// How far the line segments that stand in for an outline may be from the
// outline itself, in the same units. A fraction of the margin, so that what the
// test measures is the outline and not the approximation to it.
const TOLERANCE: f64 = 5.0;

// How far apart in the buffer two glyphs can be for their answer to be
// remembered: from NEAR glyphs before to NEAR - 1 after. That is as far as the
// dot loops look.
const NEAR: usize = 8;

// What the collider remembers about a pair of glyphs.
const UNKNOWN: u8 = 0;
const APART: u8 = 1;
const COLLIDING: u8 = 2;

#[derive(Debug, Copy, Clone)]
pub enum DotPosition {
    Below,
    Above,
}

// A line segment of an outline, where the glyph was drawn.
#[derive(Debug, Clone, Copy)]
pub struct Segment {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Segment {
    // The same segment, moved.
    pub fn moved(self, dx: f64, dy: f64) -> Self {
        Segment {
            x0: self.x0 + dx,
            y0: self.y0 + dy,
            x1: self.x1 + dx,
            y1: self.y1 + dy,
        }
    }

    // The square of the distance from a point to this segment.
    fn point_distance_sq(&self, px: f64, py: f64) -> f64 {
        let (dx, dy) = (self.x1 - self.x0, self.y1 - self.y0);
        let (mut x, mut y) = (px - self.x0, py - self.y0);
        let length = dx * dx + dy * dy;
        if length > 0.0 {
            let t = ((x * dx + y * dy) / length).clamp(0.0, 1.0);
            x -= t * dx;
            y -= t * dy;
        }
        x * x + y * y
    }

    // Do the two segments cross?
    fn crosses(&self, other: &Segment) -> bool {
        // Which side of the line through (a, b) the point (p) is on.
        fn side(ax: f64, ay: f64, bx: f64, by: f64, px: f64, py: f64) -> f64 {
            (bx - ax) * (py - ay) - (by - ay) * (px - ax)
        }
        let d1 = side(other.x0, other.y0, other.x1, other.y1, self.x0, self.y0);
        let d2 = side(other.x0, other.y0, other.x1, other.y1, self.x1, self.y1);
        let d3 = side(self.x0, self.y0, self.x1, self.y1, other.x0, other.y0);
        let d4 = side(self.x0, self.y0, self.x1, self.y1, other.x1, other.y1);
        ((d1 > 0.0) != (d2 > 0.0)) && ((d3 > 0.0) != (d4 > 0.0))
    }

    // The square of the distance between two segments. The closest two
    // segments come is at an end of one of them, unless they cross.
    pub fn distance_sq(&self, other: &Segment) -> f64 {
        if self.crosses(other) {
            return 0.0;
        }
        let mut least = self.point_distance_sq(other.x0, other.y0);
        least = least.min(self.point_distance_sq(other.x1, other.y1));
        least = least.min(other.point_distance_sq(self.x0, self.y0));
        least.min(other.point_distance_sq(self.x1, self.y1))
    }

    // The square of the distance from the box around this segment to the box
    // around another one; zero if the boxes touch or overlap. Never more than
    // the distance between the segments, so it can be used to throw a pair of
    // segments away before measuring it properly.
    pub fn box_distance_sq(&self, other: &Segment) -> f64 {
        let dx = (self.x0.min(self.x1) - other.x0.max(other.x1))
            .max(other.x0.min(other.x1) - self.x0.max(self.x1))
            .max(0.0);
        let dy = (self.y0.min(self.y1) - other.y0.max(other.y1))
            .max(other.y0.min(other.y1) - self.y0.max(self.y1))
            .max(0.0);
        dx * dx + dy * dy
    }
}

// Is the segment outside the box: are both its ends beyond the same side?
#[inline(always)]
fn beyond(s: &Segment, x0: f64, y0: f64, x1: f64, y1: f64) -> bool {
    (s.x0 < x0 && s.x1 < x0)
        || (s.x0 > x1 && s.x1 > x1)
        || (s.y0 < y0 && s.y1 < y0)
        || (s.y0 > y1 && s.y1 > y1)
}

// An outline, as line segments in design units, with a box around it.
#[derive(Default)]
pub struct Outline {
    pub segments: Vec<Segment>,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

impl Outline {
    // The paths flattened into line segments, no closer to the outline than
    // `tolerance` anywhere.
    pub fn of(paths: &[BezPath], tolerance: f64) -> Self {
        let mut outline = Outline {
            x0: f64::INFINITY,
            y0: f64::INFINITY,
            x1: f64::NEG_INFINITY,
            y1: f64::NEG_INFINITY,
            ..Default::default()
        };
        let mut points = Vec::new();
        for path in paths {
            points.clear();
            flatten(path.iter(), tolerance, |el| {
                if let PathEl::MoveTo(p) | PathEl::LineTo(p) = el {
                    points.push(p);
                }
            });
            // The segments go from each point to the next, and from the last
            // back to the first: outlines are closed.
            for (n, &from) in points.iter().enumerate() {
                let to = points[(n + 1) % points.len()];
                outline.segments.push(Segment {
                    x0: from.x,
                    y0: from.y,
                    x1: to.x,
                    y1: to.y,
                });
                outline.include(from);
                outline.include(to);
            }
        }
        outline
    }

    fn include(&mut self, p: Point) {
        if p.x < self.x0 {
            self.x0 = p.x;
        }
        if p.x > self.x1 {
            self.x1 = p.x;
        }
        if p.y < self.y0 {
            self.y0 = p.y;
        }
        if p.y > self.y1 {
            self.y1 = p.y;
        }
    }

    // The box around the outline where the glyph is.
    fn at(&self, place: (f64, f64)) -> Bounds {
        Bounds {
            x0: self.x0 + place.0,
            y0: self.y0 + place.1,
            x1: self.x1 + place.0,
            y1: self.y1 + place.1,
        }
    }
}

// Where a glyph is drawn: the advances before it, and its offsets. This is
// where positioned_paths() puts it.
fn place_of(glyph: &GulzarGlyph) -> (f64, f64) {
    (
        (glyph.x_total_advance + glyph.x_offset) as f64,
        glyph.y_offset as f64,
    )
}

// The box around a glyph's outline, where the glyph is.
#[derive(Clone, Copy)]
struct Bounds {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

impl Bounds {
    // Are the boxes, or anything within `margin` of them, in the same place?
    fn near(&self, other: &Bounds, margin: f64) -> bool {
        self.x0 <= other.x1 + margin
            && other.x0 <= self.x1 + margin
            && self.y0 <= other.y1 + margin
            && other.y0 <= self.y1 + margin
    }
}

// The collision detector for the glyphs of one buffer. It remembers what it has
// worked out until a glyph moves (tell it with moved()): the outline of each
// glyph it has been asked about, the box around that where the glyph is, and
// whether a glyph collides with each of the glyphs near it. The dot loops ask
// the same questions over and over, and this makes them cheap.
pub struct Collider {
    // Both in buffer units.
    margin: f64,
    tolerance: f64,
    outlines: Vec<Option<Outline>>,
    bounds: Vec<Option<Bounds>>,
    // For each glyph, 2 * NEAR answers: one for each glyph near it.
    answers: Vec<u8>,
}

impl Collider {
    pub fn new(glyphs: &[GulzarGlyph], scale: f32) -> Self {
        let scale = scale as f64;
        Collider {
            margin: MARGIN * scale,
            tolerance: TOLERANCE * scale,
            outlines: glyphs.iter().map(|_| None).collect(),
            bounds: glyphs.iter().map(|_| None).collect(),
            answers: vec![UNKNOWN; glyphs.len() * 2 * NEAR],
        }
    }

    // Glyph number `ix` of the buffer has moved.
    pub fn moved(&mut self, ix: usize) {
        // Its box is worked out again when it is next wanted...
        self.bounds[ix] = None;
        // ...and so are the answers about it and the glyphs near it.
        self.answers[ix * 2 * NEAR..(ix + 1) * 2 * NEAR].fill(UNKNOWN);
        let first = ix.saturating_sub(NEAR - 1);
        let end = (ix + NEAR + 1).min(self.bounds.len());
        for other in first..end {
            self.answers[other * 2 * NEAR + (ix + NEAR - other)] = UNKNOWN;
        }
    }

    // Do glyphs number `i` and `j` of the buffer collide?
    pub fn collides(&mut self, glyphs: &[GulzarGlyph], i: usize, j: usize) -> bool {
        // Nearly every question ends here: two glyphs whose outlines are too
        // far apart to matter.
        let (mine, theirs) = (self.bounds(glyphs, i), self.bounds(glyphs, j));
        if !mine.near(&theirs, self.margin) {
            return false;
        }
        // A glyph's answer about a glyph near it is kept until one of the two
        // moves.
        let near = (j + NEAR).wrapping_sub(i);
        if near >= 2 * NEAR {
            return self.meet(glyphs, i, j);
        }
        let answer = i * 2 * NEAR + near;
        if self.answers[answer] == UNKNOWN {
            self.answers[answer] = if self.meet(glyphs, i, j) {
                COLLIDING
            } else {
                APART
            };
        }
        self.answers[answer] == COLLIDING
    }

    // The outline of glyph number `ix`, worked out the first time it is asked
    // for.
    fn outline(&mut self, glyphs: &[GulzarGlyph], ix: usize) -> &Outline {
        let tolerance = self.tolerance;
        self.outlines[ix].get_or_insert_with(|| Outline::of(&glyphs[ix].paths, tolerance))
    }

    // The box around glyph number `ix`'s outline, where the glyph is.
    fn bounds(&mut self, glyphs: &[GulzarGlyph], ix: usize) -> Bounds {
        if let Some(bounds) = self.bounds[ix] {
            return bounds;
        }
        let place = place_of(&glyphs[ix]);
        let bounds = self.outline(glyphs, ix).at(place);
        self.bounds[ix] = Some(bounds);
        bounds
    }

    // Do the outlines of glyphs number `i` and `j` come within the margin of
    // each other?
    fn meet(&mut self, glyphs: &[GulzarGlyph], i: usize, j: usize) -> bool {
        let margin = self.margin;
        // Where the two glyphs are, and the difference between those places.
        let (mx, my) = place_of(&glyphs[i]);
        let (tx, ty) = place_of(&glyphs[j]);
        let (dx, dy) = (tx - mx, ty - my);
        self.outline(glyphs, i);
        self.outline(glyphs, j);
        let Some(mine) = self.outlines[i].as_ref() else {
            return false;
        };
        let Some(theirs) = self.outlines[j].as_ref() else {
            return false;
        };
        // Everything is measured in the frame of the first glyph. Only the
        // segments of each outline that come near the other one need to be
        // measured against each other.
        let (tx0, ty0) = (theirs.x0 + dx - margin, theirs.y0 + dy - margin);
        let (tx1, ty1) = (theirs.x1 + dx + margin, theirs.y1 + dy + margin);
        let (mx0, my0) = (mine.x0 - margin, mine.y0 - margin);
        let (mx1, my1) = (mine.x1 + margin, mine.y1 + margin);
        let limit = margin * margin;
        for a in &mine.segments {
            if beyond(a, tx0, ty0, tx1, ty1) {
                continue;
            }
            for b in &theirs.segments {
                let b = b.moved(dx, dy);
                if beyond(&b, mx0, my0, mx1, my1) {
                    continue;
                }
                if a.distance_sq(&b) <= limit {
                    return true;
                }
            }
        }
        false
    }
}
pub fn avoid_dots(
    buffer: &mut GulzarBuffer,
    collider: &mut Collider,
    scale_factor: f32,
    which: DotPosition,
) {
    let buffer_len = buffer.len();
    let (dotfilter, adjustment): (fn(&GulzarGlyph) -> bool, i32) = match which {
        DotPosition::Below => (GulzarGlyph::is_dot_below, -1),
        DotPosition::Above => (GulzarGlyph::is_dot_above, 1),
    };
    // Each time a dot moves we look again, but not at the whole buffer: the
    // dots from `checked` on were clear the last time, and moving a dot can
    // only have changed the answers about the dots near it.
    let mut checked = buffer_len;
    loop {
        let mut to_move: Option<usize> = None;
        // Walk backwards along the buffer, finding dots in the appropriate place
        for i in (0..checked).rev() {
            let Some(this) = buffer.get(i) else { continue };
            if !dotfilter(this) {
                continue;
            }
            // Look at quite a wide context on both sides to see
            // if there are collisions.
            for j in ((i as i32 - NEAR as i32).max(0) as usize)..(i + NEAR).min(buffer_len) {
                // Obviously it's going to collide with itself, so ignore that...
                if i == j {
                    continue;
                }
                let Some(that) = buffer.get(j) else { continue };
                // If this dot doesn't collide with something, we're fine.
                if !collider.collides(buffer.glyphs(), i, j) {
                    continue;
                }
                // If this dot collided with an later dot, move *that* one
                // instead.
                to_move = Some(if dotfilter(that) && j < i { j } else { i });
                break;
            }
            // If we find a dot to move, let's go deal with that now.
            if to_move.is_some() {
                break;
            }
        }
        // If there are no dots left which collided, we're done.
        let Some(to_move) = to_move else {
            break;
        };
        let step = (DOT_AVOIDANCE_DELTA * scale_factor) as i32;
        if let Some(glyph) = buffer.get_mut(to_move) {
            glyph.y_offset += adjustment * step;
        }
        collider.moved(to_move);
        // A dot looks NEAR glyphs back, so the dots which could now collide
        // with the one we moved are the NEAR after it at most.
        checked = (to_move + NEAR + 1).min(buffer_len);
        debug!(&format!("\nMoved dot at index {}\n", to_move));
        dump_svg!(buffer, &[to_move]);
    }
}
