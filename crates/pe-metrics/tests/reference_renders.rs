//! Metrics on the real darktable renders under `reference/style-renders/`.

use pe_metrics::{Fingerprint, LinearImage, compare};
use pe_testkit::reference_file;

const BASELINE: &str = "style-renders/photo-20_baseline.jpg";
const STYLED: &str = "style-renders/photo-20_Chrome-It.jpg";

#[test]
fn a_style_render_differs_measurably_from_its_baseline() {
    let (Some(baseline), Some(styled)) = (reference_file(BASELINE), reference_file(STYLED)) else {
        return;
    };
    let baseline = LinearImage::load_srgb(&baseline).unwrap();
    let styled = LinearImage::load_srgb(&styled).unwrap();
    assert_eq!((baseline.width, baseline.height), (2048, 1368));

    let same = compare(&baseline, &baseline).unwrap();
    assert_eq!(same.max_delta_e, 0.0);

    // "Chrome It!" changes color and contrast but not geometry: clearly different colors,
    // still the same picture.
    let diff = compare(&baseline, &styled).unwrap();
    assert!(diff.mean_delta_e > 1.0, "{diff:?}");
    assert!(diff.ssim > 0.5 && diff.ssim < 0.999, "{diff:?}");

    let distance = Fingerprint::of(&baseline)
        .unwrap()
        .distance(&Fingerprint::of(&styled).unwrap())
        .unwrap();
    assert!(distance.mean_grid > 0.005, "{distance:?}");
}

#[test]
fn downscaling_keeps_the_color_difference_statistics_close() {
    let (Some(baseline), Some(styled)) = (reference_file(BASELINE), reference_file(STYLED)) else {
        return;
    };
    let baseline = LinearImage::load_srgb(&baseline).unwrap();
    let styled = LinearImage::load_srgb(&styled).unwrap();
    let full = compare(&baseline, &styled).unwrap();
    let small = compare(&baseline.downscale(8), &styled.downscale(8)).unwrap();
    assert_eq!(baseline.downscale(8).width, 256);
    assert!(
        (full.mean_delta_e - small.mean_delta_e).abs() < 0.25 * full.mean_delta_e,
        "full {full:?} small {small:?}"
    );
}
