use kurbo::BezPath;

use crate::collision::{Outline, Segment};

// This is a Rust port of the Nastaliq kerning algorithm
// detailed at https://simoncozens.github.io/nastaliq-autokerning/
// Given two sets of paths, one for the left hand side and one for the right
// hand side, work out how many units to kern so that these paths are
// `target_distance` units apart.

// How far the line segments that stand in for an outline may be from the
// outline itself. Small next to the distance we are aiming for, and next to the
// breathing space the outlines already have from being scaled up when they are
// read from the font.
pub(crate) const TOLERANCE: f64 = 5.0;

pub fn determine_kern(
    left_paths: &[BezPath],
    right_paths: &[BezPath],
    target_distance: f32,
    _max_tuck: f32,
    scale_factor: f32,
) -> f32 {
    // Flatten the outlines once, then slide the right hand side across by
    // moving its segments: the distance has to be measured again after every
    // move, but the curves do not have to be sampled again.
    let left = Outline::of(left_paths, TOLERANCE);
    let right = Outline::of(right_paths, TOLERANCE);
    determine_kern_segments(
        &left.segments,
        &right.segments,
        target_distance,
        scale_factor,
    )
}

// The iteration is independent of where the segments came from, so the
// existing path implementation and the precomputed-profile implementation
// can share it.
pub(crate) fn determine_kern_segments(
    left: &[Segment],
    right: &[Segment],
    target_distance: f32,
    scale_factor: f32,
) -> f32 {
    let mut right = right.to_vec();
    let minimum_possible = -1000.0 * scale_factor;
    let target = target_distance as f64;
    let mut kern = 0.0;
    // This should probably be an Option<f32>: None or something
    // but like I said, hurry.`
    let mut min_distance = -9999.0;

    // Move them around up to ten times to get them within a target distance.
    let mut iterations = 0;
    while iterations < 10 && (target - min_distance).abs() > 10.0 {
        // Work out how far they are away at closest point, work out the
        // kern, move the right hand paths and iterate.
        let Some(md) = least_distance_segments(left, &right) else {
            return minimum_possible;
        };
        min_distance = md;
        let this_kern = target - min_distance;
        kern += this_kern;
        if kern < minimum_possible as f64 {
            return minimum_possible;
        }
        for segment in right.iter_mut() {
            *segment = segment.moved(this_kern, 0.0);
        }
        iterations += 1;
    }
    kern as f32
}

// The same iteration, but against a group of left profiles at once. The left
// unit is the union of several glyphs, so its distance to the right glyph is
// the minimum of the distances to each component. Doing that inside the
// iteration keeps one right-hand buffer and one loop instead of one of each
// per component. Kept for the benchmark: running the components separately
// and taking the largest kern is faster.
#[cfg(test)]
pub(crate) fn determine_kern_segments_multi(
    lefts: &[&[Segment]],
    right: &[Segment],
    target_distance: f32,
    scale_factor: f32,
) -> f32 {
    let mut right = right.to_vec();
    let minimum_possible = -1000.0 * scale_factor;
    let target = target_distance as f64;
    let mut kern = 0.0;
    let mut min_distance = -9999.0;

    let mut iterations = 0;
    while iterations < 10 && (target - min_distance).abs() > 10.0 {
        let Some(md) = lefts
            .iter()
            .filter_map(|left| least_distance_segments(left, &right))
            .reduce(f64::min)
        else {
            return minimum_possible;
        };
        min_distance = md;
        let this_kern = target - min_distance;
        kern += this_kern;
        if kern < minimum_possible as f64 {
            return minimum_possible;
        }
        for segment in right.iter_mut() {
            *segment = segment.moved(this_kern, 0.0);
        }
        iterations += 1;
    }
    kern as f32
}

// How far apart two outlines come at their closest point, in design units.
//
// Every pair of segments is considered, but a pair is only measured properly
// once its boxes are closer to each other than the closest pair found so far:
// we are after the minimum, so a pair with boxes further apart than that cannot
// win. That is what makes this affordable. It also makes it accurate: an
// earlier version compared three points on every segment with three points on
// every other segment, which is slow, and which overstates the distance by up
// to half a segment whenever the closest approach falls between those points -
// so the kerns it worked out were too small and shapes still bumped into each
// other.
fn least_distance_segments(left: &[Segment], right: &[Segment]) -> Option<f64> {
    let mut best = f64::INFINITY;
    for a in left {
        for b in right {
            if a.box_distance_sq(b) >= best {
                continue;
            }
            let distance_sq = a.distance_sq(b);
            if distance_sq < best {
                best = distance_sq;
            }
        }
    }
    best.is_finite().then(|| best.sqrt())
}

// pub fn path_distance(left_paths: &[BezPath], right_paths: &[BezPath]) -> Option<f32> {
//     let left = Outline::of(left_paths, TOLERANCE);
//     let right = Outline::of(right_paths, TOLERANCE);
//     least_distance(&left, &right).map(|d| d as f32)
// }
