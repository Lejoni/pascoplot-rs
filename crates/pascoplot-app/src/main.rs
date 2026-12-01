//! Entry point for `pascoplot` — pure-Rust cross-platform PASCO wireless sensor plotter.

mod app;
mod settings;
mod theme;
mod ui;

use std::path::PathBuf;
use std::sync::Arc;

use clap::Parser;
use pascoplot_core::SimSensorKind;
use pascoplot_core::io::{rasterize_svg_rgba, render_svg_png};

use crate::app::{PascoPlotApp, StartupArgs};

const APP_ICON_SVG: &str = include_str!("../../../share/pascoplot.svg");

/// Pure-Rust cross-platform PASCO wireless BLE sensor plotter.
#[derive(Debug, Parser)]
#[command(name = "pascoplot", version, about)]
struct Cli {
    /// Optional CSV or `.pascoplot` session file to open at startup.
    file: Option<PathBuf>,

    /// Comma-separated simulated sensors to attach on launch (e.g. `motion,motion`).
    #[arg(long, value_delimiter = ',')]
    simulate: Vec<String>,

    /// Initial sample rate in Hz (1..=500; presets: 5, 10, 20, 50, 100, 200, 250, 500).
    #[arg(long)]
    rate: Option<u32>,

    /// Internal packaging helper: rasterize the embedded app icon to PNG and exit.
    #[arg(long, hide = true)]
    render_icon: Option<PathBuf>,

    /// Square pixel size for `--render-icon` (default 256).
    #[arg(long, hide = true, default_value_t = 256)]
    render_icon_size: u32,
}

fn load_window_icon() -> Option<Arc<egui::IconData>> {
    const ICON_SIZE: u32 = 64;
    let rgba = rasterize_svg_rgba(APP_ICON_SVG, ICON_SIZE)?;
    Some(Arc::new(egui::IconData {
        rgba,
        width: ICON_SIZE,
        height: ICON_SIZE,
    }))
}

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();

    let cli = Cli::parse();

    if let Some(icon_out) = cli.render_icon {
        if let Err(e) = render_svg_png(APP_ICON_SVG, cli.render_icon_size, &icon_out) {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }

    let simulate: Vec<SimSensorKind> = cli
        .simulate
        .iter()
        .filter_map(|s| SimSensorKind::from_cli(s))
        .collect();

    let window_icon = load_window_icon();

    let startup = StartupArgs {
        file: cli.file,
        simulate,
        rate_hz: cli.rate,
        window_icon: window_icon.clone(),
    };

    // Keep a Tokio runtime entered on the main thread so async XDG Desktop Portal / zbus
    // file dialogs (`rfd` with `xdg-portal` + `tokio`) always have an active reactor.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("failed to initialize Tokio runtime");
    let _rt_guard = rt.enter();

    let mut viewport = egui::ViewportBuilder::default()
        .with_app_id("pascoplot")
        .with_title("PascoPlot")
        .with_inner_size([1180.0, 780.0])
        .with_min_inner_size([820.0, 540.0]);
    if let Some(icon) = window_icon {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "PascoPlot",
        options,
        Box::new(move |cc| Ok(Box::new(PascoPlotApp::new(cc, startup)))),
    )
}
