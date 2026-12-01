//! Atomic CSV export/import (backwards-compatible with C++ `pascoplot`), `.pascoplot` JSON
//! session persistence, and standalone SVG + high-DPI PNG graph export.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::analysis::AnalysisMode;
use crate::kinematics::{SmoothingMode, derive_unit};
use crate::session::{
    CalculatedColumn, GraphConfig, MeasurementSpec, NodeKind, PlotSeries, Run, Sample, SensorState,
    Session, TriggerConfig, format_quantity_label, position_measurement_for_sensor,
    sensor_has_native_measurement,
};

/// Current `.pascoplot` JSON project format schema version.
///
/// Bump this ONLY on breaking schema changes (additive fields should use `#[serde(default)]`
/// without bumping), and add a corresponding migration branch in [`load_project`].
pub const PROJECT_FORMAT_VERSION: u32 = 1;

fn default_true() -> bool {
    true
}

/// Serialized `.pascoplot` project bundle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectFile {
    /// Format schema version ([`PROJECT_FORMAT_VERSION`]).
    pub version: u32,
    /// `pascoplot` application version that wrote this file (e.g. `"0.2.0"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    /// Sensors (BLE metadata, custom colors, zero offsets, custom formulas).
    pub sensors: Vec<SensorState>,
    /// Live calculated columns.
    pub calculated_columns: Vec<CalculatedColumn>,
    /// Recorded runs.
    pub runs: Vec<Run>,
    /// Active run ID.
    pub active_run_id: usize,
    /// Graph configurations.
    pub graphs: Vec<GraphConfig>,
    /// Recording trigger settings.
    pub trigger: TriggerConfig,
    /// Recording rate in Hz.
    pub sample_rate_hz: u32,
    /// Synchronize X axis zoom/pan across graphs.
    #[serde(default = "default_true")]
    pub lock_x_axes: bool,
    /// Synchronize Y axis zoom/pan across graphs.
    #[serde(default)]
    pub lock_y_axes: bool,
    /// Optional serialized tiling/tab workspace layout (splits, tabs, shares, data table, preset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_layout: Option<serde_json::Value>,
}

/// Write bytes atomically via sibling temporary file + rename.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("pascoplot");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}", std::process::id()));
    fs::write(&tmp_path, bytes).map_err(|e| format!("failed to write temp file: {e}"))?;
    fs::rename(&tmp_path, path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("failed to finalize file: {e}")
    })
}

/// Save the full session as a `.pascoplot` JSON project file atomically.
///
/// Unconnected bystander sensors discovered during classroom scans (with no recorded data) are
/// omitted so saved projects stay clean.
pub fn save_project(session: &Session, path: &Path) -> Result<(), String> {
    let saved_sensors: Vec<SensorState> = session
        .sensors
        .iter()
        .filter(|s| session.sensor_is_plottable(s))
        .cloned()
        .collect();
    let bundle = ProjectFile {
        version: PROJECT_FORMAT_VERSION,
        app_version: Some(env!("CARGO_PKG_VERSION").to_string()),
        sensors: saved_sensors,
        calculated_columns: session.calculated_columns.clone(),
        runs: session.runs.clone(),
        active_run_id: session.active_run_id,
        graphs: session.graphs.clone(),
        trigger: session.trigger.clone(),
        sample_rate_hz: session.sample_rate_hz,
        lock_x_axes: session.lock_x_axes,
        lock_y_axes: session.lock_y_axes,
        workspace_layout: session.workspace_layout.clone(),
    };
    let json = serde_json::to_string_pretty(&bundle)
        .map_err(|e| format!("failed to serialize project: {e}"))?;
    write_atomic(path, json.as_bytes())
}

/// Load a `.pascoplot` JSON project file into a fresh [`Session`].
pub fn load_project(path: &Path) -> Result<Session, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("failed to read project: {e}"))?;
    let bundle: ProjectFile =
        serde_json::from_str(&raw).map_err(|e| format!("invalid project file: {e}"))?;

    if bundle.version > PROJECT_FORMAT_VERSION {
        let by = bundle
            .app_version
            .as_deref()
            .map(|v| format!(" (saved by PascoPlot v{v})"))
            .unwrap_or_default();
        return Err(format!(
            "Project format v{} is newer than supported v{}{by} — please update PascoPlot.",
            bundle.version, PROJECT_FORMAT_VERSION
        ));
    }

    let mut session = Session::new();
    if !bundle.runs.is_empty() {
        session.runs = bundle.runs;
        session.active_run_id = bundle.active_run_id;
    }
    session.sensors = bundle.sensors;
    // Mark real BLE sensors offline on reopen (data stays plotted/analyzable & can reconnect),
    // and drop any stray unconnected bystander sensors from older saves that have no data.
    for s in &mut session.sensors {
        if !s.simulated {
            s.connected = false;
            s.connecting = false;
            s.battery_level = None;
        }
    }
    let keep_ids: Vec<String> = session
        .sensors
        .iter()
        .filter(|s| s.simulated || session.sensor_has_recorded_data(&s.id))
        .map(|s| s.id.clone())
        .collect();
    session.sensors.retain(|s| keep_ids.contains(&s.id));

    session.calculated_columns = bundle.calculated_columns;
    if !bundle.graphs.is_empty() {
        session.graphs = bundle.graphs;
    }
    session.trigger = bundle.trigger;
    session.sample_rate_hz = bundle.sample_rate_hz;
    session.lock_x_axes = bundle.lock_x_axes;
    session.lock_y_axes = bundle.lock_y_axes;
    session.workspace_layout = bundle.workspace_layout;
    session.dirty = false;
    session.recompile_expressions();
    session.status_message = format!(
        "Loaded {}",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("project")
    );
    Ok(session)
}

/// Export the active run (or all visible runs when multiple runs contain data) to CSV atomically.
///
/// Column headers match the C++ `pascoplot` format (`Time (s)`, `Sensor · Quantity (unit)`).
pub fn export_csv(session: &Session, path: &Path) -> Result<(), String> {
    let visible_runs: Vec<&Run> = session
        .runs
        .iter()
        .filter(|r| r.visible && !r.samples.is_empty())
        .collect();
    if visible_runs.is_empty() {
        return Err("There is no recorded data to export yet.".into());
    }

    let multi_run = visible_runs.len() > 1;
    let multi_sensor = session
        .sensors
        .iter()
        .filter(|s| session.sensor_is_plottable(s))
        .count()
        > 1;

    struct ColDesc {
        header: String,
        per_run: Vec<BTreeMap<usize, f64>>,
    }

    let mut cols: Vec<ColDesc> = Vec::new();

    for s in &session.sensors {
        if !session.sensor_is_plottable(s) {
            continue;
        }
        for m in &s.measurements {
            let per_run: Vec<BTreeMap<usize, f64>> = visible_runs
                .iter()
                .map(|r| {
                    session
                        .compute_sensor_quantity_map(r, s, &m.name, SmoothingMode::None)
                        .0
                })
                .collect();
            if per_run.iter().all(BTreeMap::is_empty) {
                continue;
            }
            let base = format_quantity_label(&m.name, &m.unit);
            let header = if multi_sensor {
                format!("{} · {base}", s.name)
            } else {
                base
            };
            cols.push(ColDesc { header, per_run });
        }
        if let Some(pos_m) = position_measurement_for_sensor(s) {
            if !sensor_has_native_measurement(s, "Velocity") {
                let u = derive_unit(&pos_m.unit, 1);
                let base = format!("Velocity ({u})");
                let header = if multi_sensor {
                    format!("{} · {base}", s.name)
                } else {
                    base
                };
                let per_run = visible_runs
                    .iter()
                    .map(|r| {
                        session
                            .compute_sensor_quantity_map(r, s, "Velocity", SmoothingMode::None)
                            .0
                    })
                    .collect();
                cols.push(ColDesc { header, per_run });
            }
            if !sensor_has_native_measurement(s, "Acceleration") {
                let u = derive_unit(&pos_m.unit, 2);
                let base = format!("Acceleration ({u})");
                let header = if multi_sensor {
                    format!("{} · {base}", s.name)
                } else {
                    base
                };
                let per_run = visible_runs
                    .iter()
                    .map(|r| {
                        session
                            .compute_sensor_quantity_map(r, s, "Acceleration", SmoothingMode::None)
                            .0
                    })
                    .collect();
                cols.push(ColDesc { header, per_run });
            }
        }
    }

    for calc in &session.calculated_columns {
        let header = if calc.unit.is_empty() {
            calc.name.clone()
        } else {
            format!("{} ({})", calc.name, calc.unit)
        };
        let per_run = visible_runs
            .iter()
            .map(|r| session.compute_calculated_map(r, calc, SmoothingMode::None))
            .collect();
        cols.push(ColDesc { header, per_run });
    }

    let mut out = String::new();
    let mut headers = Vec::new();
    if multi_run {
        headers.push("Run".to_string());
    }
    headers.push("Time (s)".to_string());
    for c in &cols {
        headers.push(escape_csv_field(&c.header));
    }
    out.push_str(&headers.join(","));
    out.push('\n');

    for (r_idx, run) in visible_runs.iter().enumerate() {
        for (i, sample) in run.samples.iter().enumerate() {
            let mut row = Vec::with_capacity(cols.len() + 2);
            if multi_run {
                row.push(escape_csv_field(&run.name));
            }
            row.push(format_num(sample.t));
            for col in &cols {
                match col.per_run[r_idx].get(&i) {
                    Some(&v) => row.push(format_num(v)),
                    None => row.push(String::new()),
                }
            }
            out.push_str(&row.join(","));
            out.push('\n');
        }
    }

    write_atomic(path, out.as_bytes())
}

/// Import a CSV file (including CSVs exported by C++ `pascoplot` or multi-run CSVs) into `session`.
pub fn import_csv(session: &mut Session, path: &Path) -> Result<(), String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("failed to open CSV: {e}"))?;
    let mut lines = raw.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(header_line) = lines.next() else {
        return Err("Empty CSV file".into());
    };
    let headers = parse_csv_line(header_line);
    if headers.len() < 2 {
        return Err("CSV needs at least two columns".into());
    }

    let fallback_sensor = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Imported")
        .to_string();

    struct ColSpec {
        sensor_name: String,
        measurement: String,
        unit: String,
        is_time: bool,
        is_run: bool,
    }

    let mut cols = Vec::with_capacity(headers.len());
    let mut time_col: Option<usize> = None;
    let mut run_col: Option<usize> = None;

    for (idx, h) in headers.iter().enumerate() {
        let mut h_str = h.as_str();
        if run_col.is_none() && h_str.eq_ignore_ascii_case("run") {
            run_col = Some(idx);
            cols.push(ColSpec {
                sensor_name: String::new(),
                measurement: "Run".into(),
                unit: String::new(),
                is_time: false,
                is_run: true,
            });
            continue;
        }
        let (sensor_name, rest) = if let Some((left, right)) = h_str.split_once(" · ") {
            (left.trim().to_string(), right.trim())
        } else {
            (fallback_sensor.clone(), h_str.trim())
        };
        h_str = rest;
        let (measurement, unit) = split_unit(h_str, idx);
        let is_time = time_col.is_none() && measurement.eq_ignore_ascii_case("time");
        if is_time {
            time_col = Some(idx);
        }
        cols.push(ColSpec {
            sensor_name,
            measurement,
            unit,
            is_time,
            is_run: false,
        });
    }

    if time_col.is_none()
        && let Some(first_non_run) = cols.iter().position(|c| !c.is_run)
    {
        cols[first_non_run].is_time = true;
        time_col = Some(first_non_run);
    }
    let t_idx = time_col.unwrap_or(0);

    // Group non-time/non-run columns into virtual sensors.
    let mut csv_sensors: HashMap<String, SensorState> = HashMap::new();
    let mut sensor_order: Vec<String> = Vec::new();
    for col in &cols {
        if col.is_time || col.is_run {
            continue;
        }
        if !csv_sensors.contains_key(&col.sensor_name) {
            let sid = format!("csv-{}", sensor_order.len() + 1);
            sensor_order.push(col.sensor_name.clone());
            csv_sensors.insert(
                col.sensor_name.clone(),
                SensorState {
                    id: sid.clone(),
                    address: sid,
                    name: col.sensor_name.clone(),
                    serial: "CSV".into(),
                    connected: true,
                    connecting: false,
                    simulated: true,
                    sim_type: Some("csv".into()),
                    sim_variant: 0,
                    node_kind: NodeKind::Standard,
                    color_index: 0,
                    custom_color: None,
                    battery_level: None,
                    pending_zero: false,
                    zero_offsets: HashMap::new(),
                    custom_formula: None,
                    measurements: Vec::new(),
                },
            );
        }
        if let Some(s) = csv_sensors.get_mut(&col.sensor_name) {
            s.measurements
                .push(MeasurementSpec::new(&col.measurement, &col.unit));
        }
    }

    let mut run_order: Vec<String> = Vec::new();
    let mut run_samples: HashMap<String, Vec<Sample>> = HashMap::new();

    for line in lines {
        let fields = parse_csv_line(line);
        if fields.len() < 2 {
            continue;
        }
        let Ok(t) = fields.get(t_idx).unwrap_or(&String::new()).parse::<f64>() else {
            continue;
        };
        let run_name = run_col
            .and_then(|ri| fields.get(ri))
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| "Run 1".into());
        if !run_samples.contains_key(&run_name) {
            run_order.push(run_name.clone());
            run_samples.insert(run_name.clone(), Vec::new());
        }

        let mut values = HashMap::new();
        for (c_idx, col) in cols.iter().enumerate() {
            if col.is_time || col.is_run {
                continue;
            }
            if let Some(raw_val) = fields.get(c_idx)
                && let Ok(v) = raw_val.parse::<f64>()
                && let Some(sensor) = csv_sensors.get(&col.sensor_name)
            {
                values.insert(format!("{}:{}", sensor.id, col.measurement), v);
            }
        }
        if let Some(vec) = run_samples.get_mut(&run_name) {
            vec.push(Sample { t, values });
        }
    }

    if run_order.is_empty() {
        return Err("No valid numeric rows found in CSV".into());
    }

    session.clear_all_data();
    session.sensors.clear();
    for sname in sensor_order {
        if let Some(sensor) = csv_sensors.remove(&sname) {
            session.upsert_connected_sensor(sensor);
        }
    }

    session.runs.clear();
    for (idx, rname) in run_order.into_iter().enumerate() {
        let id = idx + 1;
        let samples = run_samples.remove(&rname).unwrap_or_default();
        session.runs.push(Run {
            id,
            name: rname,
            visible: true,
            samples,
        });
        session.active_run_id = id;
    }
    session.dirty = false;
    session.rebuild_quantities();
    session.status_message = format!(
        "Loaded {}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("CSV")
    );
    Ok(())
}

/// Theme colors passed to standalone SVG/PNG graph export.
#[derive(Debug, Clone)]
pub struct ExportStyle {
    /// Background color (`"#16161a"` or `"#ffffff"`).
    pub bg: String,
    /// Gridline color.
    pub grid: String,
    /// Primary text color.
    pub text: String,
    /// Muted axis label color.
    pub muted: String,
    /// Fallback series hex palette.
    pub palette: Vec<String>,
    /// Font size multiplier for exported axes, legend, and calculation footer (`1.0` = default).
    pub font_scale: f32,
}

impl Default for ExportStyle {
    fn default() -> Self {
        Self {
            bg: "#ffffff".into(),
            grid: "#d8dce6".into(),
            text: "#18181b".into(),
            muted: "#52525b".into(),
            palette: vec![
                "#2563eb".into(),
                "#0891b2".into(),
                "#dc2626".into(),
                "#16a34a".into(),
                "#9333ea".into(),
                "#ea580c".into(),
            ],
            font_scale: 1.0,
        }
    }
}

/// Render a graph from `session` as a standalone vector SVG string suitable for lab reports.
#[must_use]
pub fn render_graph_svg(
    session: &Session,
    graph_id: usize,
    width: u32,
    height: u32,
    style: &ExportStyle,
) -> String {
    let g = session.graphs.iter().find(|g| g.id == graph_id);
    let series = session.series_for_graph(graph_id);
    let analyses = session.analyses_for_graph(graph_id, &series);
    let active_range = g.and_then(|cfg| cfg.range);

    let fs = f64::from(style.font_scale.clamp(0.8, 2.2));
    let tick_font = 11.0 * fs;
    let axis_font = 12.0 * fs;
    let legend_font = 12.0 * fs;
    let range_font = 11.5 * fs;
    let calc_font = 12.5 * fs;
    let footer_row_h = 20.0 * fs + 2.0;

    let has_footer = !analyses.is_empty() || active_range.is_some();
    let footer_rows = analyses.len().max(usize::from(active_range.is_some()));
    let footer_h = if has_footer {
        16.0 + 6.0 * fs + footer_rows as f64 * footer_row_h
    } else {
        0.0
    };

    let w_u32 = width.max(320);
    let base_h_u32 = height.max(200);
    let left = 56.0 * fs + 16.0;
    let right = 24.0;
    let top = 28.0 * fs + 12.0;
    let x_axis_pad = 40.0 * fs + 10.0;
    let bottom = x_axis_pad + footer_h;
    // Grow total height only if many calculation rows would squeeze the plot area too tightly.
    let min_total_h = (top + 220.0 + bottom).ceil() as u32;
    let h_u32 = base_h_u32.max(min_total_h);
    let w = f64::from(w_u32);
    let h = f64::from(h_u32);
    let plot_w = (w - left - right).max(40.0);
    let plot_h = (h - top - bottom).max(40.0);

    let (x_label, y_label) = match g {
        Some(cfg) => {
            let xu = session.quantity_unit(&cfg.x_quantity);
            let yu = session.quantity_unit(&cfg.y_quantity);
            (
                format_quantity_label(&cfg.x_quantity, xu),
                format_quantity_label(&cfg.y_quantity, yu),
            )
        }
        None => ("X".into(), "Y".into()),
    };

    let (x_min, x_max, y_min, y_max) = compute_export_bounds(g, &series);

    let map_x = |x: f64| left + ((x - x_min) / (x_max - x_min)) * plot_w;
    let map_y = |y: f64| top + plot_h - ((y - y_min) / (y_max - y_min)) * plot_h;

    let mut svg = String::new();
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w_u32}" height="{h_u32}" viewBox="0 0 {w_u32} {h_u32}">"#
    );
    let _ = writeln!(
        svg,
        r#"  <rect x="0" y="0" width="{w_u32}" height="{h_u32}" fill="{}"/>"#,
        style.bg
    );
    let _ = writeln!(
        svg,
        r#"  <defs><clipPath id="plot-clip"><rect x="{left:.1}" y="{top:.1}" width="{plot_w:.1}" height="{plot_h:.1}"/></clipPath></defs>"#
    );

    // Grid & ticks
    let x_step = nice_step(x_max - x_min, 6);
    let y_step = nice_step(y_max - y_min, 5);

    let mut xv = (x_min / x_step).ceil() * x_step;
    while xv <= x_max + x_step * 1e-6 {
        let px = map_x(xv);
        let _ = writeln!(
            svg,
            r#"  <line x1="{px:.1}" y1="{top:.1}" x2="{px:.1}" y2="{:.1}" stroke="{}" stroke-width="1"/>"#,
            top + plot_h,
            style.grid
        );
        let _ = writeln!(
            svg,
            r#"  <text x="{px:.1}" y="{:.1}" fill="{}" font-family="sans-serif" font-size="{tick_font:.1}" text-anchor="middle">{}</text>"#,
            top + plot_h + tick_font + 5.0,
            style.muted,
            format_tick(xv, x_step)
        );
        xv += x_step;
    }

    let mut yv = (y_min / y_step).ceil() * y_step;
    while yv <= y_max + y_step * 1e-6 {
        let py = map_y(yv);
        let _ = writeln!(
            svg,
            r#"  <line x1="{left:.1}" y1="{py:.1}" x2="{:.1}" y2="{py:.1}" stroke="{}" stroke-width="1"/>"#,
            left + plot_w,
            style.grid
        );
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" fill="{}" font-family="sans-serif" font-size="{tick_font:.1}" text-anchor="end">{}</text>"#,
            left - 8.0,
            py + tick_font * 0.36,
            style.muted,
            format_tick(yv, y_step)
        );
        yv += y_step;
    }

    // Plot border
    let _ = writeln!(
        svg,
        r#"  <rect x="{left:.1}" y="{top:.1}" width="{plot_w:.1}" height="{plot_h:.1}" fill="none" stroke="{}" stroke-width="1"/>"#,
        style.grid
    );

    // Clipped curves, range band & analysis overlays
    let _ = writeln!(svg, r#"  <g clip-path="url(#plot-clip)">"#);

    if let Some((r0, r1)) = active_range {
        let rx0 = map_x(r0).clamp(left, left + plot_w);
        let rx1 = map_x(r1).clamp(left, left + plot_w);
        let rw = (rx1 - rx0).max(0.0);
        let band_col = series_hex(style, 0, None);
        let _ = writeln!(
            svg,
            r#"    <rect x="{rx0:.1}" y="{top:.1}" width="{rw:.1}" height="{plot_h:.1}" fill="{band_col}" fill-opacity="0.12"/>"#
        );
        let _ = writeln!(
            svg,
            r#"    <line x1="{rx0:.1}" y1="{top:.1}" x2="{rx0:.1}" y2="{:.1}" stroke="{band_col}" stroke-opacity="0.7" stroke-width="1.2"/>"#,
            top + plot_h
        );
        let _ = writeln!(
            svg,
            r#"    <line x1="{rx1:.1}" y1="{top:.1}" x2="{rx1:.1}" y2="{:.1}" stroke="{band_col}" stroke-opacity="0.7" stroke-width="1.2"/>"#,
            top + plot_h
        );
    }

    for entry in &analyses {
        if !entry.result.valid || entry.result.curve.len() < 2 {
            continue;
        }
        let col = series_hex(style, entry.color_index, entry.custom_color.as_deref());
        if entry.result.mode == AnalysisMode::Integral {
            let mut d = String::new();
            let base_y = map_y(0.0_f64.clamp(y_min, y_max));
            let first = entry.result.curve[0];
            let _ = write!(d, "M {:.1} {:.1}", map_x(first.0), base_y);
            for &(x, y) in &entry.result.curve {
                let _ = write!(d, " L {:.1} {:.1}", map_x(x), map_y(y));
            }
            let last = entry.result.curve[entry.result.curve.len() - 1];
            let _ = write!(d, " L {:.1} {:.1} Z", map_x(last.0), base_y);
            let _ = writeln!(
                svg,
                r#"    <path d="{d}" fill="{col}" fill-opacity="0.22" stroke="none"/>"#
            );
        } else {
            let mut pts_str = String::new();
            for &(x, y) in &entry.result.curve {
                let _ = write!(pts_str, "{:.1},{:.1} ", map_x(x), map_y(y));
            }
            let _ = writeln!(
                svg,
                r#"    <polyline points="{pts_str}" fill="none" stroke="{col}" stroke-width="2" stroke-dasharray="6,4"/>"#
            );
        }
    }

    for s in &series {
        if s.points.len() < 2 {
            continue;
        }
        let col = series_hex(style, s.color_index, s.custom_color.as_deref());
        let opacity = if s.is_active_run { "1.0" } else { "0.45" };
        let mut pts_str = String::new();
        for p in &s.points {
            let _ = write!(pts_str, "{:.1},{:.1} ", map_x(p.x), map_y(p.y));
        }
        let _ = writeln!(
            svg,
            r#"    <polyline points="{pts_str}" fill="none" stroke="{col}" stroke-opacity="{opacity}" stroke-width="2.2" stroke-linejoin="round" stroke-linecap="round"/>"#
        );
    }
    let _ = writeln!(svg, "  </g>");

    // Axis titles & legend
    let _ = writeln!(
        svg,
        r#"  <text x="{:.1}" y="{:.1}" fill="{}" font-family="sans-serif" font-size="{axis_font:.1}" text-anchor="middle">{}</text>"#,
        left + plot_w / 2.0,
        top + plot_h + tick_font + axis_font + 13.0,
        style.text,
        escape_xml(&x_label)
    );
    let y_title_x = (axis_font + 4.0).max(16.0);
    let _ = writeln!(
        svg,
        r#"  <text x="{y_title_x:.1}" y="{:.1}" fill="{}" font-family="sans-serif" font-size="{axis_font:.1}" text-anchor="middle" transform="rotate(-90 {y_title_x:.1} {:.1})">{}</text>"#,
        top + plot_h / 2.0,
        style.text,
        top + plot_h / 2.0,
        escape_xml(&y_label)
    );

    let legend_y = top - 12.0 * fs.min(1.3);
    let mut legend_x = left;
    for s in &series {
        let col = series_hex(style, s.color_index, s.custom_color.as_deref());
        let _ = writeln!(
            svg,
            r#"  <circle cx="{:.1}" cy="{:.1}" r="4" fill="{col}"/>"#,
            legend_x + 4.0,
            legend_y - legend_font * 0.33
        );
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{legend_y:.1}" fill="{}" font-family="sans-serif" font-size="{legend_font:.1}">{}</text>"#,
            legend_x + 12.0,
            style.text,
            escape_xml(&s.label)
        );
        legend_x += 28.0 + s.label.len() as f64 * (7.2 * fs);
    }

    // Calculations / Analysis summary footer below the graph
    if has_footer {
        let sep_y = top + plot_h + x_axis_pad;
        let _ = writeln!(
            svg,
            r#"  <line x1="{left:.1}" y1="{sep_y:.1}" x2="{:.1}" y2="{sep_y:.1}" stroke="{}" stroke-width="1"/>"#,
            left + plot_w,
            style.grid
        );

        let first_row_y = sep_y + calc_font + 8.0;
        if let Some((r0, r1)) = active_range {
            let _ = writeln!(
                svg,
                r#"  <text x="{:.1}" y="{first_row_y:.1}" fill="{}" font-family="sans-serif" font-size="{range_font:.1}" text-anchor="end">{}</text>"#,
                left + plot_w,
                style.muted,
                escape_xml(&format!("Range: [{r0:.2}, {r1:.2}]"))
            );
        }

        for (idx, entry) in analyses.iter().enumerate() {
            let row_y = first_row_y + idx as f64 * footer_row_h;
            let col = series_hex(style, entry.color_index, entry.custom_color.as_deref());
            let summary = entry.result.summary();
            let _ = writeln!(
                svg,
                r#"  <circle cx="{:.1}" cy="{:.1}" r="4" fill="{col}"/>"#,
                left + 4.0,
                row_y - calc_font * 0.33
            );
            let _ = writeln!(
                svg,
                r#"  <text x="{:.1}" y="{row_y:.1}" fill="{col}" font-family="sans-serif" font-size="{calc_font:.1}">{}: {}</text>"#,
                left + 14.0,
                escape_xml(&entry.label),
                escape_xml(&summary)
            );
        }
    }

    svg.push_str("</svg>\n");
    svg
}

/// Export a graph directly as an SVG file.
pub fn export_graph_svg(
    session: &Session,
    graph_id: usize,
    path: &Path,
    width: u32,
    height: u32,
    style: &ExportStyle,
) -> Result<(), String> {
    let svg = render_graph_svg(session, graph_id, width, height, style);
    write_atomic(path, svg.as_bytes())
}

/// Configure `usvg`'s font database with system fonts and an explicit sans-serif mapping so
/// `<text font-family="sans-serif">` renders reliably on Linux (where Arial/Times New Roman are
/// typically absent), Windows, and macOS.
fn configure_export_fonts(opt: &mut resvg::usvg::Options<'_>) {
    let db = opt.fontdb_mut();
    db.load_system_fonts();

    const PREFERRED_SANS: &[&str] = &[
        "Inter",
        "Liberation Sans",
        "DejaVu Sans",
        "Noto Sans",
        "Ubuntu",
        "Cantarell",
        "Adwaita Sans",
        "Segoe UI",
        "SF Pro Text",
        "Helvetica Neue",
        "Helvetica",
        "Arial",
    ];
    let chosen = PREFERRED_SANS
        .iter()
        .find(|&&name| {
            db.faces().any(|f| {
                f.families
                    .iter()
                    .any(|(fam, _)| fam.eq_ignore_ascii_case(name))
            })
        })
        .map(|&s| s.to_string())
        .or_else(|| {
            db.faces()
                .next()
                .and_then(|f| f.families.first().map(|(fam, _)| fam.clone()))
        });

    if let Some(family) = chosen {
        db.set_sans_serif_family(family.clone());
        opt.font_family = family;
    }
}

/// Export a graph as a high-DPI rasterized PNG file via `resvg` (using system fonts for crisp labels).
pub fn export_graph_png(
    session: &Session,
    graph_id: usize,
    path: &Path,
    width: u32,
    height: u32,
    style: &ExportStyle,
) -> Result<(), String> {
    let svg = render_graph_svg(session, graph_id, width, height, style);
    let mut opt = resvg::usvg::Options::default();
    configure_export_fonts(&mut opt);

    let tree = resvg::usvg::Tree::from_str(&svg, &opt)
        .map_err(|e| format!("failed to parse generated SVG: {e}"))?;
    let pw = (tree.size().width().ceil() as u32).max(width.max(320));
    let ph = (tree.size().height().ceil() as u32).max(height.max(200));
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pw, ph)
        .ok_or_else(|| "failed to allocate PNG pixmap".to_string())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    let png_bytes = pixmap
        .encode_png()
        .map_err(|e| format!("failed to encode PNG: {e}"))?;
    write_atomic(path, &png_bytes)
}

/// Rasterize an SVG document into straight (un-premultiplied) RGBA8 pixels of `size × size`.
///
/// Used to embed the window icon across Wayland/X11/Windows/macOS without external image crates.
#[must_use]
pub fn rasterize_svg_rgba(svg: &str, size: u32) -> Option<Vec<u8>> {
    let pixmap = render_svg_square_pixmap(svg, size)?;
    let mut out = Vec::with_capacity(pixmap.data().len());
    for px in pixmap.data().chunks_exact(4) {
        let a = px[3];
        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            out.extend_from_slice(px);
        } else {
            let a16 = u16::from(a);
            let r = ((u16::from(px[0]) * 255 + a16 / 2) / a16).min(255) as u8;
            let g = ((u16::from(px[1]) * 255 + a16 / 2) / a16).min(255) as u8;
            let b = ((u16::from(px[2]) * 255 + a16 / 2) / a16).min(255) as u8;
            out.extend_from_slice(&[r, g, b, a]);
        }
    }
    Some(out)
}

/// Rasterize an SVG document to a square PNG file (used by macOS/Windows install scripts to build
/// `.icns` and `.ico` app icons without external SVG CLI tools).
pub fn render_svg_png(svg: &str, size: u32, path: &Path) -> Result<(), String> {
    let pixmap = render_svg_square_pixmap(svg, size)
        .ok_or_else(|| "failed to rasterize SVG icon".to_string())?;
    let png_bytes = pixmap
        .encode_png()
        .map_err(|e| format!("failed to encode icon PNG: {e}"))?;
    write_atomic(path, &png_bytes)
}

fn render_svg_square_pixmap(svg: &str, size: u32) -> Option<resvg::tiny_skia::Pixmap> {
    let size = size.clamp(16, 2048);
    let opt = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_str(svg, &opt).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)?;
    let orig = tree.size();
    let sx = size as f32 / orig.width().max(1.0);
    let sy = size as f32 / orig.height().max(1.0);
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(sx, sy),
        &mut pixmap.as_mut(),
    );
    Some(pixmap)
}

fn series_hex<'a>(style: &'a ExportStyle, idx: usize, custom: Option<&'a str>) -> &'a str {
    if let Some(c) = custom
        && c.starts_with('#')
        && c.len() == 7
    {
        return c;
    }
    style
        .palette
        .get(idx % style.palette.len().max(1))
        .map_or("#2563eb", String::as_str)
}

fn compute_export_bounds(g: Option<&GraphConfig>, series: &[PlotSeries]) -> (f64, f64, f64, f64) {
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;

    for s in series {
        for p in &s.points {
            x_min = x_min.min(p.x);
            x_max = x_max.max(p.x);
            y_min = y_min.min(p.y);
            y_max = y_max.max(p.y);
        }
    }
    if !x_min.is_finite() {
        return (0.0, 5.0, 0.0, 1.0);
    }
    if (x_max - x_min).abs() < 1e-9 {
        x_min -= 0.5;
        x_max += 0.5;
    }
    if (y_max - y_min).abs() < 1e-6 {
        y_min -= 0.5;
        y_max += 0.5;
    } else {
        let pad = (y_max - y_min) * 0.1;
        y_min -= pad;
        y_max += pad;
    }
    if let Some(cfg) = g {
        if let Some((cx0, cx1)) = cfg.view_x {
            x_min = cx0;
            x_max = cx1;
        }
        if let Some((cy0, cy1)) = cfg.view_y {
            y_min = cy0;
            y_max = cy1;
        }
    }
    (x_min, x_max, y_min, y_max)
}

/// Nice human-readable axis tick step (1, 2, 5 × 10^n).
#[must_use]
pub fn nice_step(range: f64, max_ticks: usize) -> f64 {
    if range <= 0.0 || max_ticks == 0 {
        return 1.0;
    }
    let rough = range / max_ticks as f64;
    let mag = 10.0_f64.powf(rough.log10().floor());
    let norm = rough / mag;
    let nice = if norm <= 1.5 {
        1.0
    } else if norm <= 3.0 {
        2.0
    } else if norm <= 7.0 {
        5.0
    } else {
        10.0
    };
    nice * mag
}

/// Format a tick label without ugly `-0.0` artifacts.
#[must_use]
pub fn format_tick(mut value: f64, step: f64) -> String {
    if value.abs() < step * 1e-4 {
        value = 0.0;
    }
    let decimals = if step >= 1.0 {
        0
    } else {
        ((-step.log10() - 1e-6).ceil() as isize).clamp(0, 4) as usize
    };
    format!("{value:.decimals$}")
}

fn format_num(v: f64) -> String {
    if (v.abs() < 1e-12) && v != 0.0 {
        "0".into()
    } else {
        format!("{v:.6}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}

fn escape_csv_field(field: &str) -> String {
    if !field.contains(',') && !field.contains('"') && !field.contains('\n') {
        field.to_string()
    } else {
        format!("\"{}\"", field.replace('"', "\"\""))
    }
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_quotes {
            if c == '"' && i + 1 < chars.len() && chars[i + 1] == '"' {
                current.push('"');
                i += 2;
                continue;
            } else if c == '"' {
                in_quotes = false;
            } else {
                current.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == ',' {
            fields.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(c);
        }
        i += 1;
    }
    fields.push(current.trim().to_string());
    fields
}

fn split_unit(header: &str, col_idx: usize) -> (String, String) {
    if let Some(open) = header.rfind('(')
        && header.ends_with(')')
        && open > 0
    {
        let name = header[..open].trim().to_string();
        let unit = header[open + 1..header.len() - 1].trim().to_string();
        if !name.is_empty() {
            return (name, unit);
        }
    }
    if header.is_empty() {
        (format!("Column {}", col_idx + 1), String::new())
    } else {
        (header.to_string(), String::new())
    }
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simulator::SimSensorKind;

    #[test]
    fn csv_project_svg_and_png_exports_round_trip() {
        let mut s = Session::new();
        s.add_simulated_sensor(SimSensorKind::Motion);
        s.fast_forward_simulation(2.0);

        let dir = std::env::temp_dir().join(format!("pascoplot_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);

        // CSV round-trip
        let csv_path = dir.join("run.csv");
        export_csv(&s, &csv_path).unwrap();
        let mut loaded = Session::new();
        import_csv(&mut loaded, &csv_path).unwrap();
        assert_eq!(loaded.active_sample_count(), s.active_sample_count());

        // Project JSON round-trip (verify schema version, app_version, and future-version guard)
        let proj_path = dir.join("session.pascoplot");
        save_project(&s, &proj_path).unwrap();
        let proj_raw = fs::read_to_string(&proj_path).unwrap();
        let proj_json: serde_json::Value = serde_json::from_str(&proj_raw).unwrap();
        assert_eq!(
            proj_json["version"].as_u64(),
            Some(u64::from(PROJECT_FORMAT_VERSION))
        );
        assert_eq!(
            proj_json["app_version"].as_str(),
            Some(env!("CARGO_PKG_VERSION"))
        );
        let reopened = load_project(&proj_path).unwrap();
        assert_eq!(reopened.active_sample_count(), s.active_sample_count());

        let mut future_json = proj_json;
        future_json["version"] = serde_json::json!(PROJECT_FORMAT_VERSION + 1);
        future_json["app_version"] = serde_json::json!("9.9.9");
        let future_path = dir.join("future.pascoplot");
        fs::write(&future_path, serde_json::to_string(&future_json).unwrap()).unwrap();
        let err = load_project(&future_path)
            .err()
            .expect("expected version error");
        assert!(err.contains("newer than supported") && err.contains("9.9.9"));

        // SVG & PNG export with active LinReg calculation + range selection
        s.graphs[0].analysis_mode = AnalysisMode::LinReg;
        s.graphs[0].range = Some((0.2, 1.8));
        let svg_path = dir.join("graph.svg");
        export_graph_svg(&s, 1, &svg_path, 800, 480, &ExportStyle::default()).unwrap();
        let svg_txt = fs::read_to_string(&svg_path).unwrap();
        assert!(svg_txt.contains("<svg") && svg_txt.contains("<polyline"));
        assert!(svg_txt.contains("Time (s)"));
        assert!(svg_txt.contains("Distance (m)"));
        assert!(svg_txt.contains("Motion Sensor 1"));
        assert!(svg_txt.contains("Range: [0.20, 1.80]"));
        assert!(svg_txt.contains("R²"));

        let png_path = dir.join("graph.png");
        export_graph_png(&s, 1, &png_path, 800, 480, &ExportStyle::default()).unwrap();
        let png_bytes = fs::read(&png_path).unwrap();
        assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

        // Verify fonts actually resolved into glyph nodes (not dropped!) in PNG rasterization.
        let mut opt = resvg::usvg::Options::default();
        configure_export_fonts(&mut opt);
        let tree = resvg::usvg::Tree::from_str(&svg_txt, &opt).unwrap();
        let mut pixmap = resvg::tiny_skia::Pixmap::new(800, 480).unwrap();
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::identity(),
            &mut pixmap.as_mut(),
        );
        // Check the top legend text area (x: 84..220, y: 12..28) has non-white rendered glyph pixels.
        let legend_ink_pixels = (12..28)
            .flat_map(|y| (84..220).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let p = pixmap.pixel(x, y).unwrap();
                p.red() < 245 || p.green() < 245 || p.blue() < 245
            })
            .count();
        assert!(
            legend_ink_pixels > 20,
            "expected rendered text pixels in PNG legend area, got {legend_ink_pixels}"
        );
        // Check the calculation footer below the graph (y: 445..475, x: 86..450) has rendered glyph pixels.
        let footer_ink_pixels = (445..475)
            .flat_map(|y| (86..450).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let p = pixmap.pixel(x, y).unwrap();
                p.red() < 245 || p.green() < 245 || p.blue() < 245
            })
            .count();
        assert!(
            footer_ink_pixels > 20,
            "expected rendered calculation text pixels in PNG footer, got {footer_ink_pixels}"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
