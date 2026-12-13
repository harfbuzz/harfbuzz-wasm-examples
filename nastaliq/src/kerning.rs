use crate::{
    dist::{determine_kern, determine_kern_segments},
    glyph::{GulzarBuffer, Job},
    profile::{Profile, ProfileTable},
};

pub fn kern(
    buffer: &mut GulzarBuffer,
    scale_factor: f32,
    kern_distance: f64,
    profiles: Option<&ProfileTable>,
) {
    let buffer_len = buffer.len();
    let mut joblist = buffer.create_joblist();
    for (ix, this_item) in buffer.iter().enumerate() {
        let mut ix2 = ix + 1;
        let mut to_kern_with = None;
        // We only kern inits/isols against isol/finas so skip everything
        // else.
        if !(this_item.is_init() || this_item.is_isol()) {
            continue;
        }
        if this_item.in_bari_ye {
            continue;
        }
        // Find the second thing to kern. Kerning is only here to keep the
        // letters of a word apart: how far apart two words sit is settled
        // afterwards, by the word spacing pass, so a space ends the search.
        while ix2 < buffer_len {
            let Some(that) = buffer.get(ix2) else {
                break;
            };
            if that.is_space() {
                break;
            }
            if that.is_isol() || that.is_fina() {
                // OK, we found it.
                to_kern_with = Some(ix2);
                break;
            }
            ix2 += 1;
        }

        // Now we have a left glyph and a right glyph.
        if let Some(to_kern_with) = to_kern_with {
            if let Some(profiles) = profiles
                && let Some(kern_required) = profile_kern(
                    buffer,
                    ix,
                    to_kern_with,
                    profiles,
                    kern_distance as f32 * scale_factor,
                    scale_factor,
                )
            {
                joblist[ix].push(Job::AdjustAdvance(kern_required as i32));
                continue;
            }
            let mut left_paths = this_item.positioned_paths();
            let Some(other_paths) = &buffer.get(to_kern_with).map(|g| g.positioned_paths()) else {
                continue;
            };
            // We're actually going to extend those paths with
            // some more context on the left side,
            // to deal with things like بلی - the choti ye is part
            // of the lam stroke, and just comparing be/lam would be
            // bad; it would be too close and bump into the choti ye.
            // The context stops at the edge of the word, for the same reason
            // as the search above.
            let mut counter = 0;
            let mut ix3 = ix;
            while counter < 2 && ix3 > 0 {
                ix3 -= 1;
                let Some(next) = buffer.get(ix3) else {
                    break;
                };
                if next.is_space() {
                    break;
                }
                // Ignore dots for the purposes of kerning.
                // We deal with them later.
                if next.is_dot_below() || next.is_dot_above() {
                    continue;
                }
                left_paths.extend_from_slice(&next.positioned_paths());
                counter += 1;
            }
            if left_paths.is_empty() || other_paths.is_empty() {
                continue;
            }

            // OK, we found everything we want. Work out the kern.
            let kern_required = determine_kern(
                &left_paths,
                other_paths,
                kern_distance as f32 * scale_factor,
                0.0,
                scale_factor,
            );
            // debug(&format!(
            //     "Kern between {} and {}: {}",
            //     this_item.name, buffer.glyphs[to_kern_with].name, kern_required,
            // ));

            // Only tighten things, don't make them looser.
            // if kern_required < 0.0 {
            joblist[ix].push(Job::AdjustAdvance(kern_required as i32))
            // }
        }
    }
    buffer.process_joblist(joblist);
}

// The profile-based kern: the right-facing edge of the current glyph plus its
// left context, against the left-facing edge of the right glyph. Returns None
// if any required profile is missing, so the caller can fall back to the
// outline implementation.
fn profile_kern(
    buffer: &GulzarBuffer,
    left_index: usize,
    right_index: usize,
    profiles: &ProfileTable,
    target_distance: f32,
    scale_factor: f32,
) -> Option<f32> {
    let left = buffer.get(left_index)?;
    let right = buffer.get(right_index)?;
    let left_profiles = profiles.get(left.codepoint)?;
    let right_profiles = profiles.get(right.codepoint)?;
    if left_profiles.right.segments.is_empty() || right_profiles.left.segments.is_empty() {
        return None;
    }

    let right_profile = right_profiles.left.translated(
        (right.x_total_advance + right.x_offset) as f64,
        right.y_offset as f64,
    );

    // The left unit is the union of the current glyph and up to two context
    // glyphs. Its distance to the right glyph is the minimum of the distances
    // to each component, so the kern needed is the maximum of the
    // per-component kerns: the nearest component dominates. This is
    // equivalent to kerning against the combined envelope, but avoids
    // building the envelope on every pair.
    let mut kern = component_kern(
        &left_profiles.right,
        (left.x_total_advance + left.x_offset) as f64,
        left.y_offset as f64,
        &right_profile,
        target_distance,
        scale_factor,
    )?;

    let mut counter = 0;
    let mut ix3 = left_index;
    while counter < 2 && ix3 > 0 {
        ix3 -= 1;
        let next = buffer.get(ix3)?;
        if next.is_space() {
            break;
        }
        if next.is_dot_below() || next.is_dot_above() {
            continue;
        }
        let next_profiles = profiles.get(next.codepoint)?;
        if let Some(this) = component_kern(
            &next_profiles.right,
            (next.x_total_advance + next.x_offset) as f64,
            next.y_offset as f64,
            &right_profile,
            target_distance,
            scale_factor,
        ) {
            kern = kern.max(this);
        }
        counter += 1;
    }

    Some(kern)
}

fn component_kern(
    profile: &Profile,
    dx: f64,
    dy: f64,
    right_profile: &Profile,
    target_distance: f32,
    scale_factor: f32,
) -> Option<f32> {
    if profile.segments.is_empty() {
        return None;
    }
    let translated = profile.translated(dx, dy);
    Some(determine_kern_segments(
        &translated.segments,
        &right_profile.segments,
        target_distance,
        scale_factor,
    ))
}
