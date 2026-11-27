use crate::{
    dist::determine_kern,
    glyph::{GulzarBuffer, Job},
};
const KERN_DISTANCE: f32 = 200.0;

pub fn kern(buffer: &mut GulzarBuffer, scale_factor: f32) {
    let buffer_len = buffer.len();
    let mut joblist = buffer.create_joblist();
    for (ix, this_item) in buffer.iter().enumerate() {
        let mut ix2 = ix + 1;
        let mut to_kern_with = None;
        let mut seen_space = false;
        // We only kern inits/isols against isol/finas so skip everything
        // else.
        if !(this_item.is_init() || this_item.is_isol()) {
            continue;
        }
        if this_item.in_bari_ye {
            continue;
        }
        // Find the second thing to kern, knowing that there might be
        // a space in the middle.
        while ix2 < buffer_len {
            let Some(that) = buffer.get(ix2) else {
                continue;
            };
            if that.is_space() && that.x_advance > 0 {
                seen_space = true;
            }

            if that.is_isol() || that.is_fina() {
                // OK, we found it.
                to_kern_with = Some(ix2);
                break;
            }
            ix2 += 1;
            continue;
        }

        // Now we have a left glyph and a right glyph.
        if let Some(to_kern_with) = to_kern_with {
            let mut left_paths = this_item.positioned_paths();
            let other_paths = &buffer.get(to_kern_with).unwrap().positioned_paths();
            // We're actually going to extend those paths with
            // some more context on the left side,
            // to deal with things like بلی - the choti ye is part
            // of the lam stroke, and just comparing be/lam would be
            // bad; it would be too close and bump into the choti ye.
            let mut counter = 0;
            let mut ix3 = ix - 1;
            while counter < 2 {
                if ix3 == 0 {
                    break;
                }
                if let Some(next) = buffer.get(ix3) {
                    ix3 -= 1;
                    // Ignore dots for the purposes of kerning.
                    // We deal with them later.
                    if next.is_dot_below() || next.is_dot_above() {
                        continue;
                    }
                    left_paths.extend_from_slice(&next.positioned_paths());
                    counter += 1;
                } else {
                    break;
                }
            }
            if left_paths.is_empty() || other_paths.is_empty() {
                continue;
            }

            // OK, we found everything we want. Work out the
            // kern. If we saw a space, loosen things a little.
            let kern_required = determine_kern(
                &left_paths,
                other_paths,
                KERN_DISTANCE * scale_factor,
                0.0,
                scale_factor,
            ) + if seen_space {
                480.0 * scale_factor
            } else {
                0.0
            };
            // debug(&format!(
            //     "Kern between {} and {}: {}",
            //     this_item.name, buffer.glyphs[to_kern_with].name, kern_required,
            // ));

            // Only tighten things, don't make them looser.
            if kern_required < 0.0 {
                joblist[ix].push(Job::AdjustAdvance(kern_required as i32))
            }
        }
    }
    buffer.process_joblist(joblist);
}
