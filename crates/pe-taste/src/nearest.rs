//! Taste v2: the owner's past edits nearest to a new photo on the scene features
//! (`Features::distance`), named in the report as a reference to start from in darktable (copy
//! its history onto the new photo). They are not used for a decision: on the owner's 31 edits,
//! the nearest photos' exposure was closer in EV but further in ΔE2000 than the global fit, and
//! the nearest photo's style agreed less often than "no style".

use serde::{Deserialize, Serialize};

use crate::taste::{Features, PhotoRecord};

/// Least squares of `y` on `x` with the slope kept in [-1, 0] (see `ExposureTaste`); returns
/// (intercept, slope).
pub fn fit_line(points: &[(f64, f64)]) -> (f64, f64) {
    let n = points.len().max(1) as f64;
    let mx = points.iter().map(|p| p.0).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1).sum::<f64>() / n;
    let sxx: f64 = points.iter().map(|p| (p.0 - mx).powi(2)).sum();
    let sxy: f64 = points.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    let slope = if sxx > 1e-9 {
        (sxy / sxx).clamp(-1.0, 0.0)
    } else {
        0.0
    };
    (my - slope * mx, slope)
}

/// One past edit near a photo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NearPhoto {
    /// The owner's sidecar, relative to the taste's folder.
    pub sidecar: String,
    /// Scene-feature distance (about 1 per typical difference in one feature).
    pub distance: f64,
    pub style: Option<String>,
    /// The owner's exposure (applied, EV), if they set one.
    pub applied_exposure: Option<f64>,
}

/// The `k` past edits nearest to `features`, nearest first.
pub fn nearest(records: &[PhotoRecord], features: &Features, k: usize) -> Vec<NearPhoto> {
    let mut all: Vec<NearPhoto> = records
        .iter()
        .map(|r| NearPhoto {
            sidecar: r.sidecar.clone(),
            distance: features.distance(&r.features),
            style: r.style.clone(),
            applied_exposure: r.applied_exposure,
        })
        .collect();
    all.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    all.truncate(k);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(name: &str, key: f64, range: f64) -> PhotoRecord {
        PhotoRecord {
            sidecar: name.into(),
            camera: "Sony ILCE-6700".into(),
            style: (range > 12.0).then(|| "Night".to_owned()),
            features: Features {
                key_ev: key,
                dynamic_range_ev: range,
                ..Default::default()
            },
            applied_exposure: Some(1.0),
        }
    }

    #[test]
    fn the_line_keeps_its_slope_in_range() {
        let (a, b) = fit_line(&[(-4.0, 2.0), (-3.0, 1.5), (-2.0, 1.0)]);
        assert!((b + 0.5).abs() < 1e-12 && a.abs() < 1e-12);
        assert_eq!(fit_line(&[(-4.0, 0.0), (-2.0, 3.0)]).1, 0.0);
        assert_eq!(fit_line(&[(-3.0, 1.0)]), (1.0, 0.0));
    }

    #[test]
    fn nearest_first_and_at_most_k() {
        let records = vec![
            record("day-far", 0.0, 9.0),
            record("night-near", -3.0, 14.0),
            record("night-close", -3.5, 14.0),
            record("day-near", -3.0, 9.0),
        ];
        let night = Features {
            key_ev: -3.1,
            dynamic_range_ev: 14.0,
            ..Default::default()
        };
        let near = nearest(&records, &night, 2);
        let names: Vec<&str> = near.iter().map(|n| n.sidecar.as_str()).collect();
        assert_eq!(names, ["night-near", "night-close"]);
        assert!(near[0].distance < near[1].distance);
        assert_eq!(near[0].style.as_deref(), Some("Night"));
        assert_eq!(nearest(&records, &night, 10).len(), 4);
        assert!(nearest(&[], &night, 3).is_empty());
    }
}
