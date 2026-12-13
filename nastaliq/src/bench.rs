use std::{
    hint::black_box,
    time::{Duration, Instant},
};

use kurbo::{Affine, BezPath, Shape};
use read_fonts::{TableProvider, types::Tag};
use skrifa::{FontRef, GlyphId};

use crate::{
    OUTLINE_SCALE,
    collision::Outline,
    dist::{TOLERANCE, determine_kern, determine_kern_segments, determine_kern_segments_multi},
    glyph::GulzarGlyph,
    profile::{Profile, ProfileTable, Side},
};

const FONT_BYTES: &[u8] = include_bytes!("../NotoNastaliq-Wasm.ttf");
const PROFILE_FONT_BYTES: &[u8] = include_bytes!("../NotoNastaliqUrdu-VF-with-ankr.ttf");
const TARGET: f32 = 70.0;
const SCALE: f32 = 1.0;
const ITERATIONS: usize = 10_000;
const WARMUP: usize = 100;
const REPEATS: usize = 3;

fn benchmark_glyphs() -> (GulzarGlyph, GulzarGlyph) {
    let font = FontRef::new(FONT_BYTES).expect("NotoNastaliq-Wasm.ttf should parse");
    // These are the glyphs from the original benchmark request:
    // gid 15 = behDotless-ar.fina, gid 101 = hah-ar.init.
    let left = GulzarGlyph::from_font(&font, GlyphId::new(15), Vec::new());
    let mut right = GulzarGlyph::from_font(&font, GlyphId::new(101), Vec::new());
    // In a buffer the right glyph's paths are positioned after the left
    // glyph's advance. from_font starts everything at the origin.
    right.x_total_advance = left.x_advance;
    (left, right)
}

fn measure(mut f: impl FnMut() -> f32) -> (Duration, f32) {
    for _ in 0..WARMUP {
        black_box(f());
    }
    let mut best = Duration::MAX;
    let mut last = 0.0;
    for _ in 0..REPEATS {
        let start = Instant::now();
        for _ in 0..ITERATIONS {
            last = black_box(f());
        }
        best = best.min(start.elapsed());
    }
    (best, last)
}

fn us_per_iter(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e6 / ITERATIONS as f64
}

fn scaled_paths(paths: &[BezPath], dx: f64, dy: f64) -> Vec<BezPath> {
    let mut paths = paths.to_vec();
    let bounds = paths
        .iter()
        .map(|path| path.bounding_box())
        .reduce(|a, b| a.union(b));
    if let Some(bounds) = bounds {
        let centre = bounds.center();
        let scale = Affine::translate(centre.to_vec2())
            * Affine::scale(OUTLINE_SCALE)
            * Affine::translate(-centre.to_vec2());
        for path in &mut paths {
            path.apply_affine(scale);
        }
    }
    let translate = Affine::translate((dx, dy));
    for path in &mut paths {
        path.apply_affine(translate);
    }
    paths
}

#[test]
fn bench_kern_paths_vs_profiles() {
    let (left, right) = benchmark_glyphs();
    let left_paths = left.positioned_paths();
    let right_paths = right.positioned_paths();

    // Baseline: the existing implementation, which flattens both outlines on
    // every call.
    let (paths_time, paths_kern) = measure(|| {
        determine_kern(
            black_box(&left_paths),
            black_box(&right_paths),
            TARGET,
            0.0,
            SCALE,
        )
    });

    // Precomputed profiles: extract once, then measure only the distance loop.
    let left_profile = Profile::right_of(&left_paths).expect("left profile should exist");
    let right_profile = Profile::left_of(&right_paths).expect("right profile should exist");
    let (profiles_time, profiles_kern) = measure(|| {
        determine_kern_segments(
            black_box(&left_profile.segments),
            black_box(&right_profile.segments),
            TARGET,
            SCALE,
        )
    });

    // Online profiles: extraction plus distance every iteration.
    let (online_time, online_kern) = measure(|| {
        let left = Profile::right_of(black_box(&left_paths)).expect("left profile should exist");
        let right = Profile::left_of(black_box(&right_paths)).expect("right profile should exist");
        determine_kern_segments(&left.segments, &right.segments, TARGET, SCALE)
    });

    // Extraction cost on its own.
    let (extraction_time, _) = measure(|| {
        let left = Profile::right_of(black_box(&left_paths)).expect("left profile should exist");
        let right = Profile::left_of(black_box(&right_paths)).expect("right profile should exist");
        black_box((left.segments.len() + right.segments.len()) as f32)
    });

    // Where the extraction time goes: flattening the outlines versus building
    // the silhouette envelope.
    let left_outline = Outline::of(&left_paths, TOLERANCE);
    let right_outline = Outline::of(&right_paths, TOLERANCE);
    let (flatten_time, _) = measure(|| {
        let left = Outline::of(black_box(&left_paths), TOLERANCE);
        let right = Outline::of(black_box(&right_paths), TOLERANCE);
        black_box((left.segments.len() + right.segments.len()) as f32)
    });
    let (envelope_time, _) = measure(|| {
        let left = Profile::envelope(black_box(&left_outline.segments), Side::Right)
            .expect("left profile should exist");
        let right = Profile::envelope(black_box(&right_outline.segments), Side::Left)
            .expect("right profile should exist");
        black_box((left.segments.len() + right.segments.len()) as f32)
    });
    let (left_extract_time, _) = measure(|| {
        let profile = Profile::right_of(black_box(&left_paths)).expect("left profile should exist");
        black_box(profile.segments.len() as f32)
    });
    let (right_extract_time, _) = measure(|| {
        let profile =
            Profile::left_of(black_box(&right_paths)).expect("right profile should exist");
        black_box(profile.segments.len() as f32)
    });

    println!();
    println!("Kerning benchmark (release mode)");
    println!("  glyphs 15 -> 101, target {TARGET}, {SCALE} scale, {ITERATIONS} iterations");
    println!(
        "  paths:      {:8.2} us/iter   kern {:8.2}   ({} flattened segments)",
        us_per_iter(paths_time),
        paths_kern,
        left_outline.segments.len() + right_outline.segments.len()
    );
    println!(
        "  profiles:   {:8.2} us/iter   kern {:8.2}   ({} edges)",
        us_per_iter(profiles_time),
        profiles_kern,
        left_profile.segments.len() + right_profile.segments.len()
    );
    println!(
        "  online:     {:8.2} us/iter   kern {:8.2}   (extract + distance)",
        us_per_iter(online_time),
        online_kern
    );
    println!("  extraction: {:8.2} us/iter", us_per_iter(extraction_time));
    println!(
        "              left {:.2} + right {:.2} us",
        us_per_iter(left_extract_time),
        us_per_iter(right_extract_time)
    );
    println!(
        "              flatten {:.2} us, envelope {:.2} us",
        us_per_iter(flatten_time),
        us_per_iter(envelope_time)
    );
    println!(
        "  profile - paths = {:+.2}, online - paths = {:+.2}",
        profiles_kern - paths_kern,
        online_kern - paths_kern
    );
    println!(
        "  speedup: paths/profiles = {:.2}x, paths/online = {:.2}x",
        paths_time.as_secs_f64() / profiles_time.as_secs_f64(),
        paths_time.as_secs_f64() / online_time.as_secs_f64()
    );

    println!();
    println!("  Accuracy by target:");
    for target in [40.0_f32, 70.0, 100.0, 150.0, 300.0] {
        let paths = determine_kern(&left_paths, &right_paths, target, 0.0, SCALE);
        let profiles = determine_kern_segments(
            &left_profile.segments,
            &right_profile.segments,
            target,
            SCALE,
        );
        println!(
            "    {target:5.0}: paths {paths:8.2}   profiles {profiles:8.2}   diff {:+.2}",
            profiles - paths
        );
    }
    println!();

    assert!(
        (profiles_kern - paths_kern).abs() < 5.0,
        "profile kern diverged from path kern: {profiles_kern} vs {paths_kern}"
    );
    assert!(
        (online_kern - paths_kern).abs() < 5.0,
        "online profile kern diverged from path kern: {online_kern} vs {paths_kern}"
    );
    assert!(
        profiles_time < paths_time,
        "precomputed profiles were not faster than paths: {:?} vs {:?}",
        profiles_time,
        paths_time
    );
}

#[test]
fn table_profiles_match_paths_at_default_weight() {
    let font =
        FontRef::new(PROFILE_FONT_BYTES).expect("NotoNastaliqUrdu-VF-with-ankr.ttf should parse");
    let Some(data) = font.data_for_tag(Tag::new(b"PRFL")) else {
        eprintln!("No PRFL table in the generated font; run make-wasm-font.py first");
        return;
    };
    let table = ProfileTable::parse_binary(data.as_bytes());
    let left = GulzarGlyph::from_font(&font, GlyphId::new(15), Vec::new());
    let mut right = GulzarGlyph::from_font(&font, GlyphId::new(101), Vec::new());
    right.x_total_advance = left.x_advance;

    let left_profiles = table.get(left.codepoint).expect("left profile in PRFL");
    let right_profiles = table.get(right.codepoint).expect("right profile in PRFL");
    let left_profile = &left_profiles.right;
    let right_profile = right_profiles
        .left
        .translated(right.x_total_advance as f64, 0.0);

    let left_paths = scaled_paths(&left.paths, 0.0, 0.0);
    let right_paths = scaled_paths(&right.paths, right.x_total_advance as f64, 0.0);
    let paths_kern = determine_kern(&left_paths, &right_paths, TARGET, 0.0, SCALE);
    let table_kern = determine_kern_segments(
        &left_profile.segments,
        &right_profile.segments,
        TARGET,
        SCALE,
    );

    println!(
        "PRFL table test: {} / {} edges, paths kern {:.2}, table kern {:.2}, diff {:+.2}",
        left_profile.segments.len(),
        right_profile.segments.len(),
        paths_kern,
        table_kern,
        table_kern - paths_kern
    );

    assert!(
        (table_kern - paths_kern).abs() < 5.0,
        "PRFL table kern diverged from paths: {table_kern} vs {paths_kern}"
    );
}

#[test]
fn bench_table_profiles_with_context() {
    let font =
        FontRef::new(PROFILE_FONT_BYTES).expect("NotoNastaliqUrdu-VF-with-ankr.ttf should parse");
    let Some(data) = font.data_for_tag(Tag::new(b"PRFL")) else {
        eprintln!("No PRFL table in the generated font; run make-wasm-font.py first");
        return;
    };
    let table = ProfileTable::parse_binary(data.as_bytes());

    // Two glyphs of left context, the left glyph, and the right glyph.
    let context2 = GulzarGlyph::from_font(&font, GlyphId::new(1), Vec::new());
    let context1 = GulzarGlyph::from_font(&font, GlyphId::new(3), Vec::new());
    let left = GulzarGlyph::from_font(&font, GlyphId::new(15), Vec::new());
    let mut right = GulzarGlyph::from_font(&font, GlyphId::new(101), Vec::new());

    let x2 = 0.0;
    let x1 = context2.x_advance as f64;
    let x0 = x1 + context1.x_advance as f64;
    right.x_total_advance = x0 as i32 + left.x_advance;

    let mut left_paths = scaled_paths(&context2.paths, x2, 0.0);
    left_paths.extend(scaled_paths(&context1.paths, x1, 0.0));
    left_paths.extend(scaled_paths(&left.paths, x0, 0.0));
    let right_paths = scaled_paths(&right.paths, right.x_total_advance as f64, 0.0);

    let (paths_time, paths_kern) = measure(|| {
        determine_kern(
            black_box(&left_paths),
            black_box(&right_paths),
            TARGET,
            0.0,
            SCALE,
        )
    });

    let p2 = table
        .get(context2.codepoint)
        .expect("context2 profile")
        .right
        .translated(x2, 0.0);
    let p1 = table
        .get(context1.codepoint)
        .expect("context1 profile")
        .right
        .translated(x1, 0.0);
    let p0 = table
        .get(left.codepoint)
        .expect("left profile")
        .right
        .translated(x0, 0.0);
    let right_profile = table
        .get(right.codepoint)
        .expect("right profile")
        .left
        .translated(right.x_total_advance as f64, 0.0);
    let parts = [&p2, &p1, &p0];

    let (profiles_time, profiles_kern) = measure(|| {
        let combined = Profile::combined(black_box(&parts), Side::Right).expect("combined profile");
        determine_kern_segments(
            &combined.segments,
            black_box(&right_profile.segments),
            TARGET,
            SCALE,
        )
    });

    let (max_time, max_kern) = measure(|| {
        let mut best = f32::MIN;
        for part in black_box(&parts) {
            best = best.max(determine_kern_segments(
                &part.segments,
                black_box(&right_profile.segments),
                TARGET,
                SCALE,
            ));
        }
        best
    });

    let left_refs: Vec<&[crate::collision::Segment]> =
        parts.iter().map(|part| part.segments.as_slice()).collect();
    let (multi_time, multi_kern) = measure(|| {
        determine_kern_segments_multi(
            black_box(&left_refs),
            black_box(&right_profile.segments),
            TARGET,
            SCALE,
        )
    });

    println!();
    println!("Table-profile kerning benchmark (3-glyph left context)");
    println!(
        "  paths:    {:8.2} us/iter   kern {:8.2}",
        us_per_iter(paths_time),
        paths_kern
    );
    println!(
        "  combined: {:8.2} us/iter   kern {:8.2}",
        us_per_iter(profiles_time),
        profiles_kern
    );
    println!(
        "  max:      {:8.2} us/iter   kern {:8.2}",
        us_per_iter(max_time),
        max_kern
    );
    println!(
        "  multi:    {:8.2} us/iter   kern {:8.2}",
        us_per_iter(multi_time),
        multi_kern
    );
    println!(
        "  speedup:  combined {:.2}x, max {:.2}x, multi {:.2}x   diff {:+.2} / {:+.2} / {:+.2}",
        paths_time.as_secs_f64() / profiles_time.as_secs_f64(),
        paths_time.as_secs_f64() / max_time.as_secs_f64(),
        paths_time.as_secs_f64() / multi_time.as_secs_f64(),
        profiles_kern - paths_kern,
        max_kern - paths_kern,
        multi_kern - paths_kern
    );
    println!();

    assert!(
        (profiles_kern - paths_kern).abs() < 5.0,
        "PRFL context kern diverged from paths: {profiles_kern} vs {paths_kern}"
    );
    assert!(
        (max_kern - paths_kern).abs() < 5.0,
        "PRFL max kern diverged from paths: {max_kern} vs {paths_kern}"
    );
    assert!(
        profiles_time < paths_time,
        "PRFL profiles were not faster than paths: {:?} vs {:?}",
        profiles_time,
        paths_time
    );
    assert!(
        max_time < profiles_time,
        "PRFL max was not faster than combined: {:?} vs {:?}",
        max_time,
        profiles_time
    );
    assert!(
        (multi_kern - paths_kern).abs() < 5.0,
        "PRFL multi kern diverged from paths: {multi_kern} vs {paths_kern}"
    );
    assert!(
        multi_time < profiles_time,
        "PRFL multi was not faster than combined: {:?} vs {:?}",
        multi_time,
        profiles_time
    );
}
