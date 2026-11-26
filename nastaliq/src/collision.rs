use harfbuzz_wasm::Font;

use crate::glyph::{GulzarBuffer, GulzarGlyph};
const DOT_AVOIDANCE_DELTA: f32 = 50.0; // How much to move a colliding dot. Affects rendering speed.

#[derive(Debug, Copy, Clone)]
pub enum DotPosition {
    Below,
    Above,
}
pub fn avoid_dots(buffer: &mut GulzarBuffer, scale_factor: f32, font: &Font, which: DotPosition) {
    let buffer_len = buffer.len();
    let dotfilter = match which {
        DotPosition::Below => |g: &GulzarGlyph| g.is_dot_below(),
        DotPosition::Above => |g: &GulzarGlyph| g.is_dot_above(),
    };
    loop {
        let mut to_lower: Option<usize> = None;
        // Walk backwards along the buffer, finding dots in the appropriate place
        for i in (0..buffer_len).rev() {
            let Some(this) = buffer.get(i) else { continue };
            if !dotfilter(this) {
                continue;
            }
            // Look at quite a wide context on both sides to see
            // if there are collisions.
            for j in ((i as i32 - 8).max(0) as usize)..(i + 8).min(buffer_len - 1) {
                // Obviously it's going to collide with itself, so ignore that...
                if i == j {
                    continue;
                }
                let Some(that) = buffer.get(j) else { continue };

                // If this dot doesn't collide with something, we're fine.
                if !this.collides(that, font) {
                    continue;
                }
                // If this dot collided with an later dot, lower
                // *that* one instead.
                if dotfilter(that) && j < i {
                    to_lower = Some(j);
                    break;
                } else {
                    // else lower this one.
                    to_lower = Some(i);
                    break;
                }
            }
            // If we find a dot to lower, let's go deal with
            // that now.
            if to_lower.is_some() {
                break;
            }
        }
        // If there are no dots left which collided, we're done.
        if to_lower.is_none() {
            break;
        }
        // Otherwise, fix this dot and go check again.
        let to_lower = to_lower.unwrap();
        let adjustment = match which {
            DotPosition::Below => -1,
            DotPosition::Above => 1,
        };
        buffer.get_mut(to_lower).unwrap().y_offset +=
            adjustment * (DOT_AVOIDANCE_DELTA * scale_factor) as i32;
    }
}
