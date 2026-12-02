const BARI_YE_DOT_POSITION: i32 = -150;
const MIN_ALEF_TUCK: i32 = 50; // If an alif is this close to the end of a bari ye, tuck it inside

use crate::{
    collision::Collider,
    debug, dump_svg,
    glyph::{GulzarBuffer, Job},
};
use harfbuzz_wasm::Font;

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
            //
            // The tail reaches to the far side of the glyph's ink, which is
            // x_bearing + width from its origin; width on its own is how wide
            // the ink is, not how far it reaches, and using it leaves the tail
            // short by the left side bearing.
            let extents = font.get_glyph_extents(item.codepoint);
            let bari_ye_tail: i32 = extents.x_bearing + extents.width - item.x_advance;
            debug!(&format!(
                "Bari-ye tail for {:} is {:} (bearing={}, width={}, advance={})",
                item.name, bari_ye_tail, extents.x_bearing, extents.width, item.x_advance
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
                    debug!("It has an alef before it");
                    // Raise and move the alef slightly
                    job_list[ix].push(Job::SetAdvance(
                        remainder - buffer.to_scaled_units(MIN_ALEF_TUCK) * 4,
                    ));
                    job_list[ix].push(Job::MarkAdvancePadded);
                    job_list[next_base_pos].push(Job::AdjustYOffset(buffer.to_scaled_units(40)));
                } else {
                    debug!(&format!(
                        "Setting {:} advance to {} to fill bari-ye tail",
                        item.name, remainder,
                    ));
                    job_list[ix].push(Job::SetAdvance(remainder));
                    job_list[ix].push(Job::MarkAdvancePadded);
                    remainder = 0;
                }
            } else {
                // We're still in the sequence, so we work out
                // how many we have left.
                debug!(&format!(
                    "Subtracting {:} from remainder for {:}",
                    item.x_advance, item.name
                ));
                remainder -= item.x_advance;
            }
            // This glyph is under the tail, whether it is one we have just
            // padded or one the tail has simply been counted through. That
            // matters to the kerning, which must leave a padded advance alone,
            // and to the word spacing, which measures this glyph to the end of
            // its advance rather than to the end of its ink.
            job_list[ix].push(Job::MarkInBariYe);
            // Are we still going, or are we out from the bari ye?
            if remainder > 0 {
                bari_ye_counter = Some(remainder);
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
    let mut any_collides = false;
    for (ix, item) in buffer.iter().enumerate() {
        // If it's a bari ye, remember where it was.
        if item.is_bari_ye() {
            last_bari_ye_ix = ix;
        } else if item.in_bari_ye  // it's in the bari ye (we computed this earlier)
            && (item.is_dot_below() || item.name == "hehgoal_comma")
        // and it's a dot which collides
        {
            if collider.collides(buffer.glyphs(), ix, last_bari_ye_ix) {
                any_collides = true;
            }
            bari_ye_dots.push(ix); // keep a note of it.
        }
    }
    if bari_ye_dots.is_empty() {
        return;
    }
    // If none collide, we are ok, if any collide, drop all
    if !any_collides {
        return;
    }
    for ix in bari_ye_dots.iter() {
        let Some(item) = buffer.get_mut(*ix) else {
            continue;
        };
        item.y_offset = 0;
        collider.moved(*ix);
    }

    // For each dot that falls within a bari ye and also collides,
    // set its absolute Y offset. You can't do *that* in OpenType!
    for ix in bari_ye_dots.iter() {
        let Some(item) = buffer.get_mut(*ix) else {
            continue;
        };
        let extents = font.get_glyph_extents(item.codepoint);
        item.y_offset = extents.height - dot_position;
        collider.moved(*ix);
    }
    debug!("\n\nShifted bari-ye dots\n");
    dump_svg!(buffer, &bari_ye_dots);
    // Now we want to "horizontally justify" the dots between the first and last
    // within each bari ye sequence
    let bari_ye_indices = buffer
        .iter()
        .enumerate()
        .filter(|(_, item)| item.is_bari_ye())
        .map(|(ix, _)| ix)
        .collect::<Vec<_>>();
    // Split the dot indices into one sequence per bari ye. Dots only ever get
    // marked after the bari ye which marked them, so a dot belongs to the last
    // bari ye before it.
    debug!("Splitting bari-ye sequences");
    let mut each_bariye: Vec<Vec<usize>> = vec![vec![]; bari_ye_indices.len()];
    for &dot in bari_ye_dots.iter() {
        // Number of bari yes starting before this dot; the last of those owns it.
        let preceding = bari_ye_indices.partition_point(|&bari_ye| bari_ye < dot);
        if let Some(owner) = preceding.checked_sub(1)
            && let Some(sequence) = each_bariye.get_mut(owner)
        {
            sequence.push(dot);
        }
    }
    debug!(&format!("Each bari-ye sequence: {:?}", each_bariye));

    for bari_ye_dots in each_bariye.iter() {
        if bari_ye_dots.len() > 2 {
            #[allow(clippy::unwrap_used)] // We know there's more than two
            let first_ix = *bari_ye_dots.first().unwrap();
            #[allow(clippy::unwrap_used)] // We know there's more than two
            let last_ix = *bari_ye_dots.last().unwrap();
            let Some(first_item) = buffer.get(first_ix) else {
                continue;
            };
            let Some(last_item) = buffer.get(last_ix) else {
                continue;
            };
            let first_place = first_item.x_total_advance;
            let total_space = last_item.x_total_advance - first_item.x_total_advance;
            let step = total_space / (bari_ye_dots.len() - 1) as i32;
            for (i, ix) in bari_ye_dots
                .iter()
                .enumerate()
                .skip(1)
                .take(bari_ye_dots.len() - 2)
            {
                let Some(item) = buffer.get_mut(*ix) else {
                    continue;
                };
                // Work out where we want to put it, then work out the adjustment needed to get it there
                let target_x_total_advance = first_place + step * i as i32;
                let adjustment = target_x_total_advance - item.x_total_advance;
                debug!(&format!("Adjusting {} by {}", item.name, adjustment));
                item.x_offset += adjustment;
                collider.moved(*ix);
            }
        }
        debug!("\n\nJustified bari-ye dots\n");
        dump_svg!(buffer, &bari_ye_dots);
    }
}
