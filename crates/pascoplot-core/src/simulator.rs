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
        match s.sim_type.as_deref() {
            Some("motion") => {
                let d = if v % 2 == 0 {
                    let tau = t % 6.0;
                    0.20 + 2.40 * tau - 0.40 * tau * tau
                } else {
                    let w = 1.35 + 0.15 * ((v / 2) as f64);
                    1.60 + 1.15 * (-0.14 * t).exp() * (w * t).cos()
                };
                values.insert(format!("{}:Distance", s.id), d);
            }
            Some("smart_cart") => {
                if v % 2 == 0 {
                    let w = 1.6;
                    let amp = 0.85;
                    let pos = 1.0 + amp * (w * t).sin();
                    let vel = amp * w * (w * t).cos();
                    let acc = -amp * w * w * (w * t).sin();
                    values.insert(format!("{}:Position", s.id), pos);
                    values.insert(format!("{}:Velocity", s.id), vel);
                    values.insert(format!("{}:Acceleration", s.id), acc);
                    values.insert(format!("{}:Force", s.id), 0.5 * acc);
                } else {
                    let w = 1.15;
                    let amp = 0.65;
                    let pos = 0.8 + amp * (w * t).cos();
                    let vel = -amp * w * (w * t).sin();
                    let acc = -amp * w * w * (w * t).cos();
                    values.insert(format!("{}:Position", s.id), pos);
                    values.insert(format!("{}:Velocity", s.id), vel);
                    values.insert(format!("{}:Acceleration", s.id), acc);
                    values.insert(format!("{}:Force", s.id), 0.75 * acc);
                }
            }
            Some("force") => {
                let phase = (v as f64) * 0.9;
                let amp = 2.4 - 0.3 * ((v % 3) as f64);
                let f = 2.5 + amp * (-0.08 * t).exp() * (1.9 * t + phase).sin();
                values.insert(format!("{}:Force", s.id), f);
            }
            Some("temperature") => {
                let k = 0.20 / (1.0 + 0.6 * (v as f64));
                let start_delta = 56.0 - 6.0 * ((v % 3) as f64);
                let temp = 22.0 + start_delta * (-k * t).exp();
                values.insert(format!("{}:Temperature", s.id), temp);
            }
            Some("voltage") => {
                let volt = if v % 2 == 0 {
                    5.0 * (-0.22 * t).exp() * (3.0 * t).sin()
                } else {
                    5.0 * (1.0 - (-0.50 * t).exp())
                };
                values.insert(format!("{}:Voltage", s.id), volt);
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
