//! Complete headless application state: sensors, multi-run recording, live calculated columns,
//! recording triggers/auto-stop, synchronized graphs, and series/analysis computation.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::analysis::{AnalysisMode, AnalysisResult, FftResult, compute_analysis, compute_fft};
use crate::kinematics::{
    SmoothingMode, compute_first_derivative, compute_second_derivative, derive_unit, smooth_points,
};
use crate::mathexpr::MathExpr;
use crate::simulator::{SimSensorKind, evaluate_simulated_sensors};

/// Maximum synchronized graphs shown simultaneously.
pub const MAX_GRAPHS: usize = 4;

/// Special device node kind for showing contextual actuator controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum NodeKind {
    /// Standard PASCO wireless measurement sensor.
    #[default]
    Standard,
    /// PASCO `//code.Node` (5×5 LED matrix, RGB LED, speaker).
    CodeNode,
    /// PASCO `//control.Node` (steppers, servos, power out, greenhouse light, beeper).
    ControlNode,
}

/// Mouse drag tool active in plot canvases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum InteractionMode {
    /// Drag inside a plot to pan.
    #[default]
    Pan,
    /// Drag inside a plot to select an X range for analysis.
    Range,
}

/// A single measurement name + unit exposed by a sensor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeasurementSpec {
    /// Measurement name (e.g. `"Distance"`, `"Temperature"`).
    pub name: String,
    /// Display unit (e.g. `"m"`, `"°C"`, `"N"`).
    pub unit: String,
}

impl MeasurementSpec {
    /// Convenience constructor.
    #[must_use]
    pub fn new(name: impl Into<String>, unit: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            unit: unit.into(),
        }
    }
}

/// Connected, discovered, or simulated sensor state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SensorState {
    /// Unique identifier (`address` for BLE sensors, `"sim-motion-1"` for simulated).
    pub id: String,
    /// BLE address or synthetic ID.
    pub address: String,
    /// Display name (editable by user).
    pub name: String,
    /// 6-digit printed serial ID (or `"SIM-001"` / `"Y1"`).
    pub serial: String,
    /// Whether actively connected.
    pub connected: bool,
    /// Whether currently in the middle of connecting.
    pub connecting: bool,
    /// Whether simulated or CSV-imported (not live BLE).
    pub simulated: bool,
    /// Simulation preset tag (`"motion"`, `"smart_cart"`, `"force"`, `"temperature"`, `"voltage"`, `"custom"`, `"csv"`).
    pub sim_type: Option<String>,
    /// Variant index so multiple simulated sensors of the same type show distinct waveforms.
    pub sim_variant: usize,
    /// Special node capability (`Standard`, `CodeNode`, `ControlNode`).
    pub node_kind: NodeKind,
    /// Default palette color index.
    pub color_index: usize,
    /// Optional user-selected `#RRGGBB` hex color override.
    pub custom_color: Option<String>,
    /// Battery percentage (`0..=100`), if reported by GATT Battery Service.
    pub battery_level: Option<u8>,
    /// Armed to capture zero offset on the next recorded sample.
    pub pending_zero: bool,
    /// Captured baseline offsets per measurement name.
    pub zero_offsets: HashMap<String, f64>,
    /// TI-84 formula string for custom-function sensors.
    pub custom_formula: Option<String>,
    /// Measurements provided natively by this sensor.
    pub measurements: Vec<MeasurementSpec>,
}

/// A user-defined live calculated column referencing any sensor quantity or `t`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalculatedColumn {
    /// Unique identifier (e.g. `"calc-1"`).
    pub id: String,
    /// Display name & quantity key (e.g. `"KineticEnergy"`).
    pub name: String,
    /// Display unit (e.g. `"J"`, `"W"`).
    pub unit: String,
    /// TI-84 multi-variable formula (e.g. `"0.5 * 0.25 * Velocity^2"`).
    pub formula: String,
}

/// Edge direction for recording trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TriggerEdge {
    /// Fire when value crosses upward past `threshold`.
    #[default]
    Rising,
    /// Fire when value crosses downward past `threshold`.
    Falling,
}

fn default_trigger_measurement() -> String {
    "Distance".into()
}

/// Automatic start and stop trigger settings (supporting both time and value thresholds).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerConfig {
    /// Enable threshold start trigger.
    #[serde(default)]
    pub start_trigger_enabled: bool,
    /// Optional start delay in seconds after pressing Record (before logging / arming value trigger).
    #[serde(default)]
    pub start_delay_secs: Option<f64>,
    /// Sensor ID to monitor for the start trigger (`None` = first matching sensor).
    #[serde(default)]
    pub source_sensor_id: Option<String>,
    /// Measurement name to monitor for the start trigger (e.g. `"Force"`, `"Distance"`).
    #[serde(default = "default_trigger_measurement")]
    pub measurement: String,
    /// Rising or falling threshold crossing for the start trigger.
    #[serde(default)]
    pub edge: TriggerEdge,
    /// Start trigger threshold value.
    #[serde(default)]
    pub threshold: f64,

    /// Optional automatic recording stop duration in seconds (relative to recording start `t = 0`).
    #[serde(default)]
    pub auto_stop_secs: Option<f64>,
    /// Enable threshold stop trigger.
    #[serde(default)]
    pub stop_trigger_enabled: bool,
    /// Sensor ID to monitor for the stop trigger (`None` = first matching sensor).
    #[serde(default)]
    pub stop_source_sensor_id: Option<String>,
    /// Measurement name to monitor for the stop trigger (e.g. `"Force"`, `"Distance"`).
    #[serde(default = "default_trigger_measurement")]
    pub stop_measurement: String,
    /// Rising or falling threshold crossing for the stop trigger.
    #[serde(default)]
    pub stop_edge: TriggerEdge,
    /// Stop trigger threshold value.
    #[serde(default)]
    pub stop_threshold: f64,

    /// Runtime state: currently waiting for start delay and/or start threshold crossing.
    #[serde(skip)]
    pub waiting_for_trigger: bool,
    /// Raw timestamp captured on the first incoming sample after arming (for start delay).
    #[serde(skip)]
    pub arm_t0: Option<f64>,
    /// Remaining start-delay countdown in seconds while waiting (for live UI overlay).
    #[serde(skip)]
    pub delay_remaining_secs: Option<f64>,
    /// Previous observed start-trigger value for edge detection.
    #[serde(skip)]
    pub prev_value: Option<f64>,
    /// Previous observed stop-trigger value for edge detection.
    #[serde(skip)]
    pub stop_prev_value: Option<f64>,
    /// Timestamp offset captured at the moment recording actually begins (`t = 0.0`).
    #[serde(skip)]
    pub trigger_t0: Option<f64>,
}

impl Default for TriggerConfig {
    fn default() -> Self {
        Self {
            start_trigger_enabled: false,
            start_delay_secs: None,
            source_sensor_id: None,
            measurement: default_trigger_measurement(),
            edge: TriggerEdge::Rising,
            threshold: 1.0,
            auto_stop_secs: None,
            stop_trigger_enabled: false,
            stop_source_sensor_id: None,
            stop_measurement: default_trigger_measurement(),
            stop_edge: TriggerEdge::Falling,
            stop_threshold: 0.0,
            waiting_for_trigger: false,
            arm_t0: None,
            delay_remaining_secs: None,
            prev_value: None,
            stop_prev_value: None,
            trigger_t0: None,
        }
    }
}

impl TriggerConfig {
    /// Returns `true` if any start or stop condition (time or value) is currently enabled.
    #[must_use]
    pub fn is_any_enabled(&self) -> bool {
        self.start_trigger_enabled
            || self.start_delay_secs.is_some_and(|s| s > 0.0)
            || self.stop_trigger_enabled
            || self.auto_stop_secs.is_some_and(|s| s > 0.0)
    }

    /// Returns `true` if any start condition (delay or value threshold) must be satisfied before
    /// logging samples.
    #[must_use]
    pub fn has_start_condition(&self) -> bool {
        self.start_trigger_enabled || self.start_delay_secs.is_some_and(|s| s > 0.0)
    }

    /// Clear all start and stop conditions back to manual recording.
    pub fn clear_all(&mut self) {
        self.start_trigger_enabled = false;
        self.start_delay_secs = None;
        self.stop_trigger_enabled = false;
        self.auto_stop_secs = None;
    }
}

/// One recorded time slice across all active sensors.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sample {
    /// Elapsed time in seconds relative to the start of the run.
    pub t: f64,
    /// Map of `"<sensor_id>:<measurement>" -> raw value`.
    pub values: HashMap<String, f64>,
}

/// A single recorded trial/run (supporting multi-run overlay and comparison).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    /// Unique numeric run ID.
    pub id: usize,
    /// User-visible run label (e.g. `"Run 1"`).
    pub name: String,
    /// Whether this run is visible on graphs.
    pub visible: bool,
    /// Recorded samples in chronological order.
    pub samples: Vec<Sample>,
}

/// Quantity descriptor selectable on any graph's X or Y axis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuantitySpec {
    /// Unique quantity key (`"time"`, `"Distance"`, `"Velocity"`, `"KineticEnergy"`, ...).
    pub key: String,
    /// Display unit (`"s"`, `"m"`, `"m/s"`, ...).
    pub unit: String,
    /// Whether at least one sensor reports this natively.
    pub has_native: bool,
    /// Whether derived via kinematics differentiation.
    pub has_derived: bool,
    /// Whether defined by a user Calculated Column.
    pub is_calculated: bool,
    /// Connected sensor IDs that can supply this quantity (or calculated column ID).
    pub sensor_ids: Vec<String>,
}

fn default_true() -> bool {
    true
}

/// Configuration for one graph card (up to 4 synchronized graphs).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphConfig {
    /// Unique graph ID.
    pub id: usize,
    /// X axis quantity key (`"time"` by default).
    pub x_quantity: String,
    /// Y axis quantity key.
    pub y_quantity: String,
    /// Subset of sensors currently toggled visible on this graph.
    pub selected_sensor_ids: Vec<String>,
    /// Active curve fit / stats / integral mode.
    pub analysis_mode: AnalysisMode,
    /// Optional signal smoothing filter applied to this graph.
    pub smoothing: SmoothingMode,
    /// Show FFT frequency spectrum instead of time-domain curve.
    pub show_fft: bool,
    /// Show instantaneous tangent line & slope readout at cursor hover.
    pub show_tangent: bool,
    /// Keep the X window anchored to the live edge during recording even when manually scaled.
    #[serde(default = "default_true")]
    pub follow_live: bool,
    /// Sign-invert (`± Flip`) the Y axis for this graph only.
    #[serde(default)]
    pub inverted: bool,
    /// Active X range selection `(x_min, x_max)`.
    pub range: Option<(f64, f64)>,
    /// Custom zoomed/panned X bounds (`None` = auto-fit).
    pub view_x: Option<(f64, f64)>,
    /// Custom zoomed/panned Y bounds (`None` = auto-fit).
    pub view_y: Option<(f64, f64)>,
    /// Custom zoomed/panned FFT frequency X bounds (`None` = auto-fit).
    #[serde(default)]
    pub fft_view_x: Option<(f64, f64)>,
    /// Custom zoomed/panned FFT amplitude Y bounds (`None` = auto-fit).
    #[serde(default)]
    pub fft_view_y: Option<(f64, f64)>,
}

/// One plottable `(x, y)` data point linked back to its run & sample index.
#[derive(Debug, Clone, Copy)]
pub struct PlotPoint {
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Index in `Run::samples`.
    pub sample_index: usize,
}

/// A single curve rendered on a graph (one sensor in one run).
#[derive(Debug, Clone)]
pub struct PlotSeries {
    /// Run ID that owns this curve.
    pub run_id: usize,
    /// Run display name.
    pub run_name: String,
    /// Whether this curve belongs to the currently active run.
    pub is_active_run: bool,
    /// Owning sensor (or calculated column) ID.
    pub sensor_id: String,
    /// Display label (`Sensor` or `Sensor · Run 2`).
    pub label: String,
    /// Palette index.
    pub color_index: usize,
    /// Optional custom `#RRGGBB` color override.
    pub custom_color: Option<String>,
    /// Whether computed via differentiation.
    pub derived: bool,
    /// Ordered plot points.
    pub points: Vec<PlotPoint>,
}

/// Analysis result attached to one series on a graph.
#[derive(Debug, Clone)]
pub struct GraphAnalysisEntry {
    /// Series display label.
    pub label: String,
    /// Palette color index.
    pub color_index: usize,
    /// Optional custom `#RRGGBB` color override.
    pub custom_color: Option<String>,
    /// Computed regression/stats/integral result.
    pub result: AnalysisResult,
}

/// FFT spectrum computed for one series on a graph.
#[derive(Debug, Clone)]
pub struct GraphFftEntry {
    /// Series display label.
    pub label: String,
    /// Palette color index.
    pub color_index: usize,
    /// Optional custom `#RRGGBB` color override.
    pub custom_color: Option<String>,
    /// FFT output.
    pub fft: FftResult,
}

/// Full headless PascoPlot session managing sensors, runs, graphs, analyses, and triggers.
pub struct Session {
    /// All known sensors (connected, discovered, simulated).
    pub sensors: Vec<SensorState>,
    /// User-defined live calculated columns.
    pub calculated_columns: Vec<CalculatedColumn>,
    /// Recorded runs (always at least 1 active run).
    pub runs: Vec<Run>,
    /// ID of the run currently targeted by recording / table view.
    pub active_run_id: usize,
    /// Synchronized graphs (1..=4).
    pub graphs: Vec<GraphConfig>,
    /// Available plottable quantities across connected sensors + calculated columns.
    pub quantities: Vec<QuantitySpec>,
    /// Recording trigger & auto-stop configuration.
    pub trigger: TriggerConfig,

    /// Current pointer tool (`Pan` vs `Range`).
    pub interaction_mode: InteractionMode,
    /// Synchronize X axis zoom/pan across all graphs.
    pub lock_x_axes: bool,
    /// Synchronize Y axis zoom/pan across all graphs.
    pub lock_y_axes: bool,
    /// Target recording rate in Hz (`5`, `10`, `20`, `50`, `100`).
    pub sample_rate_hz: u32,
    /// Whether live recording is active.
    pub recording: bool,
    /// Whether a BLE scan is currently in progress.
    pub scanning: bool,
    /// Whether unsaved recorded data exists.
    pub dirty: bool,
    /// Synchronized hover sample index across graphs.
    pub hover_index: Option<usize>,
    /// Optional UI workspace layout snapshot (opaque JSON managed by the frontend).
    pub workspace_layout: Option<serde_json::Value>,
    /// Status bar message.
    pub status_message: String,
    /// Optional dismissible inline error banner.
    pub error_message: Option<String>,

    next_graph_id: usize,
    next_run_id: usize,
    next_color_index: usize,
    next_calc_id: usize,
    sim_counters: HashMap<String, usize>,
    compiled_customs: HashMap<String, MathExpr>,
    compiled_calcs: HashMap<String, MathExpr>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// Create a fresh empty session with 1 clean graph and 1 empty `"Run 1"`.
    #[must_use]
    pub fn new() -> Self {
        let mut session = Self {
            sensors: Vec::new(),
            calculated_columns: Vec::new(),
            runs: vec![Run {
                id: 1,
                name: "Run 1".into(),
                visible: true,
                samples: Vec::new(),
            }],
            active_run_id: 1,
            graphs: vec![GraphConfig {
                id: 1,
                x_quantity: "time".into(),
                y_quantity: "time".into(),
                selected_sensor_ids: Vec::new(),
                analysis_mode: AnalysisMode::None,
                smoothing: SmoothingMode::None,
                show_fft: false,
                show_tangent: false,
                follow_live: true,
                inverted: false,
                range: None,
                view_x: None,
                view_y: None,
                fft_view_x: None,
                fft_view_y: None,
            }],
            quantities: Vec::new(),
            trigger: TriggerConfig::default(),
            interaction_mode: InteractionMode::Pan,
            lock_x_axes: true,
            lock_y_axes: false,
            sample_rate_hz: 10,
            recording: false,
            scanning: false,
            dirty: false,
            hover_index: None,
            workspace_layout: None,
            status_message: "Ready".into(),
            error_message: None,
            next_graph_id: 2,
            next_run_id: 2,
            next_color_index: 0,
            next_calc_id: 1,
            sim_counters: HashMap::new(),
            compiled_customs: HashMap::new(),
            compiled_calcs: HashMap::new(),
        };
        session.rebuild_quantities();
        session
    }

    /// Number of connected sensors (real + simulated).
    #[must_use]
    pub fn connected_count(&self) -> usize {
        self.sensors.iter().filter(|s| s.connected).count()
    }

    /// Number of connected simulated sensors.
    #[must_use]
    pub fn simulated_count(&self) -> usize {
        self.sensors
            .iter()
            .filter(|s| s.connected && s.simulated)
            .count()
    }

    /// Number of connected real BLE sensors.
    #[must_use]
    pub fn real_ble_count(&self) -> usize {
        self.sensors
            .iter()
            .filter(|s| s.connected && !s.simulated)
            .count()
    }

    /// Returns whether any run has recorded samples.
    #[must_use]
    pub fn has_data(&self) -> bool {
        self.runs.iter().any(|r| !r.samples.is_empty())
    }

    /// Borrow the active [`Run`].
    #[must_use]
    pub fn active_run(&self) -> &Run {
        self.runs
            .iter()
            .find(|r| r.id == self.active_run_id)
            .unwrap_or(&self.runs[0])
    }

    /// Mutably borrow the active [`Run`].
    pub fn active_run_mut(&mut self) -> &mut Run {
        let target = self.active_run_id;
        if let Some(idx) = self.runs.iter().position(|r| r.id == target) {
            &mut self.runs[idx]
        } else {
            &mut self.runs[0]
        }
    }

    /// Elapsed time of the active run.
    #[must_use]
    pub fn elapsed_time(&self) -> f64 {
        self.active_run().samples.last().map_or(0.0, |s| s.t)
    }

    /// Total sample count of the active run.
    #[must_use]
    pub fn active_sample_count(&self) -> usize {
        self.active_run().samples.len()
    }

    /// Create and activate a new empty run (preserving previous runs for overlay comparison).
    pub fn start_new_run(&mut self) -> usize {
        let id = self.next_run_id;
        self.next_run_id += 1;
        let name = format!("Run {id}");
        self.runs.push(Run {
            id,
            name,
            visible: true,
            samples: Vec::new(),
        });
        self.active_run_id = id;
        self.hover_index = None;
        id
    }

    /// Toggle visibility of a recorded run on all graphs.
    pub fn toggle_run_visibility(&mut self, run_id: usize) {
        if let Some(run) = self.runs.iter_mut().find(|r| r.id == run_id) {
            run.visible = !run.visible;
        }
    }

    /// Rename a recorded run.
    pub fn rename_run(&mut self, run_id: usize, name: String) {
        let trimmed = name.trim();
        if !trimmed.is_empty()
            && let Some(run) = self.runs.iter_mut().find(|r| r.id == run_id)
        {
            run.name = trimmed.to_string();
        }
    }

    /// Delete a recorded run (if deleting the last remaining run, clears it instead).
    pub fn delete_run(&mut self, run_id: usize) {
        if self.runs.len() <= 1 {
            self.clear_active_run();
            return;
        }
        self.runs.retain(|r| r.id != run_id);
        if !self.runs.iter().any(|r| r.id == self.active_run_id) {
            self.active_run_id = self.runs.last().map_or(1, |r| r.id);
        }
        self.hover_index = None;
    }

    /// Clear samples in the active run.
    pub fn clear_active_run(&mut self) {
        self.active_run_mut().samples.clear();
        self.hover_index = None;
        self.dirty = self.has_data();
        self.status_message = "Cleared active run".into();
    }

    /// Clear all runs and reset back to a single empty `"Run 1"`.
    pub fn clear_all_data(&mut self) {
        self.runs = vec![Run {
            id: 1,
            name: "Run 1".into(),
            visible: true,
            samples: Vec::new(),
        }];
        self.active_run_id = 1;
        self.next_run_id = 2;
        self.hover_index = None;
        self.dirty = false;
        self.status_message = "Data cleared".into();
    }

    /// Register or update a connected sensor (real BLE or simulated).
    pub fn upsert_connected_sensor(&mut self, mut sensor: SensorState) {
        if let Some(existing) = self.sensors.iter_mut().find(|s| s.id == sensor.id) {
            let prev_color = existing.color_index;
            let prev_custom = existing.custom_color.clone();
            let prev_pending = existing.pending_zero;
            let prev_offsets = existing.zero_offsets.clone();
            let prev_name = if existing.name.is_empty() {
                sensor.name.clone()
            } else {
                existing.name.clone()
            };
            *existing = sensor;
            existing.name = prev_name;
            existing.color_index = prev_color;
            existing.custom_color = prev_custom;
            existing.pending_zero = prev_pending;
            existing.zero_offsets = prev_offsets;
            existing.connected = true;
            existing.connecting = false;
        } else {
            sensor.color_index = self.next_color_index;
            self.next_color_index += 1;
            sensor.connected = true;
            sensor.connecting = false;
            self.sensors.push(sensor);
        }
        self.rebuild_quantities();
    }

    /// Add or update a discovered (not yet connected) BLE sensor entry.
    pub fn upsert_discovered_sensor(&mut self, address: String, name: String, serial: String) {
        if let Some(existing) = self.sensors.iter_mut().find(|s| s.address == address) {
            if !existing.connected {
                existing.name = name;
                existing.serial = serial;
            }
        } else {
            self.sensors.push(SensorState {
                id: address.clone(),
                address,
                name,
                serial,
                connected: false,
                connecting: false,
                simulated: false,
                sim_type: None,
                sim_variant: 0,
                node_kind: NodeKind::Standard,
                color_index: self.next_color_index,
                custom_color: None,
                battery_level: None,
                pending_zero: false,
                zero_offsets: HashMap::new(),
                custom_formula: None,
                measurements: Vec::new(),
            });
            self.next_color_index += 1;
        }
    }

    /// Returns `true` if any recorded run contains samples for `sensor_id`.
    #[must_use]
    pub fn sensor_has_recorded_data(&self, sensor_id: &str) -> bool {
        let prefix = format!("{sensor_id}:");
        self.runs.iter().any(|r| {
            r.samples
                .iter()
                .any(|s| s.values.keys().any(|k| k.starts_with(&prefix)))
        })
    }

    /// Returns `true` if a sensor should remain plottable/analyzable/exportable (either currently
    /// connected OR disconnected after recording samples).
    #[must_use]
    pub fn sensor_is_plottable(&self, sensor: &SensorState) -> bool {
        sensor.connected || self.sensor_has_recorded_data(&sensor.id)
    }

    /// Mark a sensor as disconnected while preserving its metadata and recorded runs on graphs.
    /// If the sensor has no recorded data, removes it from the list cleanly.
    pub fn mark_sensor_disconnected(&mut self, id: &str) {
        if self.sensor_has_recorded_data(id) {
            if let Some(s) = self.sensors.iter_mut().find(|s| s.id == id) {
                s.connected = false;
                s.connecting = false;
                s.battery_level = None;
            }
            self.rebuild_quantities();
        } else {
            self.remove_sensor(id);
        }
    }

    /// Disconnect or remove a sensor by ID.
    pub fn remove_sensor(&mut self, id: &str) {
        self.sensors.retain(|s| s.id != id);
        self.compiled_customs.remove(id);
        self.rebuild_quantities();
    }

    /// Add one of the built-in simulated PASCO sensors.
    pub fn add_simulated_sensor(&mut self, kind: SimSensorKind) -> String {
        self.error_message = None;
        let key = kind.key().to_string();
        let num = {
            let entry = self.sim_counters.entry(key.clone()).or_insert(0);
            *entry += 1;
            *entry
        };
        let id = format!("sim-{key}-{num}");
        let name = kind.default_name(num);
        let sensor = SensorState {
            id: id.clone(),
            address: id.clone(),
            name: name.clone(),
            serial: format!("SIM-{num:03}"),
            connected: true,
            connecting: false,
            simulated: true,
            sim_type: Some(key),
            sim_variant: num - 1,
            node_kind: NodeKind::Standard,
            color_index: 0,
            custom_color: None,
            battery_level: Some(85),
            pending_zero: false,
            zero_offsets: HashMap::new(),
            custom_formula: None,
            measurements: kind.measurements(),
        };
        self.upsert_connected_sensor(sensor);
        self.status_message = format!("Added simulated {name}");
        id
    }

    /// Add a TI-84 style Custom Function simulated sensor (`Y1 = formula`).
    pub fn add_custom_function_sensor(
        &mut self,
        formula: &str,
        quantity_name: &str,
        unit: &str,
    ) -> Result<String, String> {
        let compiled = MathExpr::compile(formula)?;
        let num = {
            let entry = self.sim_counters.entry("custom".into()).or_insert(0);
            *entry += 1;
            *entry
        };
        let id = format!("sim-custom-{num}");
        let meas_name = if quantity_name.trim().is_empty() {
            "Value".to_string()
        } else {
            quantity_name.trim().to_string()
        };
        let name = format!("Y{num} = {}", compiled.source());
        let sensor = SensorState {
            id: id.clone(),
            address: id.clone(),
            name: name.clone(),
            serial: format!("Y{num}"),
            connected: true,
            connecting: false,
            simulated: true,
            sim_type: Some("custom".into()),
            sim_variant: num - 1,
            node_kind: NodeKind::Standard,
            color_index: 0,
            custom_color: None,
            battery_level: Some(100),
            pending_zero: false,
            zero_offsets: HashMap::new(),
            custom_formula: Some(compiled.source().to_string()),
            measurements: vec![MeasurementSpec::new(meas_name, unit.trim())],
        };
        self.compiled_customs.insert(id.clone(), compiled);
        self.upsert_connected_sensor(sensor);
        self.status_message = format!("Added custom function {name}");
        Ok(id)
    }

    /// Add a Live Calculated Column referencing real sensor measurements (e.g. `0.5 * 0.25 * Velocity^2`).
    pub fn add_calculated_column(
        &mut self,
        name: &str,
        unit: &str,
        formula: &str,
    ) -> Result<String, String> {
        let clean_name = name.trim();
        if clean_name.is_empty() {
            return Err("Column name is empty".into());
        }
        let compiled = MathExpr::compile_multi_var(formula)?;
        let id = format!("calc-{}", self.next_calc_id);
        self.next_calc_id += 1;
        let col = CalculatedColumn {
            id: id.clone(),
            name: clean_name.to_string(),
            unit: unit.trim().to_string(),
            formula: compiled.source().to_string(),
        };
        self.compiled_calcs.insert(id.clone(), compiled);
        self.calculated_columns.push(col);
        self.rebuild_quantities();
        self.status_message = format!("Added calculated column '{clean_name}'");
        Ok(id)
    }

    /// Remove a calculated column by ID.
    pub fn remove_calculated_column(&mut self, calc_id: &str) {
        self.calculated_columns.retain(|c| c.id != calc_id);
        self.compiled_calcs.remove(calc_id);
        self.rebuild_quantities();
    }

    /// Zero/tare a sensor immediately using the latest sample, or arm it if no data exists yet.
    pub fn zero_sensor(&mut self, sensor_id: &str) {
        let last_sample = self.active_run().samples.last().cloned();
        let Some(sensor) = self.sensors.iter_mut().find(|s| s.id == sensor_id) else {
            return;
        };
        let mut captured = false;
        if let Some(sample) = last_sample {
            for m in &sensor.measurements {
                if is_velocity_like(&m.name) || is_acceleration_like(&m.name) {
                    continue;
                }
                let key = format!("{}:{}", sensor.id, m.name);
                if let Some(&val) = sample.values.get(&key) {
                    sensor.zero_offsets.insert(m.name.clone(), val);
                    captured = true;
                }
            }
        }
        if captured {
            sensor.pending_zero = false;
            self.status_message = format!("Zeroed {}", sensor.name);
        } else {
            sensor.pending_zero = true;
            self.status_message = format!("Will zero {} on first sample", sensor.name);
        }
    }

    /// Clear any active or armed zero offset for a sensor.
    pub fn clear_sensor_zero(&mut self, sensor_id: &str) {
        if let Some(sensor) = self.sensors.iter_mut().find(|s| s.id == sensor_id) {
            sensor.zero_offsets.clear();
            sensor.pending_zero = false;
        }
    }

    /// Prepare session state for starting a live recording (starts a new run if active run
    /// already contains samples so previous runs are preserved!).
    pub fn begin_recording(&mut self) -> Result<(), String> {
        if self.connected_count() == 0 {
            let msg = "Connect a PASCO sensor or add a simulated sensor (M) before recording.";
            self.error_message = Some(msg.into());
            return Err(msg.into());
        }
        self.error_message = None;
        if !self.active_run().samples.is_empty() {
            self.start_new_run();
        }
        self.recording = true;
        self.trigger.arm_t0 = None;
        self.trigger.delay_remaining_secs = self.trigger.start_delay_secs.filter(|&s| s > 0.0);
        self.trigger.prev_value = None;
        self.trigger.stop_prev_value = None;
        self.trigger.trigger_t0 = None;
        self.trigger.waiting_for_trigger = self.trigger.has_start_condition();
        self.status_message = if self.trigger.waiting_for_trigger {
            if let Some(delay) = self.trigger.start_delay_secs.filter(|&s| s > 0.0) {
                format!("Armed: starting in {delay:.1} s...")
            } else {
                self.format_armed_value_status()
            }
        } else {
            "Recording".into()
        };
        Ok(())
    }

    fn format_armed_value_status(&self) -> String {
        let unit = self
            .find_quantity(&self.trigger.measurement)
            .map(|q| q.unit.as_str())
            .unwrap_or("");
        let unit_suffix = if unit.is_empty() {
            String::new()
        } else {
            format!(" {unit}")
        };
        format!(
            "Armed: waiting for {} {} {:.2}{unit_suffix}",
            format_quantity_name(&self.trigger.measurement),
            match self.trigger.edge {
                TriggerEdge::Rising => "≥",
                TriggerEdge::Falling => "≤",
            },
            self.trigger.threshold
        )
    }

    /// Stop active recording.
    pub fn stop_recording(&mut self) {
        self.recording = false;
        self.trigger.waiting_for_trigger = false;
        self.trigger.arm_t0 = None;
        self.trigger.delay_remaining_secs = None;
        self.trigger.prev_value = None;
        self.trigger.stop_prev_value = None;
        self.status_message = "Recording stopped".into();
    }

    /// Ingest one incoming sample (from BLE or simulator), enforcing start & stop triggers
    /// (both time and value thresholds).
    ///
    /// Returns `true` if a stop trigger or auto-stop duration fired and recording should stop.
    pub fn ingest_sample(&mut self, raw_t: f64, values: HashMap<String, f64>) -> bool {
        if values.is_empty() {
            return false;
        }

        // Apply any armed pending_zero offsets BEFORE checking start/stop triggers so a sensor
        // zeroed prior to recording triggers relative to 0.0 instead of its raw baseline.
        for sensor in &mut self.sensors {
            if !sensor.connected || !sensor.pending_zero {
                continue;
            }
            let mut captured = false;
            for m in &sensor.measurements {
                if is_velocity_like(&m.name) || is_acceleration_like(&m.name) {
                    continue;
                }
                let key = format!("{}:{}", sensor.id, m.name);
                if let Some(&v) = values.get(&key) {
                    sensor.zero_offsets.insert(m.name.clone(), v);
                    captured = true;
                }
            }
            if captured {
                sensor.pending_zero = false;
            }
        }

        // Check start conditions if armed (time delay first, then optional value threshold).
        if self.trigger.waiting_for_trigger {
            if let Some(delay) = self.trigger.start_delay_secs.filter(|&s| s > 0.0) {
                let arm_t0 = *self.trigger.arm_t0.get_or_insert(raw_t);
                let elapsed = (raw_t - arm_t0).max(0.0);
                if elapsed < delay {
                    let rem = (delay - elapsed).max(0.0);
                    self.trigger.delay_remaining_secs = Some(rem);
                    self.status_message = if self.trigger.start_trigger_enabled {
                        format!("Armed: delay {rem:.1} s before value trigger...")
                    } else {
                        format!("Armed: starting in {rem:.1} s...")
                    };
                    return false;
                }
                self.trigger.delay_remaining_secs = None;
            }

            if self.trigger.start_trigger_enabled {
                if let Some(v) = self.extract_effective_measurement(
                    self.trigger.source_sensor_id.as_deref(),
                    &self.trigger.measurement,
                    &values,
                ) {
                    let fired = match (self.trigger.prev_value, self.trigger.edge) {
                        (Some(prev), TriggerEdge::Rising) => {
                            prev < self.trigger.threshold && v >= self.trigger.threshold
                        }
                        (Some(prev), TriggerEdge::Falling) => {
                            prev > self.trigger.threshold && v <= self.trigger.threshold
                        }
                        (None, TriggerEdge::Rising) => v >= self.trigger.threshold,
                        (None, TriggerEdge::Falling) => v <= self.trigger.threshold,
                    };
                    self.trigger.prev_value = Some(v);
                    if !fired {
                        self.status_message = self.format_armed_value_status();
                        return false;
                    }
                    self.trigger.waiting_for_trigger = false;
                    self.trigger.trigger_t0 = Some(raw_t);
                    self.status_message = "Recording (triggered)".into();
                } else {
                    return false;
                }
            } else {
                // Start delay completed with no value trigger -> begin recording at t = 0.0.
                self.trigger.waiting_for_trigger = false;
                self.trigger.trigger_t0 = Some(raw_t);
                self.status_message = "Recording".into();
            }
        }

        let t = match self.trigger.trigger_t0 {
            Some(t0) => (raw_t - t0).max(0.0),
            None => raw_t,
        };

        // Evaluate stop value trigger against this sample BEFORE moving `values` into the run
        // so the threshold-crossing sample is preserved as the final point of the run.
        let stop_value_fired = if self.trigger.stop_trigger_enabled {
            if let Some(v) = self.extract_effective_measurement(
                self.trigger.stop_source_sensor_id.as_deref(),
                &self.trigger.stop_measurement,
                &values,
            ) {
                let fired = match (self.trigger.stop_prev_value, self.trigger.stop_edge) {
                    (Some(prev), TriggerEdge::Rising) => {
                        prev < self.trigger.stop_threshold && v >= self.trigger.stop_threshold
                    }
                    (Some(prev), TriggerEdge::Falling) => {
                        prev > self.trigger.stop_threshold && v <= self.trigger.stop_threshold
                    }
                    (None, _) => false,
                };
                self.trigger.stop_prev_value = Some(v);
                fired
            } else {
                false
            }
        } else {
            false
        };

        self.active_run_mut().samples.push(Sample { t, values });
        self.dirty = true;

        // Keep any manually scaled time-domain graphs smoothly rolling with live time when
        // `follow_live` is enabled.
        for g in &mut self.graphs {
            if g.follow_live
                && !g.show_fft
                && g.x_quantity == "time"
                && let Some((x0, x1)) = g.view_x
            {
                let span = (x1 - x0).max(1e-6);
                g.view_x = Some(if t > span { (t - span, t) } else { (0.0, span) });
            }
        }

        if stop_value_fired {
            let meas_name = format_quantity_name(&self.trigger.stop_measurement);
            let unit = self
                .find_quantity(&self.trigger.stop_measurement)
                .map(|q| q.unit.as_str())
                .unwrap_or("");
            let unit_suffix = if unit.is_empty() {
                String::new()
            } else {
                format!(" {unit}")
            };
            let edge_sym = match self.trigger.stop_edge {
                TriggerEdge::Rising => "≥",
                TriggerEdge::Falling => "≤",
            };
            let thresh = self.trigger.stop_threshold;
            self.stop_recording();
            self.status_message =
                format!("Stopped on {meas_name} {edge_sym} {thresh:.2}{unit_suffix}");
            return true;
        }

        if let Some(limit) = self.trigger.auto_stop_secs
            && limit > 0.0
            && t >= limit
        {
            self.stop_recording();
            self.status_message = format!("Auto-stopped at {limit:.1} s");
            return true;
        }
        false
    }

    /// Returns `(is_zeroed, is_inverted)` for the currently configured start-trigger measurement.
    #[must_use]
    pub fn trigger_effective_modifiers(&self) -> (bool, bool) {
        self.trigger_modifiers_for(
            self.trigger.source_sensor_id.as_deref(),
            &self.trigger.measurement,
        )
    }

    /// Returns `(is_zeroed, is_inverted)` for the currently configured stop-trigger measurement.
    #[must_use]
    pub fn stop_trigger_effective_modifiers(&self) -> (bool, bool) {
        self.trigger_modifiers_for(
            self.trigger.stop_source_sensor_id.as_deref(),
            &self.trigger.stop_measurement,
        )
    }

    /// Returns `(is_zeroed, is_inverted)` for a trigger source + measurement pair.
    #[must_use]
    pub fn trigger_modifiers_for(
        &self,
        source_sensor_id: Option<&str>,
        meas: &str,
    ) -> (bool, bool) {
        let sensor = if let Some(sid) = source_sensor_id {
            self.sensors.iter().find(|s| s.id == sid)
        } else {
            self.sensors
                .iter()
                .find(|s| s.connected && sensor_has_native_measurement(s, meas))
        };
        let Some(s) = sensor else {
            return (false, false);
        };
        let zeroed = s.zero_offsets.contains_key(meas) || s.pending_zero;
        let inverted = self.trigger_measurement_is_inverted(&s.id, meas);
        (zeroed, inverted)
    }

    fn trigger_measurement_is_inverted(&self, sensor_id: &str, measurement: &str) -> bool {
        let mut matched_any = false;
        for g in &self.graphs {
            if g.y_quantity == measurement
                && (g.selected_sensor_ids.is_empty()
                    || g.selected_sensor_ids.iter().any(|id| id == sensor_id))
            {
                matched_any = true;
                if !g.inverted {
                    return false;
                }
            }
        }
        matched_any
    }

    fn extract_effective_measurement(
        &self,
        source_sensor_id: Option<&str>,
        meas: &str,
        values: &HashMap<String, f64>,
    ) -> Option<f64> {
        let (sensor_id, raw, zero) = if let Some(sid) = source_sensor_id {
            let raw = values.get(&format!("{sid}:{meas}")).copied()?;
            let zero = self
                .sensors
                .iter()
                .find(|s| s.id == sid)
                .and_then(|s| s.zero_offsets.get(meas).copied())
                .unwrap_or(0.0);
            (sid, raw, zero)
        } else {
            let mut found = None;
            for s in &self.sensors {
                if !s.connected {
                    continue;
                }
                if let Some(&raw) = values.get(&format!("{}:{meas}", s.id)) {
                    let zero = s.zero_offsets.get(meas).copied().unwrap_or(0.0);
                    found = Some((s.id.as_str(), raw, zero));
                    break;
                }
            }
            found?
        };

        let mut val = raw - zero;
        if self.trigger_measurement_is_inverted(sensor_id, meas) {
            val = -val;
        }
        Some(val)
    }

    /// Evaluate all simulated sensors at timestamp `t`.
    #[must_use]
    pub fn evaluate_simulation_at(&self, t: f64) -> HashMap<String, f64> {
        evaluate_simulated_sensors(&self.sensors, &self.compiled_customs, t)
    }

    /// Generate a burst of `seconds` of simulated data (adds a simulated Motion Sensor if none exist).
    pub fn fast_forward_simulation(&mut self, seconds: f64) {
        self.error_message = None;
        if self.simulated_count() == 0 {
            self.add_simulated_sensor(SimSensorKind::Motion);
        }
        let dt = 1.0 / f64::from(self.sample_rate_hz.max(1));
        let steps = (seconds / dt).round().max(2.0) as usize;
        let t_start = self.active_run().samples.last().map_or(0.0, |s| s.t + dt);

        for i in 0..=steps {
            let t = t_start + i as f64 * dt;
            let vals = self.evaluate_simulation_at(t);
            self.ingest_sample(t, vals);
        }
        self.status_message = format!("Generated {seconds:.0} s of simulated data");
    }

    /// Add a new synchronized graph (up to `MAX_GRAPHS`).
    pub fn add_graph(&mut self) -> Option<usize> {
        if self.graphs.len() >= MAX_GRAPHS {
            return None;
        }
        let id = self.next_graph_id;
        self.next_graph_id += 1;

        // Pick an unused quantity if available (e.g., Velocity after Distance).
        let used_y: Vec<&str> = self.graphs.iter().map(|g| g.y_quantity.as_str()).collect();
        let y_qty = self
            .quantities
            .iter()
            .find(|q| q.key != "time" && !used_y.contains(&q.key.as_str()))
            .or_else(|| self.quantities.iter().find(|q| q.key != "time"))
            .map_or_else(|| "time".to_string(), |q| q.key.clone());

        let selected = self
            .find_quantity(&y_qty)
            .map(|q| q.sensor_ids.clone())
            .unwrap_or_default();

        self.graphs.push(GraphConfig {
            id,
            x_quantity: "time".into(),
            y_quantity: y_qty,
            selected_sensor_ids: selected,
            analysis_mode: AnalysisMode::None,
            smoothing: SmoothingMode::None,
            show_fft: false,
            show_tangent: false,
            follow_live: true,
            inverted: false,
            range: None,
            view_x: None,
            view_y: None,
            fft_view_x: None,
            fft_view_y: None,
        });
        Some(id)
    }

    /// Remove a graph (keeps at least 1 graph).
    pub fn remove_graph(&mut self, graph_id: usize) {
        if self.graphs.len() <= 1 {
            return;
        }
        self.graphs.retain(|g| g.id != graph_id);
    }

    /// Toggle per-graph Y-axis sign inversion (`± Flip`), mirroring any custom Y zoom bounds
    /// so the curve stays centered in view.
    pub fn toggle_graph_inverted(&mut self, graph_id: usize) {
        if let Some(g) = self.graphs.iter_mut().find(|g| g.id == graph_id) {
            g.inverted = !g.inverted;
            if let Some((y0, y1)) = g.view_y {
                g.view_y = Some((-y1, -y0));
            }
            self.dirty = true;
        }
    }

    /// Enable or disable rolling live-time following on a graph (and on other time-domain
    /// graphs when `lock_x_axes` is enabled). Re-enabling immediately snaps any manual `view_x`
    /// window to the latest sample time while preserving the user's chosen time span.
    pub fn set_graph_follow_live(&mut self, graph_id: usize, follow: bool) {
        let lock_x = self.lock_x_axes;
        let t_latest = self.active_run().samples.last().map(|s| s.t);
        for g in &mut self.graphs {
            if g.show_fft || g.x_quantity != "time" {
                continue;
            }
            if g.id == graph_id || lock_x {
                g.follow_live = follow;
                if follow && let (Some((x0, x1)), Some(t)) = (g.view_x, t_latest) {
                    let span = (x1 - x0).max(1e-6);
                    g.view_x = Some(if t > span { (t - span, t) } else { (0.0, span) });
                }
            }
        }
    }

    /// Update a graph's view bounds (time-domain or FFT depending on `show_fft`),
    /// respecting `lock_x_axes` / `lock_y_axes` and anchoring X to the live edge when
    /// `recording && follow_live`.
    pub fn set_graph_view(
        &mut self,
        graph_id: usize,
        new_x: Option<(f64, f64)>,
        new_y: Option<(f64, f64)>,
    ) {
        let is_fft = self
            .graphs
            .iter()
            .find(|g| g.id == graph_id)
            .is_some_and(|g| g.show_fft);
        let lock_x = self.lock_x_axes;
        let lock_y = self.lock_y_axes;
        let recording = self.recording;
        let t_latest = if recording {
            self.active_run().samples.last().map(|s| s.t)
        } else {
            None
        };
        for g in &mut self.graphs {
            if is_fft {
                if let Some(vx) = new_x
                    && (g.id == graph_id || (lock_x && g.show_fft))
                {
                    g.fft_view_x = Some(vx);
                }
                if let Some(vy) = new_y
                    && (g.id == graph_id || (lock_y && g.show_fft))
                {
                    g.fft_view_y = Some(vy);
                }
            } else {
                if let Some(vx) = new_x
                    && (g.id == graph_id || lock_x)
                {
                    if recording
                        && g.follow_live
                        && g.x_quantity == "time"
                        && let Some(t) = t_latest
                    {
                        let span = (vx.1 - vx.0).max(1e-6);
                        g.view_x = Some(if t > span { (t - span, t) } else { (0.0, span) });
                    } else {
                        g.view_x = Some(vx);
                    }
                }
                if let Some(vy) = new_y
                    && (g.id == graph_id || lock_y)
                {
                    g.view_y = Some(vy);
                }
            }
        }
    }

    /// Reset zoom/pan to auto-fit on all graphs (both normal and FFT views).
    pub fn reset_all_views(&mut self) {
        for g in &mut self.graphs {
            g.view_x = None;
            g.view_y = None;
            g.fft_view_x = None;
            g.fft_view_y = None;
            g.follow_live = true;
        }
    }

    /// Reset zoom/pan on one graph (or all matching-mode graphs if locked).
    pub fn reset_graph_view(&mut self, graph_id: usize) {
        let is_fft = self
            .graphs
            .iter()
            .find(|g| g.id == graph_id)
            .is_some_and(|g| g.show_fft);
        let lock_x = self.lock_x_axes;
        let lock_y = self.lock_y_axes;
        for g in &mut self.graphs {
            if is_fft {
                if g.id == graph_id || (lock_x && g.show_fft) {
                    g.fft_view_x = None;
                }
                if g.id == graph_id || (lock_y && g.show_fft) {
                    g.fft_view_y = None;
                }
            } else {
                if g.id == graph_id || lock_x {
                    g.view_x = None;
                    g.follow_live = true;
                }
                if g.id == graph_id || lock_y {
                    g.view_y = None;
                }
            }
        }
    }

    /// Rebuild `self.quantities` from connected sensors, derived kinematics, and calculated columns,
    /// then keep graph selections synchronized.
    pub fn rebuild_quantities(&mut self) {
        let mut list = vec![QuantitySpec {
            key: "time".into(),
            unit: "s".into(),
            has_native: true,
            has_derived: false,
            is_calculated: false,
            sensor_ids: Vec::new(),
        }];

        let mut add_or_update =
            |key: &str, unit: &str, native: bool, derived: bool, calculated: bool, sid: &str| {
                if let Some(existing) = list.iter_mut().find(|q| q.key == key) {
                    existing.has_native |= native;
                    existing.has_derived |= derived;
                    existing.is_calculated |= calculated;
                    if existing.unit.is_empty() && !unit.is_empty() {
                        existing.unit = unit.to_string();
                    }
                    if !sid.is_empty() && !existing.sensor_ids.iter().any(|s| s == sid) {
                        existing.sensor_ids.push(sid.to_string());
                    }
                } else {
                    let mut sids = Vec::new();
                    if !sid.is_empty() {
                        sids.push(sid.to_string());
                    }
                    list.push(QuantitySpec {
                        key: key.to_string(),
                        unit: unit.to_string(),
                        has_native: native,
                        has_derived: derived,
                        is_calculated: calculated,
                        sensor_ids: sids,
                    });
                }
            };

        for s in &self.sensors {
            if !self.sensor_is_plottable(s) {
                continue;
            }
            for m in &s.measurements {
                add_or_update(&m.name, &m.unit, true, false, false, &s.id);
            }
            if let Some(pos_m) = position_measurement_for_sensor(s) {
                if !sensor_has_native_measurement(s, "Velocity") {
                    let u = derive_unit(&pos_m.unit, 1);
                    add_or_update("Velocity", &u, false, true, false, &s.id);
                }
                if !sensor_has_native_measurement(s, "Acceleration") {
                    let u = derive_unit(&pos_m.unit, 2);
                    add_or_update("Acceleration", &u, false, true, false, &s.id);
                }
            }
        }

        for calc in &self.calculated_columns {
            add_or_update(&calc.name, &calc.unit, false, false, true, &calc.id);
        }

        self.quantities = list;
        self.sync_graphs_to_quantities();
    }

    fn sync_graphs_to_quantities(&mut self) {
        let first_non_time = self
            .quantities
            .iter()
            .find(|q| q.key != "time")
            .map(|q| q.key.clone())
            .unwrap_or_else(|| "time".into());

        for g in &mut self.graphs {
            if !self.quantities.iter().any(|q| q.key == g.x_quantity) {
                g.x_quantity = "time".into();
            }
            if g.y_quantity == "time" || !self.quantities.iter().any(|q| q.key == g.y_quantity) {
                g.y_quantity = first_non_time.clone();
            }
            if let Some(spec) = self.quantities.iter().find(|q| q.key == g.y_quantity) {
                g.selected_sensor_ids
                    .retain(|id| spec.sensor_ids.iter().any(|s| s == id));
                if g.selected_sensor_ids.is_empty() {
                    g.selected_sensor_ids = spec.sensor_ids.clone();
                }
            }
        }
    }

    /// Look up a [`QuantitySpec`] by key.
    #[must_use]
    pub fn find_quantity(&self, key: &str) -> Option<&QuantitySpec> {
        self.quantities.iter().find(|q| q.key == key)
    }

    /// Look up the display unit for a quantity key.
    #[must_use]
    pub fn quantity_unit(&self, key: &str) -> &str {
        self.find_quantity(key).map_or("", |q| q.unit.as_str())
    }

    /// Recompile any custom function and calculated column expressions after deserialization.
    ///
    /// Also recovers missing offline sensor metadata if recorded runs reference sensor IDs that
    /// were previously removed on disconnect before saving.
    pub fn recompile_expressions(&mut self) {
        self.recover_missing_sensors_from_runs();

        // Normalize legacy raw unit tags (e.g. `"degps"` saved in older projects) to pretty units.
        for s in &mut self.sensors {
            for m in &mut s.measurements {
                m.unit = normalize_unit(&m.unit);
            }
        }

        self.compiled_customs.clear();
        for s in &self.sensors {
            if let Some(formula) = &s.custom_formula
                && let Ok(expr) = MathExpr::compile(formula)
            {
                self.compiled_customs.insert(s.id.clone(), expr);
            }
        }
        self.compiled_calcs.clear();
        for c in &self.calculated_columns {
            if let Ok(expr) = MathExpr::compile_multi_var(&c.formula) {
                self.compiled_calcs.insert(c.id.clone(), expr);
            }
        }
        self.next_graph_id = self.graphs.iter().map(|g| g.id).max().unwrap_or(0) + 1;
        self.next_run_id = self.runs.iter().map(|r| r.id).max().unwrap_or(0) + 1;
        self.next_color_index = self.sensors.len();
        self.next_calc_id = self.calculated_columns.len() + 1;
        self.rebuild_quantities();
    }

    fn recover_missing_sensors_from_runs(&mut self) {
        // Group observed measurement names by sensor ID using `rsplit_once(':')` so BLE MAC
        // addresses like `E4:E1:12:6C:75:80:Force` split cleanly into `(id, "Force")`.
        let mut by_sensor: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for run in &self.runs {
            for sample in &run.samples {
                for key in sample.values.keys() {
                    if let Some((sid, meas)) = key.rsplit_once(':')
                        && !sid.is_empty()
                        && !meas.is_empty()
                    {
                        let list = by_sensor.entry(sid.to_string()).or_default();
                        if !list.iter().any(|m| m == meas) {
                            list.push(meas.to_string());
                        }
                    }
                }
            }
        }

        for (sid, meas_names) in by_sensor {
            if let Some(existing) = self.sensors.iter_mut().find(|s| s.id == sid) {
                for mname in meas_names {
                    if !existing.measurements.iter().any(|m| m.name == mname) {
                        existing
                            .measurements
                            .push(MeasurementSpec::new(&mname, infer_default_unit(&mname)));
                    }
                }
                continue;
            }

            let primary = meas_names
                .first()
                .cloned()
                .unwrap_or_else(|| "Sensor".into());
            let measurements = meas_names
                .into_iter()
                .map(|m| {
                    let u = infer_default_unit(&m);
                    MeasurementSpec::new(m, u)
                })
                .collect();
            self.sensors.push(SensorState {
                id: sid.clone(),
                address: sid,
                name: format!("{primary} (Saved)"),
                serial: String::new(),
                connected: false,
                connecting: false,
                simulated: false,
                sim_type: None,
                sim_variant: 0,
                node_kind: NodeKind::Standard,
                color_index: self.sensors.len(),
                custom_color: None,
                battery_level: None,
                pending_zero: false,
                zero_offsets: HashMap::new(),
                custom_formula: None,
                measurements,
            });
        }
    }

    /// Build all visible [`PlotSeries`] for a given `graph_id` across all visible runs.
    #[must_use]
    pub fn series_for_graph(&self, graph_id: usize) -> Vec<PlotSeries> {
        let Some(g) = self.graphs.iter().find(|g| g.id == graph_id) else {
            return Vec::new();
        };
        let multi_run = self
            .runs
            .iter()
            .filter(|r| r.visible && !r.samples.is_empty())
            .count()
            > 1;
        let mut out = Vec::new();

        for run in &self.runs {
            if !run.visible || run.samples.is_empty() {
                continue;
            }
            let is_active = run.id == self.active_run_id;
            let y_sign = if g.inverted { -1.0 } else { 1.0 };

            // Check if Y is a calculated column.
            if let Some(calc) = self
                .calculated_columns
                .iter()
                .find(|c| c.name == g.y_quantity)
            {
                let y_map = self.compute_calculated_map(run, calc, g.smoothing);
                let x_map = self.compute_x_map_for_calc(run, &g.x_quantity, g.smoothing);
                let mut pts = Vec::new();
                for (idx, &y) in &y_map {
                    let y = y * y_sign;
                    if let Some(&x) = x_map.get(idx)
                        && x.is_finite()
                        && y.is_finite()
                    {
                        pts.push(PlotPoint {
                            x,
                            y,
                            sample_index: *idx,
                        });
                    }
                }
                if !pts.is_empty() {
                    let label = if multi_run {
                        format!("{} · {}", calc.name, run.name)
                    } else {
                        calc.name.clone()
                    };
                    out.push(PlotSeries {
                        run_id: run.id,
                        run_name: run.name.clone(),
                        is_active_run: is_active,
                        sensor_id: calc.id.clone(),
                        label,
                        color_index: 4,
                        custom_color: None,
                        derived: true,
                        points: pts,
                    });
                }
                continue;
            }

            // Standard sensor series (include disconnected sensors that have recorded data).
            for sid in &g.selected_sensor_ids {
                let Some(sensor) = self
                    .sensors
                    .iter()
                    .find(|s| &s.id == sid && self.sensor_is_plottable(s))
                else {
                    continue;
                };
                let (y_map, was_derived) =
                    self.compute_sensor_quantity_map(run, sensor, &g.y_quantity, g.smoothing);
                if y_map.is_empty() {
                    continue;
                }
                let x_map = if g.x_quantity == "time" {
                    run.samples
                        .iter()
                        .enumerate()
                        .map(|(i, s)| (i, s.t))
                        .collect::<BTreeMap<_, _>>()
                } else if let Some(calc) = self
                    .calculated_columns
                    .iter()
                    .find(|c| c.name == g.x_quantity)
                {
                    self.compute_calculated_map(run, calc, g.smoothing)
                } else {
                    let (xm, _) =
                        self.compute_sensor_quantity_map(run, sensor, &g.x_quantity, g.smoothing);
                    if xm.is_empty() {
                        // Fall back to first connected sensor providing x_quantity.
                        self.find_quantity(&g.x_quantity)
                            .and_then(|q| q.sensor_ids.first())
                            .and_then(|other_id| self.sensors.iter().find(|s| &s.id == other_id))
                            .map(|other| {
                                self.compute_sensor_quantity_map(
                                    run,
                                    other,
                                    &g.x_quantity,
                                    g.smoothing,
                                )
                                .0
                            })
                            .unwrap_or_default()
                    } else {
                        xm
                    }
                };

                let mut pts = Vec::new();
                for (idx, &y) in &y_map {
                    let y = y * y_sign;
                    if let Some(&x) = x_map.get(idx)
                        && x.is_finite()
                        && y.is_finite()
                    {
                        pts.push(PlotPoint {
                            x,
                            y,
                            sample_index: *idx,
                        });
                    }
                }
                if !pts.is_empty() {
                    let label = if multi_run {
                        format!("{} · {}", sensor.name, run.name)
                    } else {
                        sensor.name.clone()
                    };
                    out.push(PlotSeries {
                        run_id: run.id,
                        run_name: run.name.clone(),
                        is_active_run: is_active,
                        sensor_id: sensor.id.clone(),
                        label,
                        color_index: sensor.color_index,
                        custom_color: sensor.custom_color.clone(),
                        derived: was_derived,
                        points: pts,
                    });
                }
            }
        }

        out
    }

    /// Compute range-scoped curve analysis results for a graph.
    #[must_use]
    pub fn analyses_for_graph(
        &self,
        graph_id: usize,
        series: &[PlotSeries],
    ) -> Vec<GraphAnalysisEntry> {
        let Some(g) = self.graphs.iter().find(|g| g.id == graph_id) else {
            return Vec::new();
        };
        if g.analysis_mode == AnalysisMode::None {
            return Vec::new();
        }
        series
            .iter()
            .map(|s| {
                let pts: Vec<(f64, f64)> = s
                    .points
                    .iter()
                    .filter(|p| match g.range {
                        Some((r0, r1)) => p.x >= r0 && p.x <= r1,
                        None => true,
                    })
                    .map(|p| (p.x, p.y))
                    .collect();
                GraphAnalysisEntry {
                    label: s.label.clone(),
                    color_index: s.color_index,
                    custom_color: s.custom_color.clone(),
                    result: compute_analysis(g.analysis_mode, &pts),
                }
            })
            .collect()
    }

    /// Compute FFT spectra for a graph when `show_fft` is enabled.
    #[must_use]
    pub fn fft_for_graph(&self, graph_id: usize, series: &[PlotSeries]) -> Vec<GraphFftEntry> {
        let Some(g) = self.graphs.iter().find(|g| g.id == graph_id) else {
            return Vec::new();
        };
        series
            .iter()
            .filter_map(|s| {
                let pts: Vec<(f64, f64)> = s
                    .points
                    .iter()
                    .filter(|p| match g.range {
                        Some((r0, r1)) => p.x >= r0 && p.x <= r1,
                        None => true,
                    })
                    .map(|p| (p.x, p.y))
                    .collect();
                compute_fft(&pts).map(|fft| GraphFftEntry {
                    label: s.label.clone(),
                    color_index: s.color_index,
                    custom_color: s.custom_color.clone(),
                    fft,
                })
            })
            .collect()
    }

    /// Compute a single sensor's quantity across all samples of a run (handling zero offset,
    /// optional smoothing, and exact 3-point Lagrange differentiation).
    pub(crate) fn compute_sensor_quantity_map(
        &self,
        run: &Run,
        sensor: &SensorState,
        quantity_key: &str,
        smoothing: SmoothingMode,
    ) -> (BTreeMap<usize, f64>, bool) {
        if sensor_has_native_measurement(sensor, quantity_key) {
            let zero = sensor
                .zero_offsets
                .get(quantity_key)
                .copied()
                .unwrap_or(0.0);
            let key = format!("{}:{quantity_key}", sensor.id);
            let mut raw = Vec::new();
            let mut indices = Vec::new();
            for (idx, sample) in run.samples.iter().enumerate() {
                if let Some(&v) = sample.values.get(&key) {
                    raw.push((sample.t, v - zero));
                    indices.push(idx);
                }
            }
            let smoothed = smooth_points(&raw, smoothing);
            let map = indices
                .into_iter()
                .zip(smoothed.into_iter().map(|(_, y)| y))
                .collect();
            return (map, false);
        }

        // Derived Velocity or Acceleration from Position/Distance.
        if let Some(pos_m) = position_measurement_for_sensor(sensor) {
            let zero = sensor.zero_offsets.get(&pos_m.name).copied().unwrap_or(0.0);
            let key = format!("{}:{}", sensor.id, pos_m.name);
            let mut raw = Vec::new();
            let mut indices = Vec::new();
            for (idx, sample) in run.samples.iter().enumerate() {
                if let Some(&v) = sample.values.get(&key) {
                    raw.push((sample.t, v - zero));
                    indices.push(idx);
                }
            }
            let base = smooth_points(&raw, smoothing);
            if quantity_key == "Velocity" {
                let d1 = compute_first_derivative(&base);
                let map = indices
                    .into_iter()
                    .zip(d1.into_iter().map(|(_, y)| y))
                    .collect();
                return (map, true);
            }
            if quantity_key == "Acceleration" {
                let d2 = compute_second_derivative(&base);
                let map = indices
                    .into_iter()
                    .zip(d2.into_iter().map(|(_, y)| y))
                    .collect();
                return (map, true);
            }
        }

        (BTreeMap::new(), false)
    }

    fn compute_x_map_for_calc(
        &self,
        run: &Run,
        x_quantity: &str,
        smoothing: SmoothingMode,
    ) -> BTreeMap<usize, f64> {
        if x_quantity == "time" {
            return run
                .samples
                .iter()
                .enumerate()
                .map(|(i, s)| (i, s.t))
                .collect();
        }
        if let Some(calc) = self
            .calculated_columns
            .iter()
            .find(|c| c.name == x_quantity)
        {
            return self.compute_calculated_map(run, calc, smoothing);
        }
        self.find_quantity(x_quantity)
            .and_then(|q| q.sensor_ids.first())
            .and_then(|sid| self.sensors.iter().find(|s| &s.id == sid))
            .map(|s| {
                self.compute_sensor_quantity_map(run, s, x_quantity, smoothing)
                    .0
            })
            .unwrap_or_default()
    }

    pub(crate) fn compute_calculated_map(
        &self,
        run: &Run,
        calc: &CalculatedColumn,
        smoothing: SmoothingMode,
    ) -> BTreeMap<usize, f64> {
        let Some(expr) = self.compiled_calcs.get(&calc.id) else {
            return BTreeMap::new();
        };

        // Precompute per-quantity value maps for all non-calculated quantities referenced.
        let mut qty_maps: HashMap<String, BTreeMap<usize, f64>> = HashMap::new();
        for q in &self.quantities {
            if q.key == "time" || q.is_calculated {
                continue;
            }
            if let Some(first_sid) = q.sensor_ids.first()
                && let Some(sensor) = self.sensors.iter().find(|s| &s.id == first_sid)
            {
                let (m, _) = self.compute_sensor_quantity_map(run, sensor, &q.key, smoothing);
                qty_maps.insert(q.key.to_lowercase(), m);
            }
        }

        let mut out = BTreeMap::new();
        let mut vars = HashMap::new();
        for (idx, sample) in run.samples.iter().enumerate() {
            vars.clear();
            vars.insert("t".into(), sample.t);
            vars.insert("x".into(), sample.t);
            vars.insert("time".into(), sample.t);
            for (k, map) in &qty_maps {
                if let Some(&v) = map.get(&idx) {
                    vars.insert(k.clone(), v);
                }
            }
            let val = expr.evaluate_vars(&vars);
            if val.is_finite() {
                out.insert(idx, val);
            }
        }
        out
    }
}

pub(crate) fn position_measurement_for_sensor(sensor: &SensorState) -> Option<&MeasurementSpec> {
    sensor.measurements.iter().find(|m| {
        let l = m.name.to_lowercase();
        l.contains("position") || l.contains("distance") || l.contains("displacement")
    })
}

pub(crate) fn sensor_has_native_measurement(sensor: &SensorState, name: &str) -> bool {
    sensor.measurements.iter().any(|m| m.name == name)
}

fn is_velocity_like(name: &str) -> bool {
    let l = name.to_lowercase();
    l.contains("velocity") || l.contains("speed")
}

fn is_acceleration_like(name: &str) -> bool {
    name.to_lowercase().contains("accel")
}

fn normalize_unit(raw: &str) -> String {
    match raw {
        "DegC" => "°C".into(),
        "DegF" => "°F".into(),
        "mps" => "m/s".into(),
        "ms2" => "m/s²".into(),
        "radps" => "rad/s".into(),
        "radps2" => "rad/s²".into(),
        "degps" => "°/s".into(),
        "degps2" => "°/s²".into(),
        "deg" | "Deg" => "°".into(),
        "uT" => "µT".into(),
        "percent" => "%".into(),
        "Unitless" => String::new(),
        other => other.to_string(),
    }
}

/// Format a raw PASCO quantity/measurement key into a clean, readable display name with explicit
/// `X` / `Y` / `Z` axis suffixes (e.g. `"Accelerationx"` -> `"Acceleration X"`,
/// `"AngularVelocityz"` -> `"Angular Velocity Z"`).
#[must_use]
pub fn format_quantity_name(key: &str) -> String {
    match key {
        "time" => "Time".into(),
        "Accelerationx" => "Acceleration X".into(),
        "Accelerationy" => "Acceleration Y".into(),
        "Accelerationz" => "Acceleration Z".into(),
        "AccelerationResultant" => "Acceleration Resultant".into(),
        "AngularVelocity" => "Angular Velocity".into(),
        "AngularVelocityx" => "Angular Velocity X".into(),
        "AngularVelocityy" => "Angular Velocity Y".into(),
        "AngularVelocityz" => "Angular Velocity Z".into(),
        "MagneticFieldx" => "Magnetic Field X".into(),
        "MagneticFieldy" => "Magnetic Field Y".into(),
        "MagneticFieldz" => "Magnetic Field Z".into(),
        "MagneticFieldResultant" => "Magnetic Field Resultant".into(),
        other => {
            if let Some(prefix) = other.strip_suffix("Resultant")
                && !prefix.is_empty()
            {
                return format!("{prefix} Resultant");
            }
            let bytes = other.as_bytes();
            if bytes.len() >= 4
                && matches!(bytes[bytes.len() - 1], b'x' | b'y' | b'z')
                && bytes[bytes.len() - 2].is_ascii_lowercase()
                && bytes[0].is_ascii_uppercase()
            {
                let axis = (bytes[bytes.len() - 1] as char).to_ascii_uppercase();
                let stem = &other[..other.len() - 1];
                return format!("{stem} {axis}");
            }
            other.to_string()
        }
    }
}

/// Format a quantity key plus unit (e.g. `"Acceleration X (m/s²)"`).
#[must_use]
pub fn format_quantity_label(key: &str, unit: &str) -> String {
    let display = format_quantity_name(key);
    if unit.is_empty() {
        display
    } else {
        format!("{display} ({unit})")
    }
}

fn infer_default_unit(measurement: &str) -> &'static str {
    let lower = measurement.to_lowercase();
    if lower.contains("force") {
        "N"
    } else if lower.contains("distance") || lower.contains("position") || lower.contains("disp") {
        "m"
    } else if lower.contains("angularvelocity") {
        "rad/s"
    } else if lower.contains("velocity") || lower.contains("speed") {
        "m/s"
    } else if lower.contains("accel") {
        "m/s²"
    } else if lower.contains("temp") {
        "°C"
    } else if lower.contains("volt") {
        "V"
    } else if lower.contains("curr") {
        "A"
    } else if lower.contains("press") {
        "kPa"
    } else if lower.contains("mag") {
        "mT"
    } else if lower.contains("light") || lower.contains("illum") {
        "lx"
    } else if lower.contains("humid") {
        "%"
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_run_and_calculated_column_work_end_to_end() {
        let mut s = Session::new();
        s.add_simulated_sensor(SimSensorKind::Motion);
        s.fast_forward_simulation(2.0);
        assert_eq!(s.runs.len(), 1);
        assert!(s.active_sample_count() > 10);

        // Start a second run -> preserves Run 1!
        s.begin_recording().unwrap();
        assert_eq!(s.runs.len(), 2);
        s.fast_forward_simulation(1.0);
        s.stop_recording();

        // Add calculated column KineticEnergy = 0.5 * 0.5 * Velocity^2
        s.add_calculated_column("KineticEnergy", "J", "0.5 * 0.5 * Velocity^2")
            .unwrap();
        let g_id = s.add_graph().unwrap();
        s.graphs
            .iter_mut()
            .find(|g| g.id == g_id)
            .unwrap()
            .y_quantity = "KineticEnergy".into();
        let series = s.series_for_graph(g_id);
        assert_eq!(series.len(), 2); // Both Run 1 and Run 2!
        assert!(series[0].points.iter().all(|p| p.y >= 0.0));
    }

    #[test]
    fn trigger_rising_edge_and_auto_stop() {
        let mut s = Session::new();
        let sid = s.add_simulated_sensor(SimSensorKind::Force);
        s.trigger.start_trigger_enabled = true;
        s.trigger.measurement = "Force".into();
        s.trigger.edge = TriggerEdge::Rising;
        s.trigger.threshold = 3.0;
        s.trigger.auto_stop_secs = Some(0.5);
        s.begin_recording().unwrap();
        assert!(s.trigger.waiting_for_trigger);

        // Below threshold -> ignored
        let mut m = HashMap::new();
        m.insert(format!("{sid}:Force"), 2.0);
        assert!(!s.ingest_sample(0.1, m));
        assert_eq!(s.active_sample_count(), 0);

        // Crosses threshold at t=0.2 -> triggers & re-zeros time to 0.0
        let mut m2 = HashMap::new();
        m2.insert(format!("{sid}:Force"), 3.5);
        assert!(!s.ingest_sample(0.2, m2));
        assert_eq!(s.active_sample_count(), 1);
        assert!((s.active_run().samples[0].t - 0.0).abs() < 1e-9);

        // At t=0.75 (elapsed 0.55 >= 0.5) -> auto-stops
        let mut m3 = HashMap::new();
        m3.insert(format!("{sid}:Force"), 4.0);
        assert!(s.ingest_sample(0.75, m3));
        assert!(!s.recording);
    }

    #[test]
    fn trigger_respects_zero_offset_pending_zero_and_graph_flip() {
        let mut s = Session::new();
        let sid = s.add_simulated_sensor(SimSensorKind::Force);
        let gid = s.graphs[0].id;
        s.graphs[0].y_quantity = "Force".into();
        s.graphs[0].selected_sensor_ids = vec![sid.clone()];

        // Arm pending_zero before recording (raw baseline = 22.18 N like real Force Accel)
        s.zero_sensor(&sid);
        // Flip the Force graph so pulling (lower raw N) displays as positive!
        s.toggle_graph_inverted(gid);

        s.trigger.start_trigger_enabled = true;
        s.trigger.measurement = "Force".into();
        s.trigger.edge = TriggerEdge::Rising;
        s.trigger.threshold = 5.0;
        assert_eq!(s.trigger_effective_modifiers(), (true, true));
        s.begin_recording().unwrap();
        assert!(s.trigger.waiting_for_trigger);

        // Resting sample (raw 22.18 N) captures zero offset -> effective 0.0 N -> must NOT fire!
        let mut rest = HashMap::new();
        rest.insert(format!("{sid}:Force"), 22.18);
        assert!(!s.ingest_sample(0.0, rest));
        assert!(s.trigger.waiting_for_trigger);
        assert_eq!(s.active_sample_count(), 0);

        // Pushing (+10 N raw = 32.18 N -> -10.0 N flipped) -> must NOT fire on Rising +5 N!
        let mut push = HashMap::new();
        push.insert(format!("{sid}:Force"), 32.18);
        assert!(!s.ingest_sample(0.1, push));
        assert!(s.trigger.waiting_for_trigger);
        assert_eq!(s.active_sample_count(), 0);

        // Pulling (-6 N raw = 16.18 N -> +6.0 N flipped) -> crosses Rising +5 N and FIRES!
        let mut pull = HashMap::new();
        pull.insert(format!("{sid}:Force"), 16.18);
        assert!(!s.ingest_sample(0.2, pull));
        assert!(!s.trigger.waiting_for_trigger);
        assert_eq!(s.active_sample_count(), 1);
        assert!((s.active_run().samples[0].t - 0.0).abs() < 1e-9);
    }

    #[test]
    fn start_delay_and_stop_value_trigger_work_with_backward_compat_json() {
        // Verify legacy v1 TriggerConfig JSON (missing new fields) still deserializes cleanly.
        let legacy_json = r#"{
            "start_trigger_enabled": true,
            "source_sensor_id": null,
            "measurement": "Force",
            "edge": "Rising",
            "threshold": 5.0,
            "auto_stop_secs": null
        }"#;
        let legacy: TriggerConfig = serde_json::from_str(legacy_json).expect("legacy trigger json");
        assert!(legacy.start_trigger_enabled);
        assert_eq!(legacy.start_delay_secs, None);
        assert!(!legacy.stop_trigger_enabled);

        // Now test Start Delay (1.0 s) + Start Value (Rising 5 N) + Stop Value (Falling 1 N)
        let mut s = Session::new();
        let sid = s.add_simulated_sensor(SimSensorKind::Force);
        s.trigger.start_delay_secs = Some(1.0);
        s.trigger.start_trigger_enabled = true;
        s.trigger.measurement = "Force".into();
        s.trigger.edge = TriggerEdge::Rising;
        s.trigger.threshold = 5.0;
        s.trigger.stop_trigger_enabled = true;
        s.trigger.stop_measurement = "Force".into();
        s.trigger.stop_edge = TriggerEdge::Falling;
        s.trigger.stop_threshold = 1.0;
        assert!(s.trigger.is_any_enabled());

        s.begin_recording().unwrap();
        assert!(s.trigger.waiting_for_trigger);

        let sample = |v: f64| {
            let mut m = HashMap::new();
            m.insert(format!("{sid}:Force"), v);
            m
        };

        // Even high force during the 1.0 s start delay does NOT trigger early.
        assert!(!s.ingest_sample(0.0, sample(8.0)));
        assert!(!s.ingest_sample(0.5, sample(8.0)));
        assert!(s.trigger.waiting_for_trigger);
        assert_eq!(s.active_sample_count(), 0);

        // After 1.0 s delay, resting 0.5 N still waits for Rising 5.0 N.
        assert!(!s.ingest_sample(1.0, sample(0.5)));
        assert!(s.trigger.waiting_for_trigger);

        // Crosses Rising 5.0 N at raw_t=1.2 -> starts recording at t=0.0!
        assert!(!s.ingest_sample(1.2, sample(6.0)));
        assert!(!s.trigger.waiting_for_trigger);
        assert!(s.recording);
        assert_eq!(s.active_sample_count(), 1);
        assert!((s.active_run().samples[0].t - 0.0).abs() < 1e-9);

        // Still above 1.0 N -> keeps recording.
        assert!(!s.ingest_sample(1.3, sample(2.0)));
        assert!(s.recording);
        assert_eq!(s.active_sample_count(), 2);

        // Crosses Falling 1.0 N -> keeps the crossing sample and stops recording!
        assert!(s.ingest_sample(1.4, sample(0.8)));
        assert!(!s.recording);
        assert_eq!(s.active_sample_count(), 3);
        assert!((s.active_run().samples[2].t - 0.2).abs() < 1e-9);
    }

    #[test]
    fn fft_view_bounds_are_independent_of_time_domain_view() {
        let mut s = Session::new();
        let g1 = s.graphs[0].id;
        let g2 = s.add_graph().unwrap();
        s.lock_x_axes = true;
        s.lock_y_axes = false;

        // Set normal time-domain view on g1 (syncs X to g2 because lock_x_axes = true).
        s.set_graph_view(g1, Some((1.0, 4.0)), Some((-2.0, 2.0)));
        assert_eq!(s.graphs[0].view_x, Some((1.0, 4.0)));
        assert_eq!(s.graphs[1].view_x, Some((1.0, 4.0)));

        // Switch g1 to FFT mode and zoom FFT axes; time-domain bounds stay untouched,
        // and non-FFT g2 does not get overwritten by FFT frequency bounds.
        s.graphs[0].show_fft = true;
        s.set_graph_view(g1, Some((0.0, 5.0)), Some((0.0, 0.8)));
        assert_eq!(s.graphs[0].fft_view_x, Some((0.0, 5.0)));
        assert_eq!(s.graphs[0].fft_view_y, Some((0.0, 0.8)));
        assert_eq!(s.graphs[0].view_x, Some((1.0, 4.0)));
        assert_eq!(s.graphs[1].fft_view_x, None);

        // If g2 is also in FFT mode, locked X syncs FFT frequency bounds between them.
        s.graphs[1].show_fft = true;
        s.set_graph_view(g1, Some((0.5, 3.0)), None);
        assert_eq!(s.graphs[0].fft_view_x, Some((0.5, 3.0)));
        assert_eq!(s.graphs[1].fft_view_x, Some((0.5, 3.0)));

        // Resetting FFT graph resets only FFT bounds, preserving normal view_x/view_y.
        s.reset_graph_view(g1);
        assert_eq!(s.graphs[0].fft_view_x, None);
        assert_eq!(s.graphs[0].fft_view_y, None);
        assert_eq!(s.graphs[1].fft_view_x, None);
        assert_eq!(s.graphs[0].view_x, Some((1.0, 4.0)));

        // Reset all clears both normal and FFT bounds.
        s.set_graph_view(g1, Some((0.2, 2.5)), Some((0.0, 1.0)));
        s.reset_all_views();
        assert_eq!(s.graphs[0].view_x, None);
        assert_eq!(s.graphs[0].view_y, None);
        assert_eq!(s.graphs[0].fft_view_x, None);
        assert_eq!(s.graphs[0].fft_view_y, None);
        assert_eq!(g2, s.graphs[1].id);
    }

    #[test]
    fn disconnected_sensor_preserves_recorded_graphs_and_recovers_from_saved_runs() {
        let mut s = Session::new();
        let addr = "E4:E1:12:6C:75:80".to_string();
        s.upsert_connected_sensor(SensorState {
            id: addr.clone(),
            address: addr.clone(),
            name: "Force Accel 107-968".into(),
            serial: "107-968".into(),
            connected: true,
            connecting: false,
            simulated: false,
            sim_type: None,
            sim_variant: 0,
            node_kind: NodeKind::Standard,
            color_index: 0,
            custom_color: None,
            battery_level: Some(85),
            pending_zero: false,
            zero_offsets: HashMap::new(),
            custom_formula: None,
            measurements: vec![MeasurementSpec::new("Force", "N")],
        });
        let mut vals = HashMap::new();
        vals.insert(format!("{addr}:Force"), -3.52);
        s.ingest_sample(0.0, vals.clone());
        s.ingest_sample(0.1, vals);

        // Disconnecting a sensor with recorded samples keeps it plottable on graphs!
        s.mark_sensor_disconnected(&addr);
        assert_eq!(s.connected_count(), 0);
        assert_eq!(s.sensors.len(), 1);
        assert!(!s.sensors[0].connected);
        let series = s.series_for_graph(1);
        assert_eq!(series.len(), 1);
        assert_eq!(series[0].points.len(), 2);

        // Simulate loading an older .pascoplot file saved with `"sensors": []` and `y_quantity: "time"`
        s.sensors.clear();
        s.graphs[0].y_quantity = "time".into();
        s.graphs[0].selected_sensor_ids.clear();
        s.recompile_expressions();
        assert_eq!(s.sensors.len(), 1);
        assert_eq!(s.sensors[0].id, addr);
        assert_eq!(s.quantity_unit("Force"), "N");
        assert_eq!(s.graphs[0].y_quantity, "Force");
        assert_eq!(s.series_for_graph(1).len(), 1);
    }

    #[test]
    fn quantity_display_names_and_unit_normalization_are_clear() {
        assert_eq!(format_quantity_name("time"), "Time");
        assert_eq!(format_quantity_name("Accelerationx"), "Acceleration X");
        assert_eq!(format_quantity_name("Accelerationy"), "Acceleration Y");
        assert_eq!(format_quantity_name("Accelerationz"), "Acceleration Z");
        assert_eq!(
            format_quantity_name("AccelerationResultant"),
            "Acceleration Resultant"
        );
        assert_eq!(
            format_quantity_name("AngularVelocityx"),
            "Angular Velocity X"
        );
        assert_eq!(
            format_quantity_name("AngularVelocityz"),
            "Angular Velocity Z"
        );
        assert_eq!(
            format_quantity_label("AngularVelocityz", &normalize_unit("degps")),
            "Angular Velocity Z (°/s)"
        );
    }

    #[test]
    fn follow_live_rolls_manual_time_window_and_per_graph_flip_is_isolated() {
        let mut s = Session::new();
        s.add_simulated_sensor(SimSensorKind::Force);
        let g2 = s.add_graph().unwrap();
        assert!(s.graphs[0].follow_live);
        assert!(s.graphs[1].follow_live);
        assert!(!s.graphs[0].inverted);
        assert!(!s.graphs[1].inverted);

        // Start recording and ingest samples up to t = 10.0 s.
        s.begin_recording().unwrap();
        let sid = s.sensors[0].id.clone();
        let make_vals = |f: f64, a: f64| {
            let mut m = HashMap::new();
            m.insert(format!("{sid}:Force"), f);
            m.insert(format!("{sid}:Accelerationx"), a);
            m
        };
        s.ingest_sample(0.0, make_vals(10.0, 2.0));
        s.ingest_sample(10.0, make_vals(12.0, 3.0));

        // Manually rescale X to a 4 s window while recording & follow_live is ON:
        // must immediately anchor the 4 s window to live edge [6.0, 10.0].
        s.set_graph_view(1, Some((1.0, 5.0)), Some((-5.0, 20.0)));
        assert_eq!(s.graphs[0].view_x, Some((6.0, 10.0)));

        // Next live sample at t = 12.5 s rolls the 4 s window to [8.5, 12.5].
        s.ingest_sample(12.5, make_vals(14.0, 4.0));
        assert_eq!(s.graphs[0].view_x, Some((8.5, 12.5)));

        // Pausing follow_live keeps the window frozen when new samples arrive.
        s.set_graph_follow_live(1, false);
        s.ingest_sample(15.0, make_vals(16.0, 5.0));
        assert_eq!(s.graphs[0].view_x, Some((8.5, 12.5)));

        // Re-enabling follow_live snaps immediately back to live [11.0, 15.0].
        s.set_graph_follow_live(1, true);
        assert_eq!(s.graphs[0].view_x, Some((11.0, 15.0)));

        // Flip ONLY graph 1: graph 1 Y values & view_y invert, graph 2 stays untouched!
        let g1_before = s.series_for_graph(1)[0].points[0].y;
        let g2_before = s.series_for_graph(g2)[0].points[0].y;
        s.toggle_graph_inverted(1);
        assert!(s.graphs[0].inverted);
        assert!(!s.graphs[1].inverted);
        assert_eq!(s.graphs[0].view_y, Some((-20.0, 5.0)));
        assert!((s.series_for_graph(1)[0].points[0].y + g1_before).abs() < 1e-9);
        assert!((s.series_for_graph(g2)[0].points[0].y - g2_before).abs() < 1e-9);
    }
}
