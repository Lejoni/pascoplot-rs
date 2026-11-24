//! Curve analysis, nonlinear regression (`SineReg`), inverse fits, numerical integration, and
//! FFT frequency spectrum computation.

use std::f64::consts::PI;

use rustfft::FftPlanner;
use rustfft::num_complex::Complex;
use serde::{Deserialize, Serialize};

/// Available curve analysis modes on a graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AnalysisMode {
    /// No analysis overlay.
    #[default]
    None,
    /// Summary statistics (mean, min, max, sample σ).
    Stats,
    /// Linear regression: `y = a*x + b`.
    LinReg,
    /// Quadratic regression: `y = a*x^2 + b*x + c`.
    QuadReg,
    /// Exponential regression: `y = a * e^(b*x)`.
    ExpReg,
    /// Power regression: `y = a * x^b`.
    PowerReg,
    /// Sinusoidal regression: `y = a * sin(b*x + c) + d`.
    SineReg,
    /// Inverse regression: `y = a / x + b`.
    InverseReg,
    /// Inverse-square regression: `y = a / x^2 + b`.
    InverseSquareReg,
    /// Definite numerical integral `∫ y dx` (trapezoidal rule).
    Integral,
}

impl AnalysisMode {
    /// Ordered list of modes for UI dropdowns.
    pub const ALL: [Self; 10] = [
        Self::None,
        Self::Stats,
        Self::LinReg,
        Self::QuadReg,
        Self::ExpReg,
        Self::PowerReg,
        Self::SineReg,
        Self::InverseReg,
        Self::InverseSquareReg,
        Self::Integral,
    ];

    /// Human-readable display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "Analyze",
            Self::Stats => "Stats",
            Self::LinReg => "LinReg (ax+b)",
            Self::QuadReg => "QuadReg (ax²+bx+c)",
            Self::ExpReg => "ExpReg (a·e^(bx))",
            Self::PowerReg => "PowerReg (a·x^b)",
            Self::SineReg => "SineReg (a·sin(bx+c)+d)",
            Self::InverseReg => "Inverse (a/x + b)",
            Self::InverseSquareReg => "Inverse² (a/x² + b)",
            Self::Integral => "Integral (∫ y dx)",
        }
    }
}

/// Specific reason an analysis could not be computed for a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnalysisError {
    /// Fewer data points than required by the model.
    TooFewPoints,
    /// Collinear or degenerate X coordinates.
    Singular,
    /// Exponential fit requires `y > 0` points.
    NeedPositiveY,
    /// Power fit requires `x > 0` and `y > 0` points.
    NeedPositiveXY,
    /// Inverse fit requires `x != 0` points.
    NeedNonZeroX,
}

impl AnalysisError {
    /// Human-readable message for the UI.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::TooFewPoints => "Select more points in range",
            Self::Singular => "Points are collinear or identical on X",
            Self::NeedPositiveY => "Needs y > 0 values in range",
            Self::NeedPositiveXY => "Needs x > 0 and y > 0 values in range",
            Self::NeedNonZeroX => "Needs x ≠ 0 values in range",
        }
    }
}

/// Output of running [`compute_analysis`] on a set of `(x, y)` points.
#[derive(Debug, Clone)]
pub struct AnalysisResult {
    /// Selected analysis mode.
    pub mode: AnalysisMode,
    /// Whether the computation succeeded.
    pub valid: bool,
    /// Failure reason when `valid == false`.
    pub error: Option<AnalysisError>,
    /// Number of samples used.
    pub count: usize,
    /// Minimum X in the analyzed range.
    pub x_min: f64,
    /// Maximum X in the analyzed range.
    pub x_max: f64,

    /// Fit parameters:
    /// - LinReg: `a*x + b`
    /// - QuadReg: `a*x^2 + b*x + c`
    /// - ExpReg: `a*e^(b*x)`
    /// - PowerReg: `a*x^b`
    /// - SineReg: `a*sin(b*x + c) + d`
    /// - InverseReg: `a/x + b`
    /// - InverseSquareReg: `a/x^2 + b`
    pub a: f64,
    /// Second model parameter.
    pub b: f64,
    /// Third model parameter.
    pub c: f64,
    /// Fourth model parameter (vertical offset in `SineReg`).
    pub d: f64,
    /// Pearson correlation `r` (LinReg).
    pub r: f64,
    /// Coefficient of determination `R²`.
    pub r2: f64,

    /// Arithmetic mean of Y.
    pub mean: f64,
    /// Minimum Y.
    pub min_val: f64,
    /// Maximum Y.
    pub max_val: f64,
    /// Sample standard deviation of Y.
    pub std_dev: f64,
    /// Trapezoidal integral `∫ y dx`.
    pub integral: f64,

    /// Sampled curve points for drawing fitted models or shaded integral polygons.
    pub curve: Vec<(f64, f64)>,
}

impl AnalysisResult {
    fn empty(mode: AnalysisMode) -> Self {
        Self {
            mode,
            valid: false,
            error: None,
            count: 0,
            x_min: 0.0,
            x_max: 0.0,
            a: 0.0,
            b: 0.0,
            c: 0.0,
            d: 0.0,
            r: 0.0,
            r2: 0.0,
            mean: 0.0,
            min_val: 0.0,
            max_val: 0.0,
            std_dev: 0.0,
            integral: 0.0,
            curve: Vec::new(),
        }
    }

    /// Format a compact equation / summary string for the graph card or clipboard.
    #[must_use]
    pub fn summary(&self) -> String {
        if !self.valid {
            return self
                .error
                .map_or_else(String::new, |e| e.message().to_string());
        }
        match self.mode {
            AnalysisMode::None => String::new(),
            AnalysisMode::Stats => format!(
                "mean = {:.3}  ·  min = {:.3}  ·  max = {:.3}  ·  σ = {:.3}  (n = {})",
                self.mean, self.min_val, self.max_val, self.std_dev, self.count
            ),
            AnalysisMode::LinReg => format!(
                "y = {:.4}x {}  ·  R² = {:.4}  ·  r = {:.4}  (n = {})",
                self.a,
                fmt_signed(self.b, 4),
                self.r2,
                self.r,
                self.count
            ),
            AnalysisMode::QuadReg => format!(
                "y = {:.4}x² {}x {}  ·  R² = {:.4}  (n = {})",
                self.a,
                fmt_signed(self.b, 4),
                fmt_signed(self.c, 4),
                self.r2,
                self.count
            ),
            AnalysisMode::ExpReg => format!(
                "y = {:.4}·e^({:.4}x)  ·  R² = {:.4}  (n = {})",
                self.a, self.b, self.r2, self.count
            ),
            AnalysisMode::PowerReg => format!(
                "y = {:.4}·x^({:.4})  ·  R² = {:.4}  (n = {})",
                self.a, self.b, self.r2, self.count
            ),
            AnalysisMode::SineReg => format!(
                "y = {:.4}·sin({:.4}x {}) {}  ·  R² = {:.4}  (n = {})",
                self.a,
                self.b,
                fmt_signed(self.c, 4),
                fmt_signed(self.d, 4),
                self.r2,
                self.count
            ),
            AnalysisMode::InverseReg => format!(
                "y = {:.4}/x {}  ·  R² = {:.4}  (n = {})",
                self.a,
                fmt_signed(self.b, 4),
                self.r2,
                self.count
            ),
            AnalysisMode::InverseSquareReg => format!(
                "y = {:.4}/x² {}  ·  R² = {:.4}  (n = {})",
                self.a,
                fmt_signed(self.b, 4),
                self.r2,
                self.count
            ),
            AnalysisMode::Integral => {
                format!("∫ y dx = {:.4}  (n = {})", self.integral, self.count)
            }
        }
    }
}

fn fmt_signed(val: f64, decimals: usize) -> String {
    if val < 0.0 {
        format!("− {:.*}", decimals, val.abs())
    } else {
        format!("+ {:.*}", decimals, val)
    }
}

/// Single-sided magnitude FFT spectrum of a time-domain signal.
#[derive(Debug, Clone)]
pub struct FftResult {
    /// `(frequency_hz, magnitude)` pairs (DC excluded for peak detection, included in bins).
    pub bins: Vec<(f64, f64)>,
    /// Dominant non-DC peak frequency in Hz.
    pub peak_frequency_hz: f64,
    /// Magnitude at the dominant peak.
    pub peak_amplitude: f64,
    /// Effective uniform resampling rate in Hz.
    pub sample_rate_hz: f64,
}

/// Compute an FFT magnitude spectrum from potentially non-uniformly sampled `(t, y)` points.
///
/// Resamples linearly onto a uniform grid of power-of-two length, removes the DC mean, applies a
/// Hann window (with coherent gain compensation), and runs a real-input FFT via `rustfft`.
#[must_use]
pub fn compute_fft(points: &[(f64, f64)]) -> Option<FftResult> {
    if points.len() < 8 {
        return None;
    }
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));

    let t0 = sorted.first()?.0;
    let t1 = sorted.last()?.0;
    let duration = t1 - t0;
    if duration <= 1e-6 {
        return None;
    }

    // Choose power-of-two FFT size near sample count (clamped 16..=8192).
    let n = sorted.len().next_power_of_two().clamp(16, 8192);
    let dt = duration / (n - 1) as f64;
    let fs = 1.0 / dt;

    // Resample via linear interpolation.
    let mut uniform = Vec::with_capacity(n);
    let mut j = 0usize;
    for i in 0..n {
        let t = t0 + i as f64 * dt;
        while j + 1 < sorted.len() && sorted[j + 1].0 < t {
            j += 1;
        }
        let y = if j + 1 >= sorted.len() {
            sorted[sorted.len() - 1].1
        } else {
            let (xa, ya) = sorted[j];
            let (xb, yb) = sorted[j + 1];
            let span = xb - xa;
            if span <= 1e-12 {
                ya
            } else {
                ya + (yb - ya) * ((t - xa) / span).clamp(0.0, 1.0)
            }
        };
        uniform.push(y);
    }

    // Remove DC mean & apply Hann window.
    let mean = uniform.iter().sum::<f64>() / n as f64;
    let mut buffer: Vec<Complex<f64>> = uniform
        .iter()
        .enumerate()
        .map(|(i, &y)| {
            let w = 0.5 * (1.0 - (2.0 * PI * i as f64 / (n - 1) as f64).cos());
            Complex::new((y - mean) * w, 0.0)
        })
        .collect();

    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n);
    fft.process(&mut buffer);

    // Hann window coherent gain = 0.5 -> single-sided amplitude scale = 2 / (0.5 * N) = 4 / N.
    let scale = 4.0 / n as f64;
    let half = n / 2;
    let mut bins = Vec::with_capacity(half + 1);
    let mut peak_freq = 0.0;
    let mut peak_amp = 0.0;

    for (k, c) in buffer.iter().take(half + 1).enumerate() {
        let freq = k as f64 * fs / n as f64;
        let amp = if k == 0 { 0.0 } else { c.norm() * scale };
        if k > 0 && amp > peak_amp {
            peak_amp = amp;
            peak_freq = freq;
        }
        bins.push((freq, amp));
    }

    Some(FftResult {
        bins,
        peak_frequency_hz: peak_freq,
        peak_amplitude: peak_amp,
        sample_rate_hz: fs,
    })
}

/// Run the requested [`AnalysisMode`] on a slice of `(x, y)` data points.
#[must_use]
pub fn compute_analysis(mode: AnalysisMode, points: &[(f64, f64)]) -> AnalysisResult {
    let mut res = AnalysisResult::empty(mode);
    if mode == AnalysisMode::None {
        return res;
    }

    res.count = points.len();
    if points.is_empty() {
        res.error = Some(AnalysisError::TooFewPoints);
        return res;
    }

    res.x_min = points[0].0;
    res.x_max = points[0].0;
    res.min_val = points[0].1;
    res.max_val = points[0].1;
    let mut sum_y = 0.0;
    for &(x, y) in points {
        res.x_min = res.x_min.min(x);
        res.x_max = res.x_max.max(x);
        res.min_val = res.min_val.min(y);
        res.max_val = res.max_val.max(y);
        sum_y += y;
    }
    res.mean = sum_y / points.len() as f64;

    match mode {
        AnalysisMode::None => res,
        AnalysisMode::Stats => {
            let var_sum: f64 = points.iter().map(|&(_, y)| (y - res.mean).powi(2)).sum();
            res.std_dev = if points.len() > 1 {
                (var_sum / (points.len() - 1) as f64).sqrt()
            } else {
                0.0
            };
            res.valid = true;
            res
        }
        AnalysisMode::Integral => {
            if points.len() < 2 {
                res.error = Some(AnalysisError::TooFewPoints);
                return res;
            }
            let mut sorted = points.to_vec();
            sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut area = 0.0;
            for w in sorted.windows(2) {
                area += 0.5 * (w[0].1 + w[1].1) * (w[1].0 - w[0].0);
            }
            res.integral = area;
            res.curve = sorted;
            res.valid = true;
            res
        }
        AnalysisMode::LinReg => fit_linear(points, res),
        AnalysisMode::QuadReg => fit_quadratic(points, res),
        AnalysisMode::ExpReg => fit_exponential(points, res),
        AnalysisMode::PowerReg => fit_power(points, res),
        AnalysisMode::InverseReg => fit_inverse(points, res, 1),
        AnalysisMode::InverseSquareReg => fit_inverse(points, res, 2),
        AnalysisMode::SineReg => fit_sine(points, res),
    }
}

fn fit_linear(points: &[(f64, f64)], mut res: AnalysisResult) -> AnalysisResult {
    if points.len() < 2 {
        res.error = Some(AnalysisError::TooFewPoints);
        return res;
    }
    let x_mean = points.iter().map(|p| p.0).sum::<f64>() / points.len() as f64;
    let mut sxx = 0.0;
    let mut sxy = 0.0;
    let mut syy = 0.0;
    for &(x, y) in points {
        let dx = x - x_mean;
        let dy = y - res.mean;
        sxx += dx * dx;
        sxy += dx * dy;
        syy += dy * dy;
    }
    if sxx <= 1e-15 {
        res.error = Some(AnalysisError::Singular);
        return res;
    }
    res.a = sxy / sxx;
    res.b = res.mean - res.a * x_mean;
    res.r = if syy <= 1e-15 {
        0.0
    } else {
        (sxy / (sxx * syy).sqrt()).clamp(-1.0, 1.0)
    };
    res.r2 = compute_r2(points, |x| res.a * x + res.b);
    res.curve = vec![
        (res.x_min, res.a * res.x_min + res.b),
        (res.x_max, res.a * res.x_max + res.b),
    ];
    res.valid = true;
    res
}

fn fit_quadratic(points: &[(f64, f64)], mut res: AnalysisResult) -> AnalysisResult {
    if points.len() < 3 {
        res.error = Some(AnalysisError::TooFewPoints);
        return res;
    }
    let x_mean = points.iter().map(|p| p.0).sum::<f64>() / points.len() as f64;
    let s0 = points.len() as f64;
    let (mut s1, mut s2, mut s3, mut s4) = (0.0, 0.0, 0.0, 0.0);
    let (mut t0, mut t1, mut t2) = (0.0, 0.0, 0.0);
    for &(x, y) in points {
        let u = x - x_mean;
        let u2 = u * u;
        s1 += u;
        s2 += u2;
        s3 += u2 * u;
        s4 += u2 * u2;
        t0 += y;
        t1 += u * y;
        t2 += u2 * y;
    }
    let mut mat = [[s4, s3, s2, t2], [s3, s2, s1, t1], [s2, s1, s0, t0]];
    let Some([alpha, beta, gamma]) = solve_3x3(&mut mat) else {
        res.error = Some(AnalysisError::Singular);
        return res;
    };
    res.a = alpha;
    res.b = beta - 2.0 * alpha * x_mean;
    res.c = alpha * x_mean * x_mean - beta * x_mean + gamma;
    res.r2 = compute_r2(points, |x| (res.a * x + res.b) * x + res.c);
    res.curve = sample_curve(res.x_min, res.x_max, 96, |x| {
        (res.a * x + res.b) * x + res.c
    });
    res.valid = true;
    res
}

fn fit_exponential(points: &[(f64, f64)], mut res: AnalysisResult) -> AnalysisResult {
    let pos: Vec<(f64, f64)> = points.iter().copied().filter(|p| p.1 > 0.0).collect();
    if pos.len() < 2 {
        res.error = Some(AnalysisError::NeedPositiveY);
        return res;
    }
    let x_mean = pos.iter().map(|p| p.0).sum::<f64>() / pos.len() as f64;
    let lny_mean = pos.iter().map(|p| p.1.ln()).sum::<f64>() / pos.len() as f64;
    let (mut sxx, mut sxy) = (0.0, 0.0);
    for &(x, y) in &pos {
        let dx = x - x_mean;
        let dy = y.ln() - lny_mean;
        sxx += dx * dx;
        sxy += dx * dy;
    }
    if sxx <= 1e-15 {
        res.error = Some(AnalysisError::Singular);
        return res;
    }
    res.b = sxy / sxx;
    res.a = (lny_mean - res.b * x_mean).exp();
    res.count = pos.len();
    res.r2 = compute_r2(&pos, |x| res.a * (res.b * x).exp());
    res.curve = sample_curve(res.x_min, res.x_max, 96, |x| res.a * (res.b * x).exp());
    res.valid = true;
    res
}

fn fit_power(points: &[(f64, f64)], mut res: AnalysisResult) -> AnalysisResult {
    let pos: Vec<(f64, f64)> = points
        .iter()
        .copied()
        .filter(|p| p.0 > 0.0 && p.1 > 0.0)
        .collect();
    if pos.len() < 2 {
        res.error = Some(AnalysisError::NeedPositiveXY);
        return res;
    }
    let lnx_mean = pos.iter().map(|p| p.0.ln()).sum::<f64>() / pos.len() as f64;
    let lny_mean = pos.iter().map(|p| p.1.ln()).sum::<f64>() / pos.len() as f64;
    let (mut sxx, mut sxy) = (0.0, 0.0);
    for &(x, y) in &pos {
        let dx = x.ln() - lnx_mean;
        let dy = y.ln() - lny_mean;
        sxx += dx * dx;
        sxy += dx * dy;
    }
    if sxx <= 1e-15 {
        res.error = Some(AnalysisError::Singular);
        return res;
    }
    res.b = sxy / sxx;
    res.a = (lny_mean - res.b * lnx_mean).exp();
    res.count = pos.len();
    res.r2 = compute_r2(&pos, |x| res.a * x.powf(res.b));
    let min_pos_x = pos
        .iter()
        .map(|p| p.0)
        .fold(f64::INFINITY, f64::min)
        .max(1e-6);
    res.curve = sample_curve(min_pos_x, res.x_max, 96, |x| res.a * x.powf(res.b));
    res.valid = true;
    res
}

fn fit_inverse(points: &[(f64, f64)], mut res: AnalysisResult, power: i32) -> AnalysisResult {
    let valid_pts: Vec<(f64, f64)> = points
        .iter()
        .copied()
        .filter(|p| p.0.abs() > 1e-9)
        .collect();
    if valid_pts.len() < 2 {
        res.error = Some(AnalysisError::NeedNonZeroX);
        return res;
    }
    let transformed: Vec<(f64, f64)> = valid_pts
        .iter()
        .map(|&(x, y)| (1.0 / x.powi(power), y))
        .collect();
    let u_mean = transformed.iter().map(|p| p.0).sum::<f64>() / transformed.len() as f64;
    let y_mean = transformed.iter().map(|p| p.1).sum::<f64>() / transformed.len() as f64;
    let (mut suu, mut suy) = (0.0, 0.0);
    for &(u, y) in &transformed {
        let du = u - u_mean;
        let dy = y - y_mean;
        suu += du * du;
        suy += du * dy;
    }
    if suu <= 1e-15 {
        res.error = Some(AnalysisError::Singular);
        return res;
    }
    res.a = suy / suu;
    res.b = y_mean - res.a * u_mean;
    res.count = valid_pts.len();
    res.r2 = compute_r2(&valid_pts, |x| res.a / x.powi(power) + res.b);

    // Avoid crossing x = 0 pole when plotting the fitted curve.
    let (x0, x1) = if res.x_min <= 0.0 && res.x_max > 0.0 {
        let min_pos = valid_pts
            .iter()
            .filter(|p| p.0 > 0.0)
            .map(|p| p.0)
            .fold(f64::INFINITY, f64::min);
        if min_pos.is_finite() {
            (min_pos.max(1e-6), res.x_max)
        } else {
            (res.x_min, res.x_max)
        }
    } else {
        (res.x_min, res.x_max)
    };

    res.curve = sample_curve(x0, x1, 96, |x| res.a / x.powi(power) + res.b);
    res.valid = true;
    res
}

/// Fit `y = a * sin(b * x + c) + d` via FFT frequency seeding + Levenberg–Marquardt refinement.
fn fit_sine(points: &[(f64, f64)], mut res: AnalysisResult) -> AnalysisResult {
    if points.len() < 4 {
        res.error = Some(AnalysisError::TooFewPoints);
        return res;
    }
    let span = res.x_max - res.x_min;
    if span <= 1e-12 {
        res.error = Some(AnalysisError::Singular);
        return res;
    }

    // Seed angular frequency b from FFT (or 1 cycle across span as fallback).
    let mut b = compute_fft(points)
        .filter(|f| f.peak_frequency_hz > 1e-6)
        .map_or(2.0 * PI / span, |f| 2.0 * PI * f.peak_frequency_hz);

    // Given b, solve linear least squares for y = A*sin(b*x) + B*cos(b*x) + d.
    let Some((mut a, mut c, mut d)) = solve_linear_sine_phase(points, b) else {
        res.error = Some(AnalysisError::Singular);
        return res;
    };

    // Refine [a, b, c, d] with Levenberg-Marquardt (up to 40 iterations).
    let mut params = [a, b, c, d];
    let mut lambda = 1e-2;
    let mut cost = sine_sse(points, params);

    for _ in 0..40 {
        let mut jtj = [[0.0f64; 4]; 4];
        let mut jtr = [0.0f64; 4];

        for &(x, y) in points {
            let phase = params[1] * x + params[2];
            let s = phase.sin();
            let co = phase.cos();
            let pred = params[0] * s + params[3];
            let r = y - pred;
            let jac = [s, params[0] * co * x, params[0] * co, 1.0];
            for row in 0..4 {
                jtr[row] += jac[row] * r;
                for col in 0..4 {
                    jtj[row][col] += jac[row] * jac[col];
                }
            }
        }
        for (i, row) in jtj.iter_mut().enumerate() {
            row[i] += lambda * (row[i].max(1e-6));
        }

        let Some(delta) = solve_4x4(jtj, jtr) else {
            lambda *= 10.0;
            continue;
        };
        let candidate = [
            params[0] + delta[0],
            params[1] + delta[1],
            params[2] + delta[2],
            params[3] + delta[3],
        ];
        let new_cost = sine_sse(points, candidate);
        if new_cost < cost {
            let improvement = (cost - new_cost) / cost.max(1e-12);
            params = candidate;
            cost = new_cost;
            lambda = (lambda * 0.3).max(1e-9);
            if improvement < 1e-10 {
                break;
            }
        } else {
            lambda *= 10.0;
            if lambda > 1e10 {
                break;
            }
        }
    }

    a = params[0];
    b = params[1];
    c = params[2];
    d = params[3];

    // Normalize to positive amplitude & positive frequency for cleaner presentation.
    if b < 0.0 {
        b = -b;
        c = PI - c;
    }
    if a < 0.0 {
        a = -a;
        c += PI;
    }
    c = (c + PI).rem_euclid(2.0 * PI) - PI;

    res.a = a;
    res.b = b;
    res.c = c;
    res.d = d;
    res.r2 = compute_r2(points, |x| a * (b * x + c).sin() + d);
    res.curve = sample_curve(res.x_min, res.x_max, 140, |x| a * (b * x + c).sin() + d);
    res.valid = true;
    res
}

fn solve_linear_sine_phase(points: &[(f64, f64)], b: f64) -> Option<(f64, f64, f64)> {
    // Solve y = u*sin(b*x) + v*cos(b*x) + d via 3x3 normal equations.
    let mut m = [[0.0f64; 4]; 3];
    for &(x, y) in points {
        let s = (b * x).sin();
        let co = (b * x).cos();
        let row = [s, co, 1.0];
        for r in 0..3 {
            for col in 0..3 {
                m[r][col] += row[r] * row[col];
            }
            m[r][3] += row[r] * y;
        }
    }
    let [u, v, d] = solve_3x3(&mut m)?;
    let amp = u.hypot(v);
    let phase = v.atan2(u);
    Some((amp, phase, d))
}

fn sine_sse(points: &[(f64, f64)], p: [f64; 4]) -> f64 {
    points
        .iter()
        .map(|&(x, y)| {
            let err = y - (p[0] * (p[1] * x + p[2]).sin() + p[3]);
            err * err
        })
        .sum()
}

fn sample_curve(x0: f64, x1: f64, steps: usize, f: impl Fn(f64) -> f64) -> Vec<(f64, f64)> {
    let mut curve = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let x = x0 + (x1 - x0) * (i as f64 / steps as f64);
        let y = f(x);
        if y.is_finite() {
            curve.push((x, y));
        }
    }
    curve
}

fn compute_r2(pts: &[(f64, f64)], predict: impl Fn(f64) -> f64) -> f64 {
    if pts.is_empty() {
        return 0.0;
    }
    let y_mean = pts.iter().map(|p| p.1).sum::<f64>() / pts.len() as f64;
    let mut ss_tot = 0.0;
    let mut ss_res = 0.0;
    for &(x, y) in pts {
        ss_tot += (y - y_mean).powi(2);
        ss_res += (y - predict(x)).powi(2);
    }
    if ss_tot <= 1e-15 {
        if ss_res <= 1e-12 { 1.0 } else { 0.0 }
    } else {
        (1.0 - ss_res / ss_tot).clamp(0.0, 1.0)
    }
}

fn solve_3x3(m: &mut [[f64; 4]; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut pivot = col;
        for row in (col + 1)..3 {
            if m[row][col].abs() > m[pivot][col].abs() {
                pivot = row;
            }
        }
        if m[pivot][col].abs() < 1e-14 {
            return None;
        }
        m.swap(col, pivot);
        for row in (col + 1)..3 {
            let factor = m[row][col] / m[col][col];
            #[allow(clippy::needless_range_loop)]
            for k in col..4 {
                m[row][k] -= factor * m[col][k];
            }
        }
    }
    let mut out = [0.0; 3];
    for row in (0..3).rev() {
        let mut sum = m[row][3];
        for k in (row + 1)..3 {
            sum -= m[row][k] * out[k];
        }
        out[row] = sum / m[row][row];
    }
    if out.iter().all(|v| v.is_finite()) {
        Some(out)
    } else {
        None
    }
}

fn solve_4x4(mut a: [[f64; 4]; 4], mut b: [f64; 4]) -> Option<[f64; 4]> {
    for col in 0..4 {
        let mut pivot = col;
        for row in (col + 1)..4 {
            if a[row][col].abs() > a[pivot][col].abs() {
                pivot = row;
            }
        }
        if a[pivot][col].abs() < 1e-14 {
            return None;
        }
        a.swap(col, pivot);
        b.swap(col, pivot);
        for row in (col + 1)..4 {
            let factor = a[row][col] / a[col][col];
            #[allow(clippy::needless_range_loop)]
            for k in col..4 {
                a[row][k] -= factor * a[col][k];
            }
            b[row] -= factor * b[col];
        }
    }
    let mut x = [0.0; 4];
    for row in (0..4).rev() {
        let mut sum = b[row];
        for k in (row + 1)..4 {
            sum -= a[row][k] * x[k];
        }
        x[row] = sum / a[row][row];
    }
    if x.iter().all(|v| v.is_finite()) {
        Some(x)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regressions_recover_exact_parameters() {
        // LinReg: y = 2.5x - 1.2
        let lin_pts: Vec<(f64, f64)> = (0..10).map(|i| (i as f64, 2.5 * i as f64 - 1.2)).collect();
        let lin = compute_analysis(AnalysisMode::LinReg, &lin_pts);
        assert!(lin.valid);
        assert!((lin.a - 2.5).abs() < 1e-9);
        assert!((lin.b - (-1.2)).abs() < 1e-9);
        assert!((lin.r2 - 1.0).abs() < 1e-9);

        // QuadReg: y = -0.4x^2 + 2.4x + 0.2
        let quad_pts: Vec<(f64, f64)> = (0..20)
            .map(|i| {
                let x = i as f64 * 0.25;
                (x, -0.4 * x * x + 2.4 * x + 0.2)
            })
            .collect();
        let quad = compute_analysis(AnalysisMode::QuadReg, &quad_pts);
        assert!(quad.valid);
        assert!((quad.a - (-0.4)).abs() < 1e-8);
        assert!((quad.b - 2.4).abs() < 1e-8);
        assert!((quad.c - 0.2).abs() < 1e-8);

        // InverseReg: y = 12/x + 3
        let inv_pts: Vec<(f64, f64)> = (1..15).map(|i| (i as f64, 12.0 / i as f64 + 3.0)).collect();
        let inv = compute_analysis(AnalysisMode::InverseReg, &inv_pts);
        assert!(inv.valid);
        assert!((inv.a - 12.0).abs() < 1e-8);
        assert!((inv.b - 3.0).abs() < 1e-8);

        // SineReg: y = 1.5 * sin(2*pi*0.8*x + 0.4) + 2.0
        let w = 2.0 * PI * 0.8;
        let sin_pts: Vec<(f64, f64)> = (0..120)
            .map(|i| {
                let x = i as f64 * 0.05;
                (x, 1.5 * (w * x + 0.4).sin() + 2.0)
            })
            .collect();
        let sin_fit = compute_analysis(AnalysisMode::SineReg, &sin_pts);
        assert!(sin_fit.valid);
        assert!((sin_fit.a - 1.5).abs() < 0.02, "a={}", sin_fit.a);
        assert!((sin_fit.b - w).abs() < 0.02, "b={}", sin_fit.b);
        assert!((sin_fit.d - 2.0).abs() < 0.02, "d={}", sin_fit.d);
        assert!(sin_fit.r2 > 0.999);
    }

    #[test]
    fn fft_detects_dominant_frequency() {
        // 2.5 Hz sinusoid sampled at ~40 Hz for 4 seconds.
        let pts: Vec<(f64, f64)> = (0..160)
            .map(|i| {
                let t = i as f64 * 0.025;
                (t, 3.0 * (2.0 * PI * 2.5 * t).sin() + 1.0)
            })
            .collect();
        let fft = compute_fft(&pts).unwrap();
        assert!(
            (fft.peak_frequency_hz - 2.5).abs() < 0.25,
            "peak={} Hz",
            fft.peak_frequency_hz
        );
    }
}
