//! Measurements on darktable's own scene-linear renders of the test RAWs (reference/darktable-linear).

use pe_analyze::measure;
use pe_core::image::RgbImage;
use pe_metrics::LinearImage;
use pe_testkit::reference_file;

fn load(name: &str) -> Option<pe_analyze::Measurements> {
    let path = reference_file(&format!("darktable-linear/{name}.tif"))?;
    let image = LinearImage::load_tiff(&path).unwrap();
    Some(measure(&RgbImage {
        width: image.width,
        height: image.height,
        pixels: image.pixels,
    }))
}

#[test]
fn landscapes_streets_and_interiors_measure_differently() {
    let (Some(fuji), Some(field), Some(lobby), Some(night)) = (
        load("photo-20"),
        load("photo-29"),
        load("photo-11"),
        load("photo-03"),
    ) else {
        return;
    };
    for (name, m) in [
        ("fuji", &fuji),
        ("field", &field),
        ("lobby", &lobby),
        ("night", &night),
    ] {
        eprintln!("{name}: {m:?}");
    }
    // The Fuji frame has sky in its top third; the interior has none.
    assert!(fuji.sky_share > 0.5, "{fuji:?}");
    assert!(lobby.sky_share < 0.1, "{lobby:?}");
    assert!(night.sky_share < 0.05, "{night:?}");
    // The field is green.
    assert!(field.green_share > 0.1, "{field:?}");
    assert!(field.green_share > lobby.green_share * 3.0);
    // The high-ISO interior with bright windows spans the widest range.
    assert!(
        lobby.dynamic_range_ev > fuji.dynamic_range_ev + 1.0,
        "{lobby:?}"
    );
    assert!(lobby.dynamic_range_ev > night.dynamic_range_ev, "{lobby:?}");
    // The snowy mountain under blue sky is cooler than neutral; the night street warmer.
    assert!(fuji.neutral_cast.unwrap().0 > 7500.0, "{fuji:?}");
    assert!(night.neutral_cast.unwrap().0 < 6000.0, "{night:?}");
    // Percentiles are in order.
    for m in [&fuji, &field, &lobby, &night] {
        assert!(m.luminance_percentiles.windows(2).all(|w| w[0] <= w[1]));
    }
}
