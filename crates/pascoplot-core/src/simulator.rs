//! Built-in simulated PASCO sensors and TI-84 custom function waveforms.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::mathexpr::MathExpr;
use crate::session::{MeasurementSpec, SensorState};

/// Built-in simulated PASCO sensor types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SimSensorKind {
    /// Wireless Motion Sensor (`Distance (m)` -> derived Velocity & Acceleration).
    Motion,
    /// Wireless Smart Cart (`Position`, `Velocity`, `Acceleration`, `Force`).
    SmartCart,
    /// Wireless Force Sensor (`Force (N)`).
    Force,
    /// Wireless Temperature Sensor (`Temperature (°C)`).
    Temperature,
    /// Wireless Voltage Sensor (`Voltage (V)`).
    Voltage,
}

impl SimSensorKind {
    /// All standard simulated sensor presets for dialogs.
    pub const ALL: [Self; 5] = [
        Self::Motion,
        Self::SmartCart,
        Self::Force,
        Self::Temperature,
        Self::Voltage,
    ];

    /// Parse a CLI token such as `"motion"`, `"smart_cart"`, `"force"`, `"temperature"`, `"voltage"`.
    #[must_use]
    pub fn from_cli(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "motion" => Some(Self::Motion),
            "smart_cart" | "smartcart" | "cart" => Some(Self::SmartCart),
            "force" => Some(Self::Force),
            "temperature" | "temp" => Some(Self::Temperature),
            "voltage" | "volt" => Some(Self::Voltage),
            _ => None,
        }
    }

    /// Short internal key.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Motion => "motion",
            Self::SmartCart => "smart_cart",
            Self::Force => "force",
            Self::Temperature => "temperature",
            Self::Voltage => "voltage",
        }
    }

    /// Display label in the "Add Simulated Sensor" modal.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Motion => "Wireless Motion Sensor",
            Self::SmartCart => "Wireless Smart Cart",
            Self::Force => "Wireless Force Sensor",
            Self::Temperature => "Wireless Temperature Sensor",
            Self::Voltage => "Wireless Voltage Sensor",
        }
    }

    /// Measurements exposed by this simulated sensor.
    #[must_use]
    pub fn measurements(self) -> Vec<MeasurementSpec> {
        match self {
            Self::Motion => vec![MeasurementSpec::new("Distance", "m")],
            Self::SmartCart => vec![
                MeasurementSpec::new("Position", "m"),
                MeasurementSpec::new("Velocity", "m/s"),
                MeasurementSpec::new("Acceleration", "m/s²"),
                MeasurementSpec::new("Force", "N"),
            ],
            Self::Force => vec![MeasurementSpec::new("Force", "N")],
            Self::Temperature => vec![MeasurementSpec::new("Temperature", "°C")],
            Self::Voltage => vec![MeasurementSpec::new("Voltage", "V")],
        }
    }

    /// Default sensor display name for 1-based instance number `num`.
    #[must_use]
    pub fn default_name(self, num: usize) -> String {
        match self {
            Self::Motion => format!("Motion Sensor {num}"),
            Self::SmartCart => format!("Smart Cart {num}"),
            Self::Force => format!("Force Sensor {num}"),
            Self::Temperature => format!("Temperature {num}"),
            Self::Voltage => format!("Voltage {num}"),
        }
    }
}

/// Evaluate all connected simulated sensors at timestamp `t` (seconds), returning `<sensor_id>:<meas> -> value`.
///
/// Each sensor models a realistic classroom physics experiment with subtle, deterministic sensor
/// noise and quantization so curve fits, smoothing filters, triggers, integrals, and FFT behave
/// like real PASCO wireless hardware.
#[must_use]
pub fn evaluate_simulated_sensors(
    sensors: &[SensorState],
    compiled_customs: &HashMap<String, MathExpr>,
    t: f64,
) -> HashMap<String, f64> {
    let mut values = HashMap::new();
    for s in sensors {
        if !s.connected || !s.simulated {
            continue;
        }
        let v = s.sim_variant;
        let base_seed = seed_from_str(&s.id);
        match s.sim_type.as_deref() {
            Some("motion") => {
                let d = match v % 3 {
                    0 => sim_motion_inclined_ramp(t),
                    1 => sim_motion_bouncing_ball(t),
                    _ => sim_motion_damped_pendulum(t, v / 3),
                };
                // Ultrasonic rangefinder jitter (~±2.2 mm) & 0.5 mm quantization
                let noisy = (d + sensor_noise(t, base_seed ^ 0x11, 0.0022)).max(0.0);
                values.insert(format!("{}:Distance", s.id), quantize(noisy, 0.0005));
            }
            Some("smart_cart") => {
                let (pos, vel, acc, force) = if v % 2 == 0 {
                    sim_smart_cart_bumper_collision(t)
                } else {
                    sim_smart_cart_spring_shm(t, v / 2)
                };
                // Realistic per-channel noise: optical encoder is clean; MEMS accel is noisier.
                let pos_n = quantize(pos + sensor_noise(t, base_seed ^ 0x21, 0.0004), 0.0002);
                let vel_n = quantize(vel + sensor_noise(t, base_seed ^ 0x22, 0.004), 0.001);
                let acc_n = quantize(acc + sensor_noise(t, base_seed ^ 0x23, 0.08), 0.01);
                let force_n = quantize(force + sensor_noise(t, base_seed ^ 0x24, 0.025), 0.005);
                values.insert(format!("{}:Position", s.id), pos_n);
                values.insert(format!("{}:Velocity", s.id), vel_n);
                values.insert(format!("{}:Acceleration", s.id), acc_n);
                values.insert(format!("{}:Force", s.id), force_n);
            }
            Some("force") => {
                let f = if v % 2 == 0 {
                    sim_force_friction_pull(t)
                } else {
                    sim_force_hanging_spring(t, v / 2)
                };
                let noisy = quantize(f + sensor_noise(t, base_seed ^ 0x31, 0.025), 0.005);
                values.insert(format!("{}:Force", s.id), noisy);
            }
            Some("temperature") => {
                let temp = if v % 2 == 0 {
                    sim_temp_hot_water_cooling(t, v / 2)
                } else {
                    sim_temp_ice_bath_immersion(t)
                };
                let noisy = quantize(temp + sensor_noise(t, base_seed ^ 0x41, 0.04), 0.01);
                values.insert(format!("{}:Temperature", s.id), noisy);
            }
            Some("voltage") => {
                let volt = if v % 2 == 0 {
                    sim_voltage_rc_cycle(t)
                } else {
                    sim_voltage_multi_harmonic_rlc(t, v / 2)
                };
                // Slight ADC noise + faint 50 Hz mains pickup
                let hum = 0.008 * (2.0 * std::f64::consts::PI * 50.0 * t).sin();
                let noisy = quantize(volt + hum + sensor_noise(t, base_seed ^ 0x51, 0.012), 0.001);
                values.insert(format!("{}:Voltage", s.id), noisy);
            }
            Some("custom") => {
                if let Some(expr) = compiled_customs.get(&s.id)
                    && let Some(first_meas) = s.measurements.first()
                {
                    let y = expr.evaluate(t);
                    if y.is_finite() {
                        values.insert(format!("{}:{}", s.id, first_meas.name), y);
                    }
                }
            }
            _ => {}
        }
    }
    values
}

/// Cart resting at the bottom of an inclined track, pushed smoothly up the ramp, coasting freely
/// under `g sin(θ) ≈ 1.14 m/s²` (parabolic arc), and caught softly back at the bottom.
fn sim_motion_inclined_ramp(t: f64) -> f64 {
    let tau = t.rem_euclid(5.0);
    let x0 = 0.22;
    let t_push_start = 0.40;
    let t_push_dur = 0.30;
    let t_push_end = t_push_start + t_push_dur; // 0.70 s
    let v_launch = 1.65; // m/s
    let a_ramp = -1.14; // m/s^2 (~6.7 deg track)

    // Position at end of sin^2 push pulse
    let x_push_end = x0 + 0.5 * v_launch * t_push_dur; // 0.4675 m
    // Free-roll time back to x_push_end: v_launch * dt + 0.5 * a_ramp * dt^2 = 0 -> dt = -2*v/a
    let t_free_dur = -2.0 * v_launch / a_ramp; // ~2.8947 s
    let t_free_end = t_push_end + t_free_dur; // ~3.5947 s
    let t_catch_dur = 0.30;
    let t_catch_end = t_free_end + t_catch_dur; // ~3.8947 s

    if tau < t_push_start {
        x0
    } else if tau < t_push_end {
        let u = (tau - t_push_start) / t_push_dur;
        x0 + v_launch
            * t_push_dur
            * (0.5 * u * u
                + ((2.0 * std::f64::consts::PI * u).cos() - 1.0)
                    / (4.0 * std::f64::consts::PI * std::f64::consts::PI))
    } else if tau < t_free_end {
        let dt = tau - t_push_end;
        x_push_end + v_launch * dt + 0.5 * a_ramp * dt * dt
    } else if tau < t_catch_end {
        // Symmetric smooth catch decelerating from -v_launch back to 0 at x0
        let u = (tau - t_free_end) / t_catch_dur;
        let dv = v_launch;
        x_push_end - v_launch * (u * t_catch_dur)
            + dv * t_catch_dur
                * (0.5 * u * u
                    + ((2.0 * std::f64::consts::PI * u).cos() - 1.0)
                        / (4.0 * std::f64::consts::PI * std::f64::consts::PI))
    } else {
        x0
    }
}

/// Ball dropped from `1.40 m` under Earth gravity (`9.81 m/s²`) bouncing repeatedly with
/// coefficient of restitution `e = 0.78`.
fn sim_motion_bouncing_ball(t: f64) -> f64 {
    let tau = t.rem_euclid(5.0);
    let g = 9.81;
    let h0 = 1.40;
    let e = 0.78;
    let t_drop = 0.30;

    if tau <= t_drop {
        return h0;
    }

    let elapsed = tau - t_drop;
    let t_first_hit = (2.0 * h0 / g).sqrt(); // ~0.534 s
    if elapsed < t_first_hit {
        return (h0 - 0.5 * g * elapsed * elapsed).max(0.0);
    }

    let mut bounce_start = t_first_hit;
    let mut v_up = e * (2.0 * g * h0).sqrt();
    for _ in 0..16 {
        let flight = 2.0 * v_up / g;
        if flight < 0.03 {
            return 0.0;
        }
        if elapsed <= bounce_start + flight {
            let dt = elapsed - bounce_start;
            return (v_up * dt - 0.5 * g * dt * dt).max(0.0);
        }
        bounce_start += flight;
        v_up *= e;
    }
    0.0
}

/// Damped pendulum / oscillating mass measured by an ultrasonic motion sensor (`f ≈ 0.65 Hz`).
fn sim_motion_damped_pendulum(t: f64, extra: usize) -> f64 {
    let freq = 0.65 + 0.12 * (extra as f64);
    let w = 2.0 * std::f64::consts::PI * freq;
    0.85 + 0.38 * (-0.16 * t).exp() * (w * t).cos()
}

/// Smart Cart (`m = 0.25 kg`): brief rest -> hand push -> coasting with light rolling friction ->
/// elastic magnetic bumper collision (sharp Force/Accel impulse, Velocity reversal) -> rebound
/// coast -> soft catch. All four channels are physically self-consistent.
fn sim_smart_cart_bumper_collision(t: f64) -> (f64, f64, f64, f64) {
    let tau = t.rem_euclid(5.0);
    let m = 0.25; // Real PASCO Smart Cart mass (250 g)
    let x0 = 0.15;

    // Phase 1: hand push (0.35..0.65 s), dv = +0.90 m/s
    let t1_start = 0.35;
    let t1_dur = 0.30;
    let dv1 = 0.90;
    let t1_end = t1_start + t1_dur; // 0.65
    let x1 = x0 + 0.5 * dv1 * t1_dur; // 0.285
    let v1 = dv1;

    // Phase 2: coast with rolling friction (0.65..1.85 s)
    let t2_dur = 1.20;
    let a_fric = -0.05;
    let t2_end = t1_end + t2_dur; // 1.85
    let v2 = v1 + a_fric * t2_dur; // 0.84
    let x2 = x1 + v1 * t2_dur + 0.5 * a_fric * t2_dur * t2_dur; // 1.329

    // Phase 3: elastic magnetic bumper collision (1.85..2.09 s), v: +0.84 -> -0.76 (dv = -1.60)
    let t3_dur = 0.24;
    let dv3 = -1.60;
    let t3_end = t2_end + t3_dur; // 2.09
    let v3 = v2 + dv3; // -0.76
    let x3 = x2 + v2 * t3_dur + 0.5 * dv3 * t3_dur; // 1.3386

    // Phase 4: rebound coast with friction opposing negative velocity (2.09..3.65 s)
    let t4_dur = 1.56;
    let a_fric_rev = 0.05;
    let t4_end = t3_end + t4_dur; // 3.65
    let v4 = v3 + a_fric_rev * t4_dur; // -0.682
    let x4 = x3 + v3 * t4_dur + 0.5 * a_fric_rev * t4_dur * t4_dur; // 0.21384

    // Phase 5: smooth hand catch bringing cart to rest (3.65..3.95 s)
    let t5_dur = 0.30;
    let dv5 = -v4; // +0.682
    let t5_end = t4_end + t5_dur; // 3.95
    let x5 = x4 + v4 * t5_dur + 0.5 * dv5 * t5_dur; // 0.11154

    if tau < t1_start {
        (x0, 0.0, 0.0, 0.0)
    } else if tau < t1_end {
        let (x, v, a) = sin2_impulse(tau - t1_start, t1_dur, x0, 0.0, dv1);
        (x, v, a, m * a)
    } else if tau < t2_end {
        let dt = tau - t1_end;
        let v = v1 + a_fric * dt;
        let x = x1 + v1 * dt + 0.5 * a_fric * dt * dt;
        (x, v, a_fric, 0.0)
    } else if tau < t3_end {
        let (x, v, a) = sin2_impulse(tau - t2_end, t3_dur, x2, v2, dv3);
        (x, v, a, m * a)
    } else if tau < t4_end {
        let dt = tau - t3_end;
        let v = v3 + a_fric_rev * dt;
        let x = x3 + v3 * dt + 0.5 * a_fric_rev * dt * dt;
        (x, v, a_fric_rev, 0.0)
    } else if tau < t5_end {
        let (x, v, a) = sin2_impulse(tau - t4_end, t5_dur, x4, v4, dv5);
        (x, v, a, m * a)
    } else {
        (x5, 0.0, 0.0, 0.0)
    }
}

/// Exact `C¹` kinematics for a `sin²(π u)` acceleration pulse of duration `dur` producing velocity
/// change `dv` from initial `(x_start, v_start)`.
fn sin2_impulse(dt: f64, dur: f64, x_start: f64, v_start: f64, dv: f64) -> (f64, f64, f64) {
    let u = (dt / dur).clamp(0.0, 1.0);
    let two_pi = 2.0 * std::f64::consts::PI;
    let a_peak = 2.0 * dv / dur;
    let s = (std::f64::consts::PI * u).sin();
    let a = a_peak * s * s;
    let v = v_start + dv * (u - (two_pi * u).sin() / two_pi);
    let x = x_start
        + v_start * (u * dur)
        + dv * dur * (0.5 * u * u + ((two_pi * u).cos() - 1.0) / (two_pi * two_pi));
    (x, v, a)
}

/// Smart Cart (`m = 0.25 kg`) attached to track springs (`k ≈ 4.2 N/m`) undergoing damped harmonic
/// oscillation—`Force vs Position` gives Hooke's law slope `-k`.
fn sim_smart_cart_spring_shm(t: f64, extra: usize) -> (f64, f64, f64, f64) {
    let m = 0.25;
    let k = 4.2 + 0.8 * (extra as f64);
    let gamma = 0.14;
    let w0_sq = k / m;
    let wd = (w0_sq - gamma * gamma).max(0.5).sqrt();
    let amp = 0.28;
    let x_eq = 0.60;

    let env = (-gamma * t).exp();
    let c = (wd * t).cos();
    let s = (wd * t).sin();

    let dx = amp * env * c;
    let v = -amp * env * (gamma * c + wd * s);
    let a = amp * env * ((gamma * gamma - wd * wd) * c + 2.0 * gamma * wd * s);
    let force = -k * dx;
    (x_eq + dx, v, a, force)
}

/// Classic static-to-kinetic friction pull: force ramps up to static peak `F_s ≈ 4.4 N`, breaks
/// free to kinetic plateau `F_k ≈ 2.75 N` with mild stick-slip ripple, then drops to zero.
fn sim_force_friction_pull(t: f64) -> f64 {
    let tau = t.rem_euclid(5.0);
    let f_static = 4.40;
    let f_kinetic = 2.75;

    if tau < 0.45 {
        0.0
    } else if tau < 1.75 {
        // Elastic string/load-cell loading up to breakaway peak
        let u = (tau - 0.45) / 1.30;
        f_static * u.powf(1.15)
    } else if tau < 1.85 {
        // Sudden slip drop from static peak to kinetic friction
        let u = (tau - 1.75) / 0.10;
        let smooth = 0.5 - 0.5 * (std::f64::consts::PI * u).cos();
        f_static + (f_kinetic - f_static) * smooth
    } else if tau < 3.85 {
        // Kinetic sliding plateau with realistic stick-slip vibration
        let dt = tau - 1.85;
        let slip = 0.13 * (2.0 * std::f64::consts::PI * 6.5 * dt).sin()
            + 0.06 * (2.0 * std::f64::consts::PI * 11.3 * dt + 0.7).sin();
        f_kinetic + slip
    } else if tau < 4.10 {
        let u = (tau - 3.85) / 0.25;
        f_kinetic * (1.0 - u)
    } else {
        0.0
    }
}

/// Hanging 500 g mass oscillating on a spring (`mg = 4.905 N`, `f ≈ 1.15 Hz`).
fn sim_force_hanging_spring(t: f64, extra: usize) -> f64 {
    let freq = 1.15 + 0.20 * (extra as f64);
    let w = 2.0 * std::f64::consts::PI * freq;
    4.905 + 1.85 * (-0.10 * t).exp() * (w * t).cos()
}

/// Stainless-steel temperature probe dipped from room air (`22.4 °C`) into hot water (`82 °C`)
/// showing realistic probe thermal response lag followed by Newton's Law of Cooling.
fn sim_temp_hot_water_cooling(t: f64, extra: usize) -> f64 {
    let t_amb = 22.4;
    let t_dip = 0.40;
    if t <= t_dip {
        return t_amb;
    }
    let dt = t - t_dip;
    let delta0 = 60.0 - 5.0 * ((extra % 3) as f64);
    let k_cool = 0.085 / (1.0 + 0.35 * (extra as f64));
    let tau_probe = 0.55;
    // Exact 1st-order probe response tracking exponentially cooling water
    let water = t_amb + delta0 * (-k_cool * dt).exp();
    let probe_lag = (1.0 - (-dt / tau_probe).exp()).clamp(0.0, 1.0);
    t_amb + (water - t_amb) * probe_lag
}

/// Temperature probe dipped from room air (`22.4 °C`) into an ice-water bath (`0.4 °C`).
fn sim_temp_ice_bath_immersion(t: f64) -> f64 {
    let t_amb = 22.4;
    let t_ice = 0.4;
    let t_dip = 0.40;
    if t <= t_dip {
        return t_amb;
    }
    let dt = t - t_dip;
    let stir = 0.08 * (1.9 * dt).sin() * (-0.25 * dt).exp();
    t_ice + (t_amb - t_ice) * (-dt / 0.75).exp() + stir
}

/// RC circuit charging (`0..2.5 s`) and discharging (`2.5..5.0 s`) with `V₀ = 5.0 V`, `RC = 0.65 s`.
fn sim_voltage_rc_cycle(t: f64) -> f64 {
    let tau = t.rem_euclid(5.0);
    let v0 = 5.0_f64;
    let rc = 0.65_f64;
    let half = 2.5_f64;
    let v_mid = v0 * (1.0 - (-half / rc).exp());
    if tau < half {
        v0 * (1.0 - (-tau / rc).exp())
    } else {
        v_mid * (-(tau - half) / rc).exp()
    }
}

/// Multi-harmonic lightly damped AC/RLC voltage signal with 3 distinct peaks below 5 Hz Nyquist
/// (`1.2 Hz`, `2.4 Hz`, `3.6 Hz`) so FFT clearly resolves multiple harmonics even at 10 Hz sampling.
fn sim_voltage_multi_harmonic_rlc(t: f64, extra: usize) -> f64 {
    let f1 = 1.2 + 0.15 * ((extra % 2) as f64);
    let two_pi = 2.0 * std::f64::consts::PI;
    let env = (-0.07 * t).exp();
    env * (3.0 * (two_pi * f1 * t).sin()
        + 0.65 * (two_pi * 2.0 * f1 * t + 0.4).sin()
        + 1.15 * (two_pi * 3.0 * f1 * t + 1.1).sin())
}

/// Deterministic Gaussian-like sensor noise (`mean ≈ 0`, `std_dev ≈ sigma`, bounded within `±3σ`)
/// keyed by millisecond timestamp bucket and channel seed.
fn sensor_noise(t: f64, seed: u64, sigma: f64) -> f64 {
    let bucket = (t * 1000.0).round() as i64 as u64;
    // Sum 3 independent uniform [-1, 1] values -> triangular/bell-shaped distribution with std = 1.0
    let u1 = hash_unit(bucket.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ seed);
    let u2 = hash_unit(bucket.wrapping_mul(0xbf58_476d_1ce4_e5b9) ^ seed.rotate_left(17));
    let u3 = hash_unit(bucket.wrapping_mul(0x94d0_49bb_1331_11eb) ^ seed.rotate_left(37));
    (u1 + u2 + u3) * sigma
}

fn hash_unit(mut x: u64) -> f64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    // Map top 53 bits to [-1.0, 1.0]
    let norm = ((x >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
    norm * 2.0 - 1.0
}

fn seed_from_str(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn quantize(value: f64, step: f64) -> f64 {
    if step <= 0.0 {
        return value;
    }
    (value / step).round() * step
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realistic_scenarios_preserve_expected_physics_signatures() {
        // Motion 0: inclined ramp rests at 0.22 m, rises to apex > 1.5 m, returns to ~0.22 m
        assert!((sim_motion_inclined_ramp(0.2) - 0.22).abs() < 1e-6);
        assert!(sim_motion_inclined_ramp(2.15) > 1.55);
        assert!((sim_motion_inclined_ramp(4.2) - 0.22).abs() < 1e-3);

        // Motion 1: bouncing ball drops from 1.40 m, never goes below 0, loses height on rebound
        assert!((sim_motion_bouncing_ball(0.1) - 1.40).abs() < 1e-6);
        let mut first_bounce_peak = 0.0_f64;
        for i in 85..170 {
            let h = sim_motion_bouncing_ball(i as f64 * 0.01);
            assert!(h >= 0.0);
            first_bounce_peak = first_bounce_peak.max(h);
        }
        assert!(first_bounce_peak > 0.75 && first_bounce_peak < 0.95);

        // Smart Cart 0: bumper collision reverses velocity and produces negative force impulse
        let (_, v_before, _, f_before) = sim_smart_cart_bumper_collision(1.50);
        let (_, _, a_hit, f_hit) = sim_smart_cart_bumper_collision(1.97);
        let (_, v_after, _, _) = sim_smart_cart_bumper_collision(2.40);
        assert!(v_before > 0.8 && f_before.abs() < 1e-9);
        assert!(f_hit < -3.0 && a_hit < -10.0);
        assert!(v_after < -0.65);

        // Force 0: static friction peak exceeds kinetic plateau
        assert!(sim_force_friction_pull(1.74) > 4.2);
        let kinetic = sim_force_friction_pull(2.80);
        assert!(kinetic > 2.4 && kinetic < 3.1);

        // Temperature 0: starts at room air, rises sharply after dip, then cools down
        let t_room = sim_temp_hot_water_cooling(0.2, 0);
        let t_hot = sim_temp_hot_water_cooling(2.5, 0);
        let t_later = sim_temp_hot_water_cooling(10.0, 0);
        assert!(t_room < 23.0 && t_hot > 68.0 && t_later < t_hot);

        // Voltage 0: RC charges toward 5V then discharges back toward 0V
        assert!(sim_voltage_rc_cycle(0.0).abs() < 1e-9);
        assert!(sim_voltage_rc_cycle(2.49) > 4.8);
        assert!(sim_voltage_rc_cycle(4.99) < 0.2);

        // Noise is bounded within ±3σ and varies across timestamps
        let n1 = sensor_noise(0.100, 42, 0.01);
        let n2 = sensor_noise(0.110, 42, 0.01);
        assert!(n1.abs() <= 0.03 && n2.abs() <= 0.03);
        assert!((n1 - n2).abs() > 1e-9);
    }
}
