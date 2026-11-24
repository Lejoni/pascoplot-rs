//! Exact 3-point Lagrange differentiation for non-uniform timestamps, signal smoothing, and
//! instantaneous tangent slope calculation.

use serde::{Deserialize, Serialize};

/// Optional smoothing filter applied before display or differentiation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SmoothingMode {
    /// Raw unmodified samples.
    #[default]
    None,
    /// Centered 3-point moving average.
    MovingAverage3,
    /// Centered 5-point moving average.
    MovingAverage5,
    /// 5-point cubic Savitzky–Golay smoothing filter.
    SavitzkyGolay5,
    /// 7-point cubic Savitzky–Golay smoothing filter.
    SavitzkyGolay7,
}

impl SmoothingMode {
    /// All smoothing presets for UI selectors.
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::MovingAverage3,
        Self::MovingAverage5,
        Self::SavitzkyGolay5,
        Self::SavitzkyGolay7,
    ];

    /// Display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "No smoothing",
            Self::MovingAverage3 => "Moving Avg (3)",
            Self::MovingAverage5 => "Moving Avg (5)",
            Self::SavitzkyGolay5 => "Savitzky-Golay (5)",
            Self::SavitzkyGolay7 => "Savitzky-Golay (7)",
        }
    }
}

/// Instantaneous tangent line computed at a cursor position on a curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TangentInfo {
    /// X coordinate on the curve.
    pub x: f64,
    /// Y coordinate on the curve.
    pub y: f64,
    /// Instantaneous derivative dy/dx at `(x, y)`.
    pub slope: f64,
}

/// Apply the requested smoothing filter to `(x, y)` points (preserving timestamps `x`).
#[must_use]
pub fn smooth_points(points: &[(f64, f64)], mode: SmoothingMode) -> Vec<(f64, f64)> {
    match mode {
        SmoothingMode::None => points.to_vec(),
        SmoothingMode::MovingAverage3 => moving_average(points, 1),
        SmoothingMode::MovingAverage5 => moving_average(points, 2),
        SmoothingMode::SavitzkyGolay5 => {
            savitzky_golay(points, &[-3.0, 12.0, 17.0, 12.0, -3.0], 35.0)
        }
        SmoothingMode::SavitzkyGolay7 => {
            savitzky_golay(points, &[-2.0, 3.0, 6.0, 7.0, 6.0, 3.0, -2.0], 21.0)
        }
    }
}

fn moving_average(points: &[(f64, f64)], radius: usize) -> Vec<(f64, f64)> {
    let n = points.len();
    if n <= 2 {
        return points.to_vec();
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let start = i.saturating_sub(radius);
        let end = (i + radius).min(n - 1);
        let sum: f64 = points[start..=end].iter().map(|p| p.1).sum();
        let count = (end - start + 1) as f64;
        out.push((points[i].0, sum / count));
    }
    out
}

fn savitzky_golay(points: &[(f64, f64)], weights: &[f64], norm: f64) -> Vec<(f64, f64)> {
    let n = points.len();
    let half = weights.len() / 2;
    if n < weights.len() {
        return points.to_vec();
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        if i < half || i + half >= n {
            // Preserve boundary points cleanly with minimal distortion.
            out.push(points[i]);
        } else {
            let mut acc = 0.0;
            for (k, &w) in weights.iter().enumerate() {
                acc += w * points[i + k - half].1;
            }
            out.push((points[i].0, acc / norm));
        }
    }
    out
}

/// Exact 3-point Lagrange first derivative supporting non-uniform timestamps.
#[must_use]
pub fn compute_first_derivative(points: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let n = points.len();
    if n < 2 {
        return Vec::new();
    }
    if n == 2 {
        let dt = points[1].0 - points[0].0;
        if dt.abs() <= 1e-9 {
            return Vec::new();
        }
        let slope = (points[1].1 - points[0].1) / dt;
        return vec![(points[0].0, slope), (points[1].0, slope)];
    }

    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let v = if i == 0 {
            let h0 = points[1].0 - points[0].0;
            let h1 = points[2].0 - points[1].0;
            if h0 > 1e-9 && h1 > 1e-9 {
                (-(2.0 * h0 + h1) / (h0 * (h0 + h1))) * points[0].1
                    + ((h0 + h1) / (h0 * h1)) * points[1].1
                    + (-h0 / (h1 * (h0 + h1))) * points[2].1
            } else if h0 > 1e-9 {
                (points[1].1 - points[0].1) / h0
            } else {
                0.0
            }
        } else if i == n - 1 {
            let h0 = points[n - 2].0 - points[n - 3].0;
            let h1 = points[n - 1].0 - points[n - 2].0;
            if h0 > 1e-9 && h1 > 1e-9 {
                (h1 / (h0 * (h0 + h1))) * points[n - 3].1
                    + (-(h0 + h1) / (h0 * h1)) * points[n - 2].1
                    + ((h0 + 2.0 * h1) / (h1 * (h0 + h1))) * points[n - 1].1
            } else if h1 > 1e-9 {
                (points[n - 1].1 - points[n - 2].1) / h1
            } else {
                0.0
            }
        } else {
            let h0 = points[i].0 - points[i - 1].0;
            let h1 = points[i + 1].0 - points[i].0;
            if h0 > 1e-9 && h1 > 1e-9 {
                (-h1 / (h0 * (h0 + h1))) * points[i - 1].1
                    + ((h1 - h0) / (h0 * h1)) * points[i].1
                    + (h0 / (h1 * (h0 + h1))) * points[i + 1].1
            } else if h0 + h1 > 1e-9 {
                (points[i + 1].1 - points[i - 1].1) / (h0 + h1)
            } else {
                0.0
            }
        };
        out.push((points[i].0, v));
    }
    out
}

/// Exact 3-point Lagrange second derivative supporting non-uniform timestamps.
#[must_use]
pub fn compute_second_derivative(points: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let n = points.len();
    if n < 3 {
        return Vec::new();
    }
    let mut out = vec![(0.0, 0.0); n];
    for i in 1..n - 1 {
        let h0 = points[i].0 - points[i - 1].0;
        let h1 = points[i + 1].0 - points[i].0;
        let a = if h0 > 1e-9 && h1 > 1e-9 {
            let s1 = (points[i + 1].1 - points[i].1) / h1;
            let s0 = (points[i].1 - points[i - 1].1) / h0;
            2.0 * (s1 - s0) / (h0 + h1)
        } else {
            0.0
        };
        out[i] = (points[i].0, a);
    }
    out[0] = (points[0].0, out[1].1);
    out[n - 1] = (points[n - 1].0, out[n - 2].1);
    out
}

/// Compute instantaneous tangent slope at the point closest to `target_x`.
#[must_use]
pub fn compute_tangent_at(points: &[(f64, f64)], target_x: f64) -> Option<TangentInfo> {
    if points.len() < 2 {
        return None;
    }
    let (idx, &(x, y)) = points
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (a.0 - target_x).abs().total_cmp(&(b.0 - target_x).abs()))?;
    let deriv = compute_first_derivative(points);
    let slope = deriv.get(idx)?.1;
    if slope.is_finite() {
        Some(TangentInfo { x, y, slope })
    } else {
        None
    }
}

/// Derive a kinematics time-derivative unit string (e.g. `"m"` -> `"m/s"`, `"m/s²"`).
#[must_use]
pub fn derive_unit(unit: &str, order: u8) -> String {
    let u = unit.trim();
    if u.is_empty() {
        return String::new();
    }
    match order {
        1 => format!("{u}/s"),
        2 => format!("{u}/s²"),
        _ => u.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_lagrange_derivatives_on_non_uniform_quadratic() {
        // x(t) = 0.2 + 2.4 t - 0.4 t^2  =>  v(t) = 2.4 - 0.8 t,  a(t) = -0.8
        let ts = [0.0, 0.08, 0.21, 0.37, 0.52, 0.79, 1.05];
        let pts: Vec<(f64, f64)> = ts
            .iter()
            .map(|&t| (t, 0.2 + 2.4 * t - 0.4 * t * t))
            .collect();

        let d1 = compute_first_derivative(&pts);
        for &(t, v) in &d1 {
            let expected = 2.4 - 0.8 * t;
            assert!(
                (v - expected).abs() < 1e-9,
                "t={t}: got {v}, exp {expected}"
            );
        }

        let d2 = compute_second_derivative(&pts);
        for &(t, a) in &d2 {
            assert!((a - (-0.8)).abs() < 1e-9, "t={t}: got {a}");
        }

        let tan = compute_tangent_at(&pts, 0.52).unwrap();
        assert!((tan.slope - (2.4 - 0.8 * 0.52)).abs() < 1e-9);
    }

    #[test]
    fn savitzky_golay_preserves_quadratic() {
        let pts: Vec<(f64, f64)> = (0..11)
            .map(|i| {
                let t = i as f64 * 0.1;
                (t, 1.0 + 2.0 * t - 0.5 * t * t)
            })
            .collect();
        let smoothed = smooth_points(&pts, SmoothingMode::SavitzkyGolay5);
        for (a, b) in pts.iter().zip(smoothed.iter()) {
            assert!((a.1 - b.1).abs() < 1e-9);
        }
    }
}
