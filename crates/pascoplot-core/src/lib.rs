//! Headless core engine for `pascoplot-rs`.
//!
//! Contains all sensor/run data structures, TI-84 expression parsing, exact kinematics
//! differentiation, signal smoothing, curve regression, FFT spectrum analysis, built-in sensor
//! simulation, and CSV / `.pascoplot` / SVG / PNG export with zero GUI dependency.

pub mod analysis;
pub mod io;
pub mod kinematics;
pub mod mathexpr;
pub mod session;
pub mod simulator;

pub use analysis::{AnalysisError, AnalysisMode, AnalysisResult, FftResult};
pub use kinematics::{SmoothingMode, TangentInfo};
pub use mathexpr::MathExpr;
pub use session::{
    CalculatedColumn, GraphAnalysisEntry, GraphConfig, InteractionMode, MAX_GRAPHS,
    MeasurementSpec, NodeKind, PlotPoint, PlotSeries, QuantitySpec, Run, Sample, SensorState,
    Session, TriggerConfig, TriggerEdge, format_quantity_label, format_quantity_name,
};
pub use simulator::SimSensorKind;
