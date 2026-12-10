use kurbo::{BezPath, Rect, Shape};

use crate::{
    OUTLINE_SCALE, debug,
    glyph::{GulzarBuffer, GulzarGlyph, Job},
};

// The box around some paths, if there are any.
fn bounds_of(paths: &[BezPath]) -> Option<Rect> {
    paths
        .iter()
        .map(|path| path.bounding_box())
        .reduce(|a, b| a.union(b))
}

// What a glyph puts into its word's image, where the glyph is, in buffer units.
//
// A Nastaliq tail is drawn longer than the glyph's advance on purpose, so that
// it can reach over the word beside it: that is what the large negative right
// side bearing in the font is for. The part past the advance is overshoot and
// is not part of the word's image. That is what lets the letters of the next
// word come up under a tail. For most glyphs there is no overshoot at all.
fn image_span(glyph: &GulzarGlyph) -> Option<(f64, f64)> {
    // The outlines were scaled up for the collision tests: take that back out,
    // so that what is measured is the ink as it is drawn.
    let bounds = bounds_of(&glyph.paths)?;
    let half_width = bounds.width() / 2.0 / OUTLINE_SCALE;
    let origin = (glyph.x_total_advance + glyph.x_offset) as f64;
    let left = origin + bounds.center().x - half_width;
    let right = origin + bounds.center().x + half_width;
    // A mark has no advance to clip against, so its window is empty and it says
    // nothing about where the word ends. The dots under a first letter can hang
    // out past the end of the word, but they are small and low, and the space
    // on the far side of them belongs to the next word.
    if glyph.x_advance == 0 {
        return None;
    }
    let advance_end = origin + glyph.x_advance as f64;
    // A glyph standing under a bari ye tail has had its advance padded so that
    // it reaches past the end of the tail (that is how ابے keeps its alif out
    // of the tail). The tail is overshoot and is left out of the image, so the
    // padding is all the image has to say how far the word really reaches: it
    // has to be measured in full, even where the glyph's own ink stops short of
    // it, or the tail will be squeezed onto the next word's ink.
    if glyph.advance_padded {
        return (left < advance_end).then_some((left, advance_end));
    }
    // What comes before the origin is only ever a few tens of units - the
    // beginning of a curve which then goes leftwards - so it is measured as
    // well: it is ink lying in the space, and leaving it out would make the
    // space beside it short. Only the part past the advance is overshoot.
    let right = right.min(advance_end);
    (left < right).then_some((left, right))
}

// The edges of a word's image: how far left and right it reaches.
fn word_edges(buffer: &GulzarBuffer, from: usize, to: usize) -> Option<(f64, f64)> {
    let mut left = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    for ix in from..to {
        let Some((their_left, their_right)) = buffer.get(ix).and_then(image_span) else {
            continue;
        };
        left = left.min(their_left);
        right = right.max(their_right);
    }
    (left < right).then_some((left, right))
}

// Makes the gap between each pair of words as wide as the space between them.
//
// Words are placed by their advances, which say nothing about how far their ink
// reaches: in Nastaliq a word may begin well to the left of its origin and end
// well to the right of it. So the spaces between words come out uneven, some
// tight and some loose. Here each space is given an advance which puts exactly
// its own width between the image of the word on its left and the image of the
// word on its right.
pub fn equalize_word_spacing(buffer: &mut GulzarBuffer) {
    // The words: the runs of glyphs between spaces.
    let mut words: Vec<(usize, usize)> = Vec::new();
    let mut word_start: Option<usize> = None;
    for ix in 0..buffer.len() {
        let space = buffer.get(ix).is_some_and(|glyph| glyph.is_space());
        match (space, word_start) {
            (false, None) => word_start = Some(ix),
            (true, Some(from)) => {
                words.push((from, ix));
                word_start = None;
            }
            _ => {}
        }
    }
    if let Some(from) = word_start {
        words.push((from, buffer.len()));
    }

    let mut jobs = buffer.create_joblist();
    for pair in words.windows(2) {
        let ((left_from, left_to), (right_from, right_to)) = (pair[0], pair[1]);
        // The two words must have a space, and only a space, between them.
        if right_from != left_to + 1 {
            continue;
        }
        let Some(space) = buffer.get(left_to) else {
            continue;
        };
        // The space's own width is the gap the words should have.
        let width = space.x_advance as f64;
        let Some((_, left_edge)) = word_edges(buffer, left_from, left_to) else {
            continue;
        };
        let Some((right_edge, _)) = word_edges(buffer, right_from, right_to) else {
            continue;
        };
        let gap = right_edge - left_edge;
        let delta = (width - gap).round() as i32;
        debug!(&format!(
            "words {} apart ({} to {}), for a space {} wide: advance {} -> {}",
            gap.round(),
            left_edge.round(),
            right_edge.round(),
            width,
            width as i32,
            width as i32 + delta
        ));
        // Moving the space's advance moves the word on its right and nothing
        // else, so every pair can be worked out from the same layout.
        jobs[left_to].push(Job::AdjustAdvance(delta));
    }
    buffer.process_joblist(jobs);
}
