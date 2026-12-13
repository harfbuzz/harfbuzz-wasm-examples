#![allow(dead_code)]

use kurbo::BezPath;

use crate::{
    OUTLINE_SCALE,
    collision::{Outline, Segment},
    dist::TOLERANCE,
};

// Two y values closer than this are treated as the same breakpoint.
const EPSILON: f64 = 1e-9;

// How far the simplified profile may be from the exact silhouette, in design
// units. The Python prototype showed 1.5 keeps the kern within ~1.6 units on
// valid pairs while cutting the vertex count by roughly 3x.
const SIMPLIFY_TOLERANCE: f64 = 1.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

// The edge of a glyph (or a group of glyphs) that faces the other side of a
// kern pair, as a polyline in (x, y).
//
// For a right-facing edge this is `max x at each y`; for a left-facing edge it
// is `min x at each y`. These are the only points that can be the closest pair
// when two shapes are separated horizontally, which is what makes them a much
// smaller input to the distance loop than the whole outline.
#[derive(Debug, Clone, Default)]
pub struct Profile {
    pub segments: Vec<Segment>,
}

impl Profile {
    pub fn right_of(paths: &[BezPath]) -> Option<Self> {
        Self::from_paths(paths, Side::Right)
    }

    pub fn left_of(paths: &[BezPath]) -> Option<Self> {
        Self::from_paths(paths, Side::Left)
    }

    fn from_paths(paths: &[BezPath], side: Side) -> Option<Self> {
        let outline = Outline::of(paths, TOLERANCE);
        Self::envelope(&outline.segments, side)
    }

    // The envelope of a set of segments: the rightmost (or leftmost) x at every
    // y, simplified to a polyline.
    pub fn envelope(segments: &[Segment], side: Side) -> Option<Self> {
        if segments.is_empty() {
            return None;
        }

        // The envelope can only change slope at a segment endpoint or where
        // two segments cross.
        let mut ys = Vec::with_capacity(segments.len() * 2);
        for segment in segments {
            ys.push(segment.y0);
            ys.push(segment.y1);
        }
        for (i, a) in segments.iter().enumerate() {
            for b in &segments[i + 1..] {
                if let Some(y) = crossing_y(a, b) {
                    ys.push(y);
                }
            }
        }
        ys.sort_by(|a, b| a.total_cmp(b));
        ys.dedup_by(|a, b| (*a - *b).abs() < EPSILON);
        if ys.len() < 2 {
            return None;
        }

        // Walk the y intervals, collecting the envelope points. A gap (an
        // interval with no ink) ends the current piece; a glyph with detached
        // dots therefore gives more than one piece.
        let mut pieces: Vec<Vec<(f64, f64)>> = Vec::new();
        let mut current: Vec<(f64, f64)> = Vec::new();
        for window in ys.windows(2) {
            let (a, b) = (window[0], window[1]);
            if b - a <= EPSILON {
                continue;
            }
            let mid = 0.5 * (a + b);
            if best_x_at_interior(segments, mid, side).is_none() {
                if current.len() >= 2 {
                    pieces.push(std::mem::take(&mut current));
                } else {
                    current.clear();
                }
                continue;
            }
            let Some(xa) = best_x_at(segments, a, side) else {
                continue;
            };
            let Some(xb) = best_x_at(segments, b, side) else {
                continue;
            };
            push_point(&mut current, a, xa, side);
            push_point(&mut current, b, xb, side);
        }
        if current.len() >= 2 {
            pieces.push(current);
        }

        let mut out = Vec::new();
        for piece in pieces {
            let simplified = simplify(&piece, SIMPLIFY_TOLERANCE);
            for pair in simplified.windows(2) {
                let (y0, x0) = pair[0];
                let (y1, x1) = pair[1];
                if (x0 - x1).abs() < EPSILON && (y0 - y1).abs() < EPSILON {
                    continue;
                }
                out.push(Segment { x0, y0, x1, y1 });
            }
        }
        (!out.is_empty()).then_some(Profile { segments: out })
    }

    pub fn translated(&self, dx: f64, dy: f64) -> Self {
        Profile {
            segments: self.segments.iter().map(|s| s.moved(dx, dy)).collect(),
        }
    }

    // The envelope of several profiles: used to turn the current glyph and its
    // left-hand context into one right-facing profile.
    pub fn combined(profiles: &[&Profile], side: Side) -> Option<Self> {
        let mut segments = Vec::new();
        for profile in profiles {
            segments.extend_from_slice(&profile.segments);
        }
        Self::envelope(&segments, side)
    }

    // Build a profile from stored points, applying the same breathing-space
    // scale that get_scaled_outline applies to the paths.
    fn from_points(points: &[(f64, f64)], centre_x: f64, centre_y: f64) -> Self {
        let mut segments = Vec::with_capacity(points.len().saturating_sub(1));
        for pair in points.windows(2) {
            let (x0, y0) = pair[0];
            let (x1, y1) = pair[1];
            segments.push(Segment {
                x0: centre_x + (x0 - centre_x) * OUTLINE_SCALE,
                y0: centre_y + (y0 - centre_y) * OUTLINE_SCALE,
                x1: centre_x + (x1 - centre_x) * OUTLINE_SCALE,
                y1: centre_y + (y1 - centre_y) * OUTLINE_SCALE,
            });
        }
        Profile { segments }
    }
}

#[derive(Debug, Clone, Default)]
pub struct GlyphProfiles {
    pub left: Profile,
    pub right: Profile,
}

// The PRFL table: default-instance left/right edge profiles, already scaled by
// OUTLINE_SCALE and in glyph-local coordinates.
//
// Glyph IDs are dense and small, so a vector indexed by glyph ID avoids a
// hash per lookup. That matters in the WASM guest, where every pair does
// several lookups.
#[derive(Debug, Clone, Default)]
pub struct ProfileTable {
    glyphs: Vec<Option<GlyphProfiles>>,
}

impl ProfileTable {
    pub fn get(&self, glyph_id: u32) -> Option<&GlyphProfiles> {
        self.glyphs.get(glyph_id as usize)?.as_ref()
    }

    pub fn parse_binary(data: &[u8]) -> Self {
        let mut table = ProfileTable::default();
        if data.len() < 6 || !data.starts_with(b"PRD1") {
            return table;
        }
        let count = u16::from_le_bytes([data[4], data[5]]);
        let mut offset = 6;
        for _ in 0..count {
            let Some(glyph_id) = read_u16(data, &mut offset) else {
                break;
            };
            let Some(left_count) = read_u16(data, &mut offset) else {
                break;
            };
            let Some(right_count) = read_u16(data, &mut offset) else {
                break;
            };
            let Some(centre_x) = read_i16(data, &mut offset) else {
                break;
            };
            let Some(centre_y) = read_i16(data, &mut offset) else {
                break;
            };
            let Some(left) = read_profile(data, &mut offset, left_count, centre_x, centre_y) else {
                break;
            };
            let Some(right) = read_profile(data, &mut offset, right_count, centre_x, centre_y)
            else {
                break;
            };
            let index = glyph_id as usize;
            if table.glyphs.len() <= index {
                table.glyphs.resize_with(index + 1, || None);
            }
            table.glyphs[index] = Some(GlyphProfiles { left, right });
        }
        table
    }
}

fn read_u16(data: &[u8], offset: &mut usize) -> Option<u16> {
    let start = *offset;
    let end = start.checked_add(2)?;
    let bytes = data.get(start..end)?;
    *offset = end;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_i16(data: &[u8], offset: &mut usize) -> Option<i16> {
    read_u16(data, offset).map(|value| value as i16)
}

fn read_profile(
    data: &[u8],
    offset: &mut usize,
    count: u16,
    centre_x: i16,
    centre_y: i16,
) -> Option<Profile> {
    let mut points = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let x = read_i16(data, offset)?;
        let y = read_i16(data, offset)?;
        points.push((x as f64, y as f64));
    }
    Some(Profile::from_points(
        &points,
        centre_x as f64,
        centre_y as f64,
    ))
}

fn min_max(a: f64, b: f64) -> (f64, f64) {
    if a <= b { (a, b) } else { (b, a) }
}

fn is_horizontal(segment: &Segment) -> bool {
    (segment.y1 - segment.y0).abs() < EPSILON
}

// Where two non-horizontal segments cross in y, if they do.
fn crossing_y(a: &Segment, b: &Segment) -> Option<f64> {
    if is_horizontal(a) || is_horizontal(b) {
        return None;
    }
    let a_slope = (a.x1 - a.x0) / (a.y1 - a.y0);
    let b_slope = (b.x1 - b.x0) / (b.y1 - b.y0);
    let denominator = a_slope - b_slope;
    if denominator.abs() < EPSILON {
        return None;
    }
    let a_intercept = a.x0 - a_slope * a.y0;
    let b_intercept = b.x0 - b_slope * b.y0;
    let y = (b_intercept - a_intercept) / denominator;
    let (a_lo, a_hi) = min_max(a.y0, a.y1);
    let (b_lo, b_hi) = min_max(b.y0, b.y1);
    (y >= a_lo - EPSILON && y <= a_hi + EPSILON && y >= b_lo - EPSILON && y <= b_hi + EPSILON)
        .then_some(y)
}

// The x of a non-horizontal segment at a y strictly inside its range. A
// horizontal segment only exists at a single y, so it is handled separately in
// best_x_at.
fn x_at_interior(segment: &Segment, y: f64) -> Option<f64> {
    if is_horizontal(segment) {
        return None;
    }
    let (lo, hi) = min_max(segment.y0, segment.y1);
    if y < lo - EPSILON || y > hi + EPSILON {
        return None;
    }
    Some(segment.x0 + (y - segment.y0) * (segment.x1 - segment.x0) / (segment.y1 - segment.y0))
}

fn best_x_at_interior(segments: &[Segment], y: f64, side: Side) -> Option<f64> {
    let mut best: Option<f64> = None;
    for segment in segments {
        let Some(x) = x_at_interior(segment, y) else {
            continue;
        };
        best = Some(match (best, side) {
            (None, _) => x,
            (Some(current), Side::Right) => current.max(x),
            (Some(current), Side::Left) => current.min(x),
        });
    }
    best
}

// The envelope value exactly at a breakpoint. Horizontal segments contribute
// their furthest end at that y.
fn best_x_at(segments: &[Segment], y: f64, side: Side) -> Option<f64> {
    let mut best: Option<f64> = None;
    for segment in segments {
        let candidate = if is_horizontal(segment) {
            (y - segment.y0).abs().lt(&EPSILON).then(|| match side {
                Side::Right => segment.x0.max(segment.x1),
                Side::Left => segment.x0.min(segment.x1),
            })
        } else {
            x_at_interior(segment, y)
        };
        let Some(x) = candidate else {
            continue;
        };
        best = Some(match (best, side) {
            (None, _) => x,
            (Some(current), Side::Right) => current.max(x),
            (Some(current), Side::Left) => current.min(x),
        });
    }
    best
}

fn push_point(points: &mut Vec<(f64, f64)>, y: f64, x: f64, side: Side) {
    if let Some(last) = points.last_mut()
        && (last.0 - y).abs() < EPSILON
    {
        match side {
            Side::Right if x > last.1 => last.1 = x,
            Side::Left if x < last.1 => last.1 = x,
            _ => {}
        }
        return;
    }
    points.push((y, x));
}

// Ramer-Douglas-Peucker. Points are (y, x), but distances are measured in
// (x, y) because that is the space the kern distance uses.
fn simplify(points: &[(f64, f64)], tolerance: f64) -> Vec<(f64, f64)> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        let (mut index, mut max_distance) = (start, 0.0);
        for i in start + 1..end {
            let distance = point_line_distance(points[i], points[start], points[end]);
            if distance > max_distance {
                max_distance = distance;
                index = i;
            }
        }
        if max_distance > tolerance {
            keep[index] = true;
            stack.push((start, index));
            stack.push((index, end));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(point, keep)| keep.then_some(*point))
        .collect()
}

fn point_line_distance(point: (f64, f64), start: (f64, f64), end: (f64, f64)) -> f64 {
    let (py, px) = point;
    let (ay, ax) = start;
    let (by, bx) = end;
    let (dx, dy) = (bx - ax, by - ay);
    let length_sq = dx * dx + dy * dy;
    if length_sq < EPSILON {
        let (ex, ey) = (px - ax, py - ay);
        return (ex * ex + ey * ey).sqrt();
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / length_sq).clamp(0.0, 1.0);
    let (cx, cy) = (ax + t * dx, ay + t * dy);
    let (ex, ey) = (px - cx, py - cy);
    (ex * ex + ey * ey).sqrt()
}
