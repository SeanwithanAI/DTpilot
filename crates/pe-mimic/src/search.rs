//! A bounded Nelder–Mead search. Each evaluation is one darktable render per RAW, so the search
//! is frugal: it works in coordinates scaled to each knob's range (0 to 1), starts from given
//! values with a simplex of 15 % steps, keeps every point inside the bounds, and stops when the
//! simplex's values differ by less than `tolerance` or after `max_evaluations`.

use anyhow::Result;

/// The result of a search.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// The best point, in the knobs' own units.
    pub best: Vec<f64>,
    pub value: f64,
    pub evaluations: usize,
    /// The best value after each evaluation, to show how the search went.
    pub trace: Vec<f64>,
}

/// Minimizes `f` over the box `bounds`, starting at `start`.
pub fn minimize(
    f: &mut dyn FnMut(&[f64]) -> Result<f64>,
    start: &[f64],
    bounds: &[(f64, f64)],
    max_evaluations: usize,
    tolerance: f64,
) -> Result<Found> {
    let n = start.len();
    assert_eq!(bounds.len(), n);
    let to_real = |u: &[f64]| -> Vec<f64> {
        u.iter()
            .zip(bounds)
            .map(|(u, (lo, hi))| lo + u.clamp(0.0, 1.0) * (hi - lo))
            .collect()
    };
    let to_unit = |x: &[f64]| -> Vec<f64> {
        x.iter()
            .zip(bounds)
            .map(|(x, (lo, hi))| ((x - lo) / (hi - lo)).clamp(0.0, 1.0))
            .collect()
    };
    let mut evaluations = 0;
    let mut trace = Vec::new();
    let mut best = f64::INFINITY;
    let mut eval = |u: &[f64], evaluations: &mut usize| -> Result<f64> {
        let value = f(&to_real(u))?;
        *evaluations += 1;
        best = best.min(value);
        trace.push(best);
        Ok(value)
    };

    // The starting simplex: the start and one step along each knob (backwards near the top).
    let origin = to_unit(start);
    let mut simplex: Vec<(Vec<f64>, f64)> = Vec::with_capacity(n + 1);
    let value = eval(&origin, &mut evaluations)?;
    simplex.push((origin.clone(), value));
    for i in 0..n {
        let mut p = origin.clone();
        p[i] = if p[i] + 0.15 <= 1.0 {
            p[i] + 0.15
        } else {
            p[i] - 0.15
        };
        let value = eval(&p, &mut evaluations)?;
        simplex.push((p, value));
    }

    let clamp = |p: Vec<f64>| -> Vec<f64> { p.into_iter().map(|v| v.clamp(0.0, 1.0)).collect() };
    let along = |a: &[f64], b: &[f64], t: f64| -> Vec<f64> {
        clamp(a.iter().zip(b).map(|(a, b)| a + t * (b - a)).collect())
    };
    while evaluations < max_evaluations {
        simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
        if simplex[n].1 - simplex[0].1 < tolerance {
            break;
        }
        let centroid: Vec<f64> = (0..n)
            .map(|i| simplex[..n].iter().map(|(p, _)| p[i]).sum::<f64>() / n as f64)
            .collect();
        let worst = simplex[n].clone();
        let reflected = along(&centroid, &worst.0, -1.0);
        let r = eval(&reflected, &mut evaluations)?;
        if r < simplex[0].1 {
            let expanded = along(&centroid, &worst.0, -2.0);
            let e = eval(&expanded, &mut evaluations)?;
            simplex[n] = if e < r { (expanded, e) } else { (reflected, r) };
        } else if r < simplex[n - 1].1 {
            simplex[n] = (reflected, r);
        } else {
            // Contract towards the better of the worst point and its reflection.
            let (towards, tv) = if r < worst.1 {
                (reflected, r)
            } else {
                (worst.0.clone(), worst.1)
            };
            let contracted = along(&centroid, &towards, 0.5);
            let c = eval(&contracted, &mut evaluations)?;
            if c < tv {
                simplex[n] = (contracted, c);
            } else {
                // Shrink everything towards the best point.
                let best_point = simplex[0].0.clone();
                for vertex in simplex.iter_mut().skip(1) {
                    if evaluations >= max_evaluations {
                        break;
                    }
                    let p = along(&best_point, &vertex.0, 0.5);
                    let v = eval(&p, &mut evaluations)?;
                    *vertex = (p, v);
                }
            }
        }
    }
    simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
    Ok(Found {
        best: to_real(&simplex[0].0),
        value: simplex[0].1,
        evaluations,
        trace,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_minimum_of_a_bowl_inside_the_box() {
        let target = [1.5, -0.2, 0.05];
        let mut f = |x: &[f64]| -> Result<f64> {
            Ok(x.iter()
                .zip(target)
                .enumerate()
                .map(|(i, (a, b))| (i as f64 + 1.0) * (a - b).powi(2))
                .sum())
        };
        let bounds = [(0.5, 2.5), (-0.8, 0.8), (-0.3, 0.3)];
        let found = minimize(&mut f, &[1.0, 0.0, 0.0], &bounds, 400, 1e-10).unwrap();
        for (a, b) in found.best.iter().zip(target) {
            assert!((a - b).abs() < 1e-3, "{:?}", found.best);
        }
        assert!(found.evaluations <= 400);
        assert!(found.trace.windows(2).all(|w| w[1] <= w[0]));
    }

    #[test]
    fn a_minimum_outside_the_box_ends_on_its_edge_and_the_budget_holds() {
        let mut calls = 0;
        let mut f = |x: &[f64]| -> Result<f64> {
            calls += 1;
            Ok((x[0] - 5.0).powi(2) + x[1].powi(2))
        };
        let found = minimize(&mut f, &[0.0, 0.5], &[(-1.0, 1.0), (-1.0, 1.0)], 30, 0.0).unwrap();
        assert!((found.best[0] - 1.0).abs() < 1e-6, "{:?}", found.best);
        assert!(found.evaluations <= 30 + 2);
        assert_eq!(found.evaluations, calls);
    }
}
