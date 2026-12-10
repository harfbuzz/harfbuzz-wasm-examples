use harfbuzz_wasm::Font;
use read_fonts::types::GlyphId;

use crate::{AnchorTable, Category, glyph::GulzarBuffer};

// Performs rising cursive attachment, which is cursive attachment with the
// "right-to-left" lookup flag in OpenType: the last glyph of the word stays
// on the baseline and the glyphs before it rise, each one's "exit" anchor
// sitting on the "entry" anchor of the glyph which follows it.
//
// The buffer is in visual order (fina, medi, init, ...), so the glyph which
// follows a glyph in the word is its neighbour to the left. Marks (dots and
// the like) are skipped over: they don't break the joining chain.
pub fn perform_cursive_attachment(buffer: &mut GulzarBuffer, font: &Font, anchors: &AnchorTable) {
    let upem = font.get_face().get_upem() as f32;
    let (x_scale, y_scale) = font.get_scale();
    let scale_x = x_scale as f32 / upem;
    let scale_y = y_scale as f32 / upem;

    // We don't use a joblist here because we need to do cumulative application
    // as we go along, not once at the end.

    for i in 1..buffer.len() {
        let Some(child) = &buffer.get(i) else {
            continue;
        };
        // Only cursive glyphs join, and we need an exit anchor to know
        // where this glyph's join is.
        if !child.is_cursive_arabic() {
            continue;
        }
        let child_id = GlyphId::from(child.codepoint);
        let Some((exit_x, exit_y)) = anchors.exit(child, child_id) else {
            continue;
        };
        // The glyph it joins to is the nearest cursive glyph to its left.
        // Only marks may be stepped over: they share their base's cluster.
        // Anything else, a space say, breaks the joining chain.
        let Some(cluster) = buffer.get(i).map(|g| g.cluster) else {
            continue;
        };
        let mut parent_ix = None;
        for ix in (0..i).rev() {
            let Some(glyph) = buffer.get(ix) else {
                continue;
            };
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
        let parent_id = buffer.get(parent_ix).map(|g| GlyphId::from(g.codepoint));
        let Some(entry_data) =
            parent_id.and_then(|pid| buffer.get(parent_ix).and_then(|g| anchors.entry(g, pid)))
        else {
            continue;
        };
        let (entry_x, entry_y) = entry_data;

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

// Performs mark attachment: both the mark-to-base kind, where a mark sits on
// a base glyph, and the mark-to-mark kind, where a mark sits on another
// mark. It is the same operation in both cases; only the glyph which offers
// the anchor differs.
//
// The font gives bases an anchor such as "top" and marks the matching anchor
// "_top", so putting those two points on top of each other attaches the
// mark. A mark which has unhung anchors of its own, such as "Anchor31", can
// in turn carry other marks, which is how a fatha stacks on a shadda.
//
// Marks come before the glyph they decorate in the visual buffer, so a
// mark's host is at a higher index: first the other marks of its cluster,
// then the base they all belong to. Working back from the end of the buffer
// means every host has been placed before the marks which sit on it, so
// chains of marks stack up correctly.
pub fn perform_mark_attachment(buffer: &mut GulzarBuffer, anchors: &AnchorTable) {
    for ix in (0..buffer.len()).rev() {
        let Some(mark) = buffer.get(ix) else {
            continue;
        };
        if mark.category != Category::Mark {
            continue;
        }
        let mark_id = GlyphId::from(mark.codepoint);
        // Look forwards for the nearest glyph with an anchor for one of this
        // mark's anchors.
        let mut host = None;
        for host_ix in ix + 1..buffer.len() {
            let Some(glyph) = buffer.get(host_ix) else {
                break;
            };
            // Stay within the mark's cluster: past it are other glyphs.
            if glyph.cluster != mark.cluster {
                break;
            }
            let host_id = GlyphId::from(glyph.codepoint);
            if let Some(name) = anchors.shared_anchor(glyph, host_id, mark, mark_id) {
                host = Some((host_ix, name));
                break;
            }
            // After the marks comes the base they belong to. If it can't
            // take the mark, nothing can.
            if glyph.category != Category::Mark {
                break;
            }
        }
        if let Some((host_ix, name)) = host {
            attach_mark(buffer, anchors, ix, host_ix, &name);
        }
    }
}

// Places the mark at `mark_ix` so that its `_name` anchor sits on the `name`
// anchor of the glyph at `host_ix`.
fn attach_mark(
    buffer: &mut GulzarBuffer,
    anchors: &AnchorTable,
    mark_ix: usize,
    host_ix: usize,
    name: &str,
) {
    let mark_name = format!("_{name}");
    let (Some(host), Some(mark)) = (buffer.get(host_ix), buffer.get(mark_ix)) else {
        return;
    };
    let host_id = GlyphId::from(host.codepoint);
    let mark_id = GlyphId::from(mark.codepoint);
    let (Some((host_x, host_y)), Some((mark_x, mark_y))) = (
        anchors.anchor_by_id(host_id, name),
        anchors.anchor_by_id(mark_id, &mark_name),
    ) else {
        return;
    };
    // Where the host has been positioned, including any cursive rise.
    let host_origin_x = host.x_total_advance + host.x_offset;
    let host_origin_y = host.y_offset;
    // Move the mark by the distance between the two anchors. The mark may
    // already have an offset from Harfbuzz, but ours replaces it.
    let dx = buffer.to_scaled_units(host_x - mark_x);
    let dy = buffer.to_scaled_units(host_y - mark_y);
    let Some(mark) = buffer.get_mut(mark_ix) else {
        return;
    };
    mark.x_offset = host_origin_x + dx - mark.x_total_advance;
    mark.y_offset = host_origin_y + dy;
}
