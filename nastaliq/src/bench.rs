use std::{
    hint::black_box,
    time::{Duration, Instant},
};

use skrifa::{FontRef, GlyphId};

use crate::{
    collision::Outline,
    dist::{TOLERANCE, determine_kern, determine_kern_segments},
    glyph::GulzarGlyph,
    profile::{Profile, Side},
};

const FONT_BYTES: &[u8] = include_bytes!("../NotoNastaliq-Wasm.ttf");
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
