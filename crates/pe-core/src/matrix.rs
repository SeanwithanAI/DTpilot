//! 3x3 matrix helpers. Matrices are row-major: `m[row][column]`.

/// A 3x3 matrix of `f64`. Color matrices are built in double precision and applied in single.
pub type Mat3 = [[f64; 3]; 3];

/// The identity matrix.
pub const IDENTITY: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// Matrix product `a * b`.
pub fn mul(a: &Mat3, b: &Mat3) -> Mat3 {
    let mut out = [[0.0; 3]; 3];
    for (r, row) in out.iter_mut().enumerate() {
        for (c, cell) in row.iter_mut().enumerate() {
            *cell = (0..3).map(|k| a[r][k] * b[k][c]).sum();
        }
    }
    out
}

/// Matrix times column vector.
pub fn mul_vec(m: &Mat3, v: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2])
}

/// A diagonal matrix.
pub fn diagonal(d: [f64; 3]) -> Mat3 {
    [[d[0], 0.0, 0.0], [0.0, d[1], 0.0], [0.0, 0.0, d[2]]]
}

/// Inverse, or `None` if the matrix is singular.
pub fn inverse(m: &Mat3) -> Option<Mat3> {
    let cof =
        |r1: usize, c1: usize, r2: usize, c2: usize| m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1];
    let c00 = cof(1, 1, 2, 2);
    let c01 = cof(1, 2, 2, 0);
    let c02 = cof(1, 0, 2, 1);
    let det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
    let scale = m.iter().flatten().fold(0.0f64, |a, v| a.max(v.abs()));
    if !det.is_finite() || det.abs() <= 1e-12 * scale.powi(3) {
        return None;
    }
    let inv = 1.0 / det;
    Some([
        [c00 * inv, cof(0, 2, 2, 1) * inv, cof(0, 1, 1, 2) * inv],
        [c01 * inv, cof(0, 0, 2, 2) * inv, cof(0, 2, 1, 0) * inv],
        [c02 * inv, cof(0, 1, 2, 0) * inv, cof(0, 0, 1, 1) * inv],
    ])
}

/// Converts to single precision for per-pixel use.
pub fn to_f32(m: &Mat3) -> [[f32; 3]; 3] {
    m.map(|row| row.map(|v| v as f32))
}

/// Applies a single-precision matrix to one pixel.
#[inline]
pub fn apply(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &Mat3, b: &Mat3, tolerance: f64) -> bool {
        a.iter()
            .flatten()
            .zip(b.iter().flatten())
            .all(|(x, y)| (x - y).abs() < tolerance)
    }

    #[test]
    fn inverse_times_matrix_is_identity() {
        let m = [
            [0.5991, -0.1456, -0.0455],
            [-0.4764, 1.2135, 0.298],
            [-0.0707, 0.1425, 0.6701],
        ];
        let inv = inverse(&m).unwrap();
        assert!(close(&mul(&m, &inv), &IDENTITY, 1e-12));
        assert!(close(&mul(&inv, &m), &IDENTITY, 1e-12));
    }

    #[test]
    fn singular_matrix_has_no_inverse() {
        assert!(inverse(&[[1.0, 2.0, 3.0], [2.0, 4.0, 6.0], [0.0, 1.0, 0.0]]).is_none());
        assert!(inverse(&[[0.0; 3]; 3]).is_none());
    }

    #[test]
    fn products_follow_the_usual_rules() {
        let d = diagonal([2.0, 3.0, 4.0]);
        assert_eq!(mul_vec(&d, [1.0, 1.0, 1.0]), [2.0, 3.0, 4.0]);
        let m = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 10.0]];
        assert_eq!(mul(&m, &IDENTITY), m);
        // Scaling columns: m * d multiplies column j by d[j].
        assert_eq!(mul(&m, &d)[0], [2.0, 6.0, 12.0]);
        assert_eq!(apply(&to_f32(&m), [1.0, 0.0, 0.0]), [1.0, 4.0, 7.0]);
    }
}
