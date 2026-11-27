const BARI_YE_DOT_POSITION: i32 = -150;
const MIN_ALEF_TUCK: i32 = 50; // If an alif is this close to the end of a bari ye, tuck it inside

use crate::{
    collision::Collider,
    glyph::{GulzarBuffer, Job},
};
use harfbuzz_wasm::{Font, debug};

pub fn mark_bari_ye(buffer: &mut GulzarBuffer, font: &Font) {
    let mut bari_ye_counter: Option<i32> = None;
    // In this section we just mark all the glyphs which fall
    // above the tail of the bari ye.
    let mut job_list = buffer.create_joblist();
    for (ix, item) in buffer.iter().enumerate() {
        if item.is_bari_ye() {
            // OK, we saw a bari ye. Let's first see how long the
            // tail was in units. We're going to then count off
            // each glyph's advance width so we know whether
            // of units we have left within the span of this glyph.
            let bari_ye_tail: i32 = font.get_glyph_extents(item.codepoint).width - item.x_advance;
            debug(&format!(
                "Bari-ye tail for {:} is {:} (width={}, advance={})",
                item.name,
                bari_ye_tail,
                font.get_glyph_extents(item.codepoint).width,
                item.x_advance
            ));
            bari_ye_counter = Some(bari_ye_tail);
            // and now we start marking glyphs as being above the
            // bari ye.
            job_list[ix].push(Job::MarkInBariYe);
        } else if let Some(mut remainder) = bari_ye_counter {
            // Init glyphs stop the sequence, but if we have an
            // init glyph and we are still within the bari ye tail
            // (something like بے) we need to add some padding to
            // the init glyph so that we clear the tail. (Otherwise
            // in ابے the alif clashes with the bari ye.)
            if item.is_init() && remainder > 0 {
                // Tuck in an alef at this point.
                if let Some((next_base_pos, g)) = buffer.next_base(ix)
                    && g.name == "alef-ar.isol"
                    // and also check the alef fits
                    && (remainder - g.x_advance) > buffer.to_scaled_units(MIN_ALEF_TUCK)
                {
                    debug("It has an alef before it");
                    // Raise and move the alef slightly
                    job_list[ix].push(Job::SetAdvance(
                        remainder - buffer.to_scaled_units(MIN_ALEF_TUCK) * 4,
                    ));
                    job_list[next_base_pos].push(Job::AdjustYOffset(buffer.to_scaled_units(40)));
                } else {
                    debug(&format!(
                        "Setting {:} advance to {} to fill bari-ye tail",
                        item.name, remainder,
                    ));
                    job_list[ix].push(Job::SetAdvance(remainder));
                    remainder = 0;
                }
            } else {
                // We're still in the sequence, so we work out
                // how many we have left.
                debug(&format!(
                    "Subtracting {:} from remainder for {:}",
                    item.x_advance, item.name
                ));
                remainder -= item.x_advance;
            }
            // Are we still going, or are we out from the bari ye?
            if remainder > 0 {
                bari_ye_counter = Some(remainder);
                job_list[ix].push(Job::MarkInBariYe);
            } else {
                bari_ye_counter = None;
            }
        }
    }
    buffer.process_joblist(job_list);
}

pub fn shift_bariye_dots(buffer: &mut GulzarBuffer, font: &Font, collider: &mut Collider) {
    // Drop dots within bari ye.
    let mut last_bari_ye_ix = 0;
    let dot_position = buffer.to_scaled_units(BARI_YE_DOT_POSITION);
    let mut bari_ye_dots = vec![];
    for (ix, item) in buffer.iter().enumerate() {
        // If it's a bari ye, remember where it was.
        if item.is_bari_ye() {
            last_bari_ye_ix = ix;
        } else if item.in_bari_ye  // it's in the bari ye (we computed this earlier)
            && item.is_dot_below() // and it's a dot which collides
            && collider.collides(buffer.glyphs(), ix, last_bari_ye_ix)
        {
            bari_ye_dots.push(ix); // keep a note of it.
        }
    }
    if bari_ye_dots.is_empty() {
        return;
    }

    // For each dot that falls within a bari ye and also collides,
    // set its absolute Y offset. You can't do *that* in OpenType!
    for ix in bari_ye_dots.iter() {
        let item = buffer.get_mut(*ix).unwrap();
        let extents = font.get_glyph_extents(item.codepoint);
        item.y_offset = extents.height - dot_position;
        collider.moved(*ix);
    }
    debug("\n\nShifted bari-ye dots\n");
    buffer.debug_svg(&bari_ye_dots);
}
