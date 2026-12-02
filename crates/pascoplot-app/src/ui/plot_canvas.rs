//! Custom GPU-accelerated scientific plot widget built directly on `egui::Painter`.
//!
//! Preserves 100% of `pascoplot`'s signature UX:
//! - Drag inside plot: Pan (`P` / middle or right button) or Range Select (`R` / `Shift`+drag)
//! - Drag directly on X or Y axis strips to stretch/compress that axis
//! - Pointer-centered scroll zoom (`Shift`+scroll for X only, `Ctrl`+scroll for Y only)
//! - Synchronized hover crosshair & live top-right readout across all graphs
//! - Fitted curves, shaded integral regions, instantaneous tangent line + slope pill, and FFT view

use std::collections::HashMap;

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2,
    epaint::{Mesh, Vertex},
};
use pascoplot_core::analysis::AnalysisMode;
use pascoplot_core::io::{format_tick, nice_step};
use pascoplot_core::kinematics::compute_tangent_at;
use pascoplot_core::session::{
    GraphAnalysisEntry, GraphConfig, GraphFftEntry, InteractionMode, PlotSeries,
};

use crate::theme::AppTheme;

/// Per-graph pointer drag state stored between frames.
#[derive(Debug, Clone, Default)]
pub struct PlotDragState {
    kind: DragKind,
    start_pos: Pos2,
    anchor_x: f64,
    start_x: (f64, f64),
    start_y: (f64, f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum DragKind {
    #[default]
    None,
    Pan,
    RangeSelect,
    ResizeRangeLeft,
    ResizeRangeRight,
    ScaleX,
    ScaleY,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HitRegion {
    None,
    PlotArea,
    RangeHandleLeft,
    RangeHandleRight,
    XAxis,
    YAxis,
}

/// Optional `(new_x, new_y)` view bounds emitted by pan/zoom/axis-scale interactions.
pub type ViewBoundsUpdate = (Option<(f64, f64)>, Option<(f64, f64)>);

/// Actions emitted by a [`PlotCanvas`] interaction to be applied to [`pascoplot_core::Session`].
#[derive(Debug, Default)]
pub struct PlotInteraction {
    /// Updated view bounds `(new_x, new_y)`.
    pub set_view: Option<ViewBoundsUpdate>,
    /// Reset this graph's view to auto-fit.
    pub reset_view: bool,
    /// Updated range selection.
    pub set_range: Option<Option<(f64, f64)>>,
    /// Updated synchronized hover sample index.
    pub set_hover: Option<Option<usize>>,
    /// User panned horizontally into history — pause live time-following.
    pub pause_follow: bool,
}

/// Pick a context-aware empty-graph hint based on connected sensor types and existing data.
#[must_use]
pub fn empty_graph_hint(
    connected_count: usize,
    simulated_count: usize,
    has_data: bool,
) -> &'static str {
    if connected_count == 0 {
        if has_data {
            "No visible data for this graph"
        } else {
            "Connect a sensor or add a simulated sensor to plot data"
        }
    } else if simulated_count > 0 {
        "Press Record (Space) or +5 s (F) to plot live data"
    } else {
        "Press Record (Space) to plot live data"
    }
}

/// Render one interactive scientific plot inside `ui` and return any state mutations.
#[allow(clippy::too_many_arguments)]
pub fn show_plot_canvas(
    ui: &mut Ui,
    theme: &AppTheme,
    cfg: &GraphConfig,
    series: &[PlotSeries],
    analyses: &[GraphAnalysisEntry],
    ffts: &[GraphFftEntry],
    x_label: &str,
    y_unit: &str,
    empty_hint: &str,
    interaction_mode: InteractionMode,
    hover_index: Option<usize>,
    drag_states: &mut HashMap<usize, PlotDragState>,
    desired_height: f32,
    plot_font_scale: f32,
) -> PlotInteraction {
    let mut out = PlotInteraction::default();
    let fs = plot_font_scale.clamp(0.8, 2.2);
    let tick_font = 11.0 * fs;
    let legend_font = 12.0 * fs;
    let slope_font = 11.5 * fs;
    let empty_font = 13.0 * fs;

    let desired_size = Vec2::new(ui.available_width().max(120.0), desired_height.max(150.0));
    let (full_rect, _) = ui.allocate_exact_size(desired_size, Sense::hover());
    // Use an explicit persistent ID keyed by graph ID so adding/removing sibling widgets
    // (such as the Range badge or analysis readouts) never shifts auto-IDs and cancels an active drag.
    let response = ui.interact(
        full_rect,
        ui.make_persistent_id(("plot_canvas", cfg.id)),
        Sense::click_and_drag(),
    );
    let painter = ui.painter_at(full_rect);

    // Background
    painter.rect_filled(full_rect, CornerRadius::same(4), theme.background);

    let has_legend = !series.is_empty();
    let left_pad = (48.0 * fs + 10.0).clamp(52.0, 124.0);
    let right_pad = 14.0f32;
    let top_pad = if has_legend {
        (legend_font + 12.0).max(24.0)
    } else {
        10.0f32
    };
    let bottom_pad = (tick_font * 2.0 + 14.0).max(34.0);

    let area = Rect::from_min_max(
        Pos2::new(full_rect.left() + left_pad, full_rect.top() + top_pad),
        Pos2::new(
            (full_rect.right() - right_pad).max(full_rect.left() + left_pad + 40.0),
            (full_rect.bottom() - bottom_pad).max(full_rect.top() + top_pad + 40.0),
        ),
    );

    // FFT Spectrum Mode
    if cfg.show_fft {
        return show_fft_view(
            ui,
            &painter,
            &response,
            theme,
            cfg,
            full_rect,
            area,
            ffts,
            drag_states,
            fs,
        );
    }

    if series.is_empty() {
        painter.rect_stroke(
            area,
            CornerRadius::ZERO,
            Stroke::new(1.0_f32, theme.grid),
            egui::StrokeKind::Inside,
        );
        painter.text(
            area.center(),
            Align2::CENTER_CENTER,
            empty_hint,
            FontId::proportional(empty_font),
            theme.muted,
        );
        return out;
    }

    let (auto_x, auto_y) = compute_auto_bounds(series);
    let (x_min, x_max) = cfg.view_x.unwrap_or(auto_x);
    let (y_min, y_max) = cfg.view_y.unwrap_or(auto_y);

    let map_x =
        |x: f64| -> f32 { area.left() + (((x - x_min) / (x_max - x_min)) as f32) * area.width() };
    let map_y = |y: f64| -> f32 {
        area.bottom() - (((y - y_min) / (y_max - y_min)) as f32) * area.height()
    };
    let unmap_x = |px: f32, bounds: (f64, f64)| -> f64 {
        bounds.0 + f64::from((px - area.left()) / area.width()) * (bounds.1 - bounds.0)
    };
    let unmap_y = |py: f32, bounds: (f64, f64)| -> f64 {
        bounds.0 + f64::from((area.bottom() - py) / area.height()) * (bounds.1 - bounds.0)
    };

    // Grid & ticks
    let x_step = nice_step(x_max - x_min, 6);
    let y_step = nice_step(y_max - y_min, 5);

    let mut xv = (x_min / x_step).ceil() * x_step;
    while xv <= x_max + x_step * 1e-6 {
        let px = map_x(xv);
        if px >= area.left() - 1.0 && px <= area.right() + 1.0 {
            painter.line_segment(
                [Pos2::new(px, area.top()), Pos2::new(px, area.bottom())],
                Stroke::new(1.0_f32, theme.grid),
            );
            painter.text(
                Pos2::new(px, area.bottom() + 4.0),
                Align2::CENTER_TOP,
                format_tick(xv, x_step),
                FontId::proportional(tick_font),
                theme.muted,
            );
        }
        xv += x_step;
    }

    let mut yv = (y_min / y_step).ceil() * y_step;
    while yv <= y_max + y_step * 1e-6 {
        let py = map_y(yv);
        if py >= area.top() - 1.0 && py <= area.bottom() + 1.0 {
            painter.line_segment(
                [Pos2::new(area.left(), py), Pos2::new(area.right(), py)],
                Stroke::new(1.0_f32, theme.grid),
            );
            painter.text(
                Pos2::new(area.left() - 6.0, py),
                Align2::RIGHT_CENTER,
                format_tick(yv, y_step),
                FontId::proportional(tick_font),
                theme.muted,
            );
        }
        yv += y_step;
    }

    // Subtle dashed zero line when y=0 is inside view.
    if y_min < 0.0 && y_max > 0.0 {
        let zy = map_y(0.0);
        draw_dashed_line(
            &painter,
            Pos2::new(area.left(), zy),
            Pos2::new(area.right(), zy),
            Stroke::new(1.0_f32, theme.muted.linear_multiply(0.5)),
            6.0,
            4.0,
        );
    }

    // Pre-compute pointer hit region & range edge positions so range handles highlight immediately.
    let pointer_pos = response
        .hover_pos()
        .or_else(|| ui.input(|i| i.pointer.interact_pos()))
        .or_else(|| ui.input(|i| i.pointer.latest_pos()));
    let range_edges: Option<(f32, f32)> = cfg.range.map(|(r0, r1)| {
        (
            map_x(r0).clamp(area.left(), area.right()),
            map_x(r1).clamp(area.left(), area.right()),
        )
    });
    let region = pointer_pos.map_or(HitRegion::None, |p| {
        hit_region(p, area, full_rect, range_edges)
    });
    let active_drag_kind = drag_states.get(&cfg.id).map_or(DragKind::None, |d| d.kind);

    // Range selection translucent band (under curves so lines stay crisp)
    if let Some((rx0, rx1)) = range_edges {
        let band = Rect::from_min_max(Pos2::new(rx0, area.top()), Pos2::new(rx1, area.bottom()));
        painter.rect_filled(band, CornerRadius::ZERO, theme.accent.linear_multiply(0.14));
    }

    // Plot area border
    painter.rect_stroke(
        area,
        CornerRadius::ZERO,
        Stroke::new(1.0_f32, theme.border),
        egui::StrokeKind::Inside,
    );

    // Clipped plot curves & analysis overlays
    let clipped = ui.painter_at(area);

    // 1. Shaded integrals & fitted regression curves
    for entry in analyses {
        if !entry.result.valid || entry.result.curve.len() < 2 {
            continue;
        }
        let col = theme.series_color(entry.color_index, entry.custom_color.as_deref());
        if entry.result.mode == AnalysisMode::Integral {
            let base_y = map_y(0.0_f64.clamp(y_min, y_max));
            let fill = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 56);
            let mut mesh = Mesh::default();
            for pair in entry.result.curve.windows(2) {
                let x0 = map_x(pair[0].0);
                let y0 = map_y(pair[0].1);
                let x1 = map_x(pair[1].0);
                let y1 = map_y(pair[1].1);
                let base_idx = mesh.vertices.len() as u32;
                let uv = Pos2::ZERO;
                mesh.vertices.push(Vertex {
                    pos: Pos2::new(x0, base_y),
                    uv,
                    color: fill,
                });
                mesh.vertices.push(Vertex {
                    pos: Pos2::new(x0, y0),
                    uv,
                    color: fill,
                });
                mesh.vertices.push(Vertex {
                    pos: Pos2::new(x1, y1),
                    uv,
                    color: fill,
                });
                mesh.vertices.push(Vertex {
                    pos: Pos2::new(x1, base_y),
                    uv,
                    color: fill,
                });
                mesh.indices.extend_from_slice(&[
                    base_idx,
                    base_idx + 1,
                    base_idx + 2,
                    base_idx,
                    base_idx + 2,
                    base_idx + 3,
                ]);
            }
            clipped.add(Shape::mesh(mesh));
        } else {
            let pts: Vec<Pos2> = entry
                .result
                .curve
                .iter()
                .map(|&(x, y)| Pos2::new(map_x(x), map_y(y)))
                .collect();
            for pair in pts.windows(2) {
                draw_dashed_line(
                    &clipped,
                    pair[0],
                    pair[1],
                    Stroke::new(2.0_f32, col),
                    5.0,
                    3.0,
                );
            }
        }
    }

    // 2. Data series curves
    for s in series {
        if s.points.is_empty() {
            continue;
        }
        let base_col = theme.series_color(s.color_index, s.custom_color.as_deref());
        let col = if s.is_active_run {
            base_col
        } else {
            base_col.linear_multiply(0.45)
        };
        let width = if s.is_active_run { 2.2_f32 } else { 1.5_f32 };
        if s.points.len() == 1 {
            clipped.circle_filled(
                Pos2::new(map_x(s.points[0].x), map_y(s.points[0].y)),
                3.0,
                col,
            );
        } else {
            let pts: Vec<Pos2> = s
                .points
                .iter()
                .map(|p| Pos2::new(map_x(p.x), map_y(p.y)))
                .collect();
            clipped.add(Shape::line(pts, Stroke::new(width, col)));
        }
    }

    // 3. Synchronized hover crosshair + optional tangent line
    if let Some(h_idx) = hover_index {
        let mut crosshair_x: Option<f32> = None;
        for s in series {
            if let Some(pt) = s.points.iter().find(|p| p.sample_index == h_idx) {
                let px = map_x(pt.x);
                let py = map_y(pt.y);
                crosshair_x.get_or_insert(px);
                let col = theme.series_color(s.color_index, s.custom_color.as_deref());
                clipped.circle_filled(Pos2::new(px, py), 4.0, col);
                clipped.circle_stroke(
                    Pos2::new(px, py),
                    4.0,
                    Stroke::new(1.2_f32, theme.background),
                );

                if cfg.show_tangent && s.is_active_run {
                    let raw_pts: Vec<(f64, f64)> = s.points.iter().map(|p| (p.x, p.y)).collect();
                    if let Some(tan) = compute_tangent_at(&raw_pts, pt.x) {
                        let span = (x_max - x_min) * 0.14;
                        let p0 = Pos2::new(map_x(tan.x - span), map_y(tan.y - tan.slope * span));
                        let p1 = Pos2::new(map_x(tan.x + span), map_y(tan.y + tan.slope * span));
                        clipped.line_segment([p0, p1], Stroke::new(1.6_f32, theme.yellow));
                        clipped.text(
                            Pos2::new(px + 8.0, py - 10.0),
                            Align2::LEFT_BOTTOM,
                            format!("slope = {:.3}", tan.slope),
                            FontId::proportional(slope_font),
                            theme.yellow,
                        );
                    }
                }
            }
        }
        if let Some(cx) = crosshair_x {
            clipped.line_segment(
                [Pos2::new(cx, area.top()), Pos2::new(cx, area.bottom())],
                Stroke::new(1.0_f32, theme.muted.linear_multiply(0.55)),
            );
        }
    }

    // 3b. Range selection edge lines & draggable resize handles (drawn on top of curves)
    if let Some((rx0, rx1)) = range_edges {
        let left_active = active_drag_kind == DragKind::ResizeRangeLeft
            || (active_drag_kind == DragKind::None && region == HitRegion::RangeHandleLeft);
        let right_active = active_drag_kind == DragKind::ResizeRangeRight
            || (active_drag_kind == DragKind::None && region == HitRegion::RangeHandleRight);

        paint_range_edge_handle(&painter, theme, area, rx0, left_active);
        paint_range_edge_handle(&painter, theme, area, rx1, right_active);
    }

    // 4. Top-right live readout legend (highlighted hovered point or latest value)
    let mut rx = area.right();
    for s in series.iter().rev() {
        let active_pt = hover_index
            .and_then(|h| s.points.iter().find(|p| p.sample_index == h))
            .or_else(|| s.points.last());
        let val_str = active_pt
            .map(|p| format_readout(p.y, y_unit))
            .unwrap_or_else(|| "—".into());
        let text = format!("● {}: {val_str}", s.label);
        let col = theme.series_color(s.color_index, s.custom_color.as_deref());
        let galley = painter.layout_no_wrap(text, FontId::proportional(legend_font), col);
        let w = galley.size().x;
        painter.galley(Pos2::new(rx - w, full_rect.top() + 5.0), galley, col);
        rx -= w + 14.0 * fs.min(1.4);
    }

    // 5. X axis label
    painter.text(
        Pos2::new(area.right(), full_rect.bottom() - 3.0),
        Align2::RIGHT_BOTTOM,
        x_label,
        FontId::proportional(tick_font),
        theme.muted,
    );

    // 6. Pointer interactions (hover, drag-on-axis scaling, pan, range select/resize, zoom, double-click)
    let drag_state = drag_states.entry(cfg.id).or_default();

    // Update cursor icon cleanly for axis strips, range handles, vs plot area
    if response.hovered() || drag_state.kind != DragKind::None {
        let icon = match (drag_state.kind, region) {
            (DragKind::Pan, _) => CursorIcon::Grabbing,
            (DragKind::ScaleY, _) | (DragKind::None, HitRegion::YAxis) => {
                CursorIcon::ResizeVertical
            }
            (DragKind::ScaleX | DragKind::ResizeRangeLeft | DragKind::ResizeRangeRight, _)
            | (
                DragKind::None,
                HitRegion::XAxis | HitRegion::RangeHandleLeft | HitRegion::RangeHandleRight,
            ) => CursorIcon::ResizeHorizontal,
            (DragKind::RangeSelect, _) => CursorIcon::Crosshair,
            (DragKind::None, HitRegion::PlotArea) => match interaction_mode {
                InteractionMode::Range => CursorIcon::Crosshair,
                InteractionMode::Pan => CursorIcon::Grab,
            },
            _ => CursorIcon::Default,
        };
        ui.ctx().set_cursor_icon(icon);
    }

    // Double-click resets view (or clears range in Range mode)
    if response.double_clicked() {
        if interaction_mode == InteractionMode::Range && cfg.range.is_some() {
            out.set_range = Some(None);
        } else {
            out.reset_view = true;
        }
    }

    // Hover crosshair synchronization
    if response.hovered() && drag_state.kind == DragKind::None {
        if let Some(pos) = response.hover_pos()
            && area.contains(pos)
        {
            let target_x = unmap_x(pos.x, (x_min, x_max));
            let nearest = series
                .iter()
                .flat_map(|s| s.points.iter())
                .min_by(|a, b| (a.x - target_x).abs().total_cmp(&(b.x - target_x).abs()))
                .map(|p| p.sample_index);
            if nearest != hover_index {
                out.set_hover = Some(nearest);
            }
        }
    } else if !response.hovered() && hover_index.is_some() && drag_state.kind == DragKind::None {
        // Leave clearing to parent if no plot is hovered.
    }

    // Scroll zoom under pointer
    if response.hovered() {
        let (scroll_y, shift, ctrl) =
            ui.input(|i| (i.raw_scroll_delta.y, i.modifiers.shift, i.modifiers.ctrl));
        if scroll_y.abs() > 0.0
            && let Some(pos) = response.hover_pos()
        {
            let factor = if scroll_y > 0.0 { 0.85 } else { 1.0 / 0.85 };
            let zoom_x = !ctrl || shift;
            let zoom_y = !shift || ctrl;
            let new_x = if zoom_x {
                let cx = unmap_x(pos.x.clamp(area.left(), area.right()), (x_min, x_max));
                let span = (x_max - x_min) * factor;
                let frac = (cx - x_min) / (x_max - x_min);
                Some((cx - frac * span, cx + (1.0 - frac) * span))
            } else {
                None
            };
            let new_y = if zoom_y {
                let cy = unmap_y(pos.y.clamp(area.top(), area.bottom()), (y_min, y_max));
                let span = (y_max - y_min) * factor;
                let frac = (cy - y_min) / (y_max - y_min);
                Some((cy - frac * span, cy + (1.0 - frac) * span))
            } else {
                None
            };
            out.set_view = Some((new_x, new_y));
        }
    }

    // Drag start — always hit-test & anchor at `press_origin` (exact mouse-down point), NOT
    // `pointer_pos`, because `egui` delays `drag_started()` until the pointer moves past the
    // drag threshold and `pointer_pos` may already have moved outside a handle or axis strip.
    if response.drag_started()
        && let Some(pos) = ui.input(|i| i.pointer.press_origin()).or(pointer_pos)
    {
        let (shift, middle_or_right) = ui.input(|i| {
            (
                i.modifiers.shift,
                i.pointer.middle_down() || i.pointer.secondary_down(),
            )
        });
        drag_state.start_pos = pos;
        drag_state.start_x = (x_min, x_max);
        drag_state.start_y = (y_min, y_max);
        drag_state.anchor_x = unmap_x(pos.x.clamp(area.left(), area.right()), (x_min, x_max));
        drag_state.kind = match hit_region(pos, area, full_rect, range_edges) {
            HitRegion::XAxis => DragKind::ScaleX,
            HitRegion::YAxis => DragKind::ScaleY,
            HitRegion::RangeHandleLeft => {
                if middle_or_right {
                    DragKind::Pan
                } else if let Some((_, r1)) = cfg.range {
                    drag_state.anchor_x = r1;
                    DragKind::ResizeRangeLeft
                } else {
                    DragKind::RangeSelect
                }
            }
            HitRegion::RangeHandleRight => {
                if middle_or_right {
                    DragKind::Pan
                } else if let Some((r0, _)) = cfg.range {
                    drag_state.anchor_x = r0;
                    DragKind::ResizeRangeRight
                } else {
                    DragKind::RangeSelect
                }
            }
            HitRegion::PlotArea => {
                if middle_or_right {
                    DragKind::Pan
                } else if shift || interaction_mode == InteractionMode::Range {
                    DragKind::RangeSelect
                } else {
                    DragKind::Pan
                }
            }
            HitRegion::None => DragKind::None,
        };
    }

    // Active drag update
    if response.dragged()
        && let Some(pos) = pointer_pos
    {
        match drag_state.kind {
            DragKind::Pan => {
                let dx_px = pos.x - drag_state.start_pos.x;
                let dy_px = pos.y - drag_state.start_pos.y;
                let sx = drag_state.start_x;
                let sy = drag_state.start_y;
                let dx = -f64::from(dx_px / area.width()) * (sx.1 - sx.0);
                let dy = f64::from(dy_px / area.height()) * (sy.1 - sy.0);
                if dx_px.abs() > 2.0 {
                    out.pause_follow = true;
                }
                out.set_view = Some((Some((sx.0 + dx, sx.1 + dx)), Some((sy.0 + dy, sy.1 + dy))));
            }
            DragKind::RangeSelect | DragKind::ResizeRangeLeft | DragKind::ResizeRangeRight => {
                let cur_x = unmap_x(pos.x.clamp(area.left(), area.right()), drag_state.start_x);
                let lo = drag_state.anchor_x.min(cur_x);
                let hi = drag_state.anchor_x.max(cur_x);
                if (hi - lo) > 1e-9 {
                    out.set_range = Some(Some((lo, hi)));
                }
            }
            DragKind::ScaleX => {
                let dx_px = f64::from(pos.x - drag_state.start_pos.x);
                let scale = (-dx_px * 0.008).exp().clamp(0.1, 10.0);
                let (s0, s1) = drag_state.start_x;
                let mid = 0.5 * (s0 + s1);
                let half = 0.5 * (s1 - s0) * scale;
                out.set_view = Some((Some((mid - half, mid + half)), None));
            }
            DragKind::ScaleY => {
                let dy_px = f64::from(pos.y - drag_state.start_pos.y);
                let scale = (dy_px * 0.008).exp().clamp(0.1, 10.0);
                let (s0, s1) = drag_state.start_y;
                let mid = 0.5 * (s0 + s1);
                let half = 0.5 * (s1 - s0) * scale;
                out.set_view = Some((None, Some((mid - half, mid + half))));
            }
            DragKind::None => {}
        }
    }

    if response.drag_stopped()
        || (drag_state.kind != DragKind::None && !ui.input(|i| i.pointer.any_down()))
    {
        drag_state.kind = DragKind::None;
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn show_fft_view(
    ui: &mut Ui,
    painter: &egui::Painter,
    response: &egui::Response,
    theme: &AppTheme,
    cfg: &GraphConfig,
    full_rect: Rect,
    area: Rect,
    ffts: &[GraphFftEntry],
    drag_states: &mut HashMap<usize, PlotDragState>,
    fs: f32,
) -> PlotInteraction {
    let mut out = PlotInteraction::default();
    let tick_font = 11.0 * fs;
    let legend_font = 12.0 * fs;
    if ffts.is_empty() {
        painter.rect_stroke(
            area,
            CornerRadius::ZERO,
            Stroke::new(1.0_f32, theme.grid),
            egui::StrokeKind::Inside,
        );
        painter.text(
            area.center(),
            Align2::CENTER_CENTER,
            "FFT needs at least 8 samples in range",
            FontId::proportional(13.0 * fs),
            theme.muted,
        );
        return out;
    }

    let max_freq = ffts
        .iter()
        .filter_map(|f| f.fft.bins.last().map(|b| b.0))
        .fold(1.0f64, f64::max);
    let max_amp = ffts
        .iter()
        .flat_map(|f| f.fft.bins.iter().map(|b| b.1))
        .fold(1e-6f64, f64::max)
        * 1.12;

    let auto_x = (0.0, max_freq);
    let auto_y = (0.0, max_amp);
    let (x_min, x_max) = cfg.fft_view_x.unwrap_or(auto_x);
    let (y_min, y_max) = cfg.fft_view_y.unwrap_or(auto_y);
    let x_span = (x_max - x_min).max(1e-9);
    let y_span = (y_max - y_min).max(1e-9);

    let map_x = |f: f64| -> f32 { area.left() + (((f - x_min) / x_span) as f32) * area.width() };
    let map_y = |a: f64| -> f32 { area.bottom() - (((a - y_min) / y_span) as f32) * area.height() };
    let unmap_x = |px: f32, bounds: (f64, f64)| -> f64 {
        bounds.0 + f64::from((px - area.left()) / area.width()) * (bounds.1 - bounds.0)
    };
    let unmap_y = |py: f32, bounds: (f64, f64)| -> f64 {
        bounds.0 + f64::from((area.bottom() - py) / area.height()) * (bounds.1 - bounds.0)
    };

    let x_step = nice_step(x_span, 6);
    let y_step = nice_step(y_span, 4);

    let mut xv = (x_min / x_step).ceil() * x_step;
    while xv <= x_max + x_step * 1e-6 {
        let px = map_x(xv);
        if px >= area.left() - 1.0 && px <= area.right() + 1.0 {
            painter.line_segment(
                [Pos2::new(px, area.top()), Pos2::new(px, area.bottom())],
                Stroke::new(1.0_f32, theme.grid),
            );
            painter.text(
                Pos2::new(px, area.bottom() + 4.0),
                Align2::CENTER_TOP,
                format_tick(xv, x_step),
                FontId::proportional(tick_font),
                theme.muted,
            );
        }
        xv += x_step;
    }

    let mut yv = (y_min / y_step).ceil() * y_step;
    while yv <= y_max + y_step * 1e-6 {
        let py = map_y(yv);
        if py >= area.top() - 1.0 && py <= area.bottom() + 1.0 {
            painter.line_segment(
                [Pos2::new(area.left(), py), Pos2::new(area.right(), py)],
                Stroke::new(1.0_f32, theme.grid),
            );
            painter.text(
                Pos2::new(area.left() - 6.0, py),
                Align2::RIGHT_CENTER,
                format_tick(yv, y_step),
                FontId::proportional(tick_font),
                theme.muted,
            );
        }
        yv += y_step;
    }

    // Subtle dashed zero reference lines if the user pans past 0 Hz or 0 amplitude.
    if y_min < 0.0 && y_max > 0.0 {
        let zy = map_y(0.0);
        draw_dashed_line(
            painter,
            Pos2::new(area.left(), zy),
            Pos2::new(area.right(), zy),
            Stroke::new(1.0_f32, theme.muted.linear_multiply(0.5)),
            6.0,
            4.0,
        );
    }
    if x_min < 0.0 && x_max > 0.0 {
        let zx = map_x(0.0);
        draw_dashed_line(
            painter,
            Pos2::new(zx, area.top()),
            Pos2::new(zx, area.bottom()),
            Stroke::new(1.0_f32, theme.muted.linear_multiply(0.5)),
            6.0,
            4.0,
        );
    }

    painter.rect_stroke(
        area,
        CornerRadius::ZERO,
        Stroke::new(1.0_f32, theme.border),
        egui::StrokeKind::Inside,
    );

    let pointer_pos = response
        .hover_pos()
        .or_else(|| ui.input(|i| i.pointer.interact_pos()))
        .or_else(|| ui.input(|i| i.pointer.latest_pos()));
    let hover_pos = if response.hovered() {
        response.hover_pos()
    } else {
        None
    };
    let region = pointer_pos.map_or(HitRegion::None, |p| hit_region(p, area, full_rect, None));

    let target_freq = hover_pos.and_then(|pos| {
        if area.contains(pos) {
            Some(unmap_x(pos.x, (x_min, x_max)))
        } else {
            None
        }
    });

    let clipped = ui.painter_at(area);
    let mut crosshair_x: Option<f32> = None;
    let mut hovered_bins: Vec<Option<(f64, f64)>> = Vec::with_capacity(ffts.len());

    for entry in ffts {
        let col = theme.series_color(entry.color_index, entry.custom_color.as_deref());
        let pts: Vec<Pos2> = entry
            .fft
            .bins
            .iter()
            .map(|&(f, a)| Pos2::new(map_x(f), map_y(a)))
            .collect();
        clipped.add(Shape::line(pts, Stroke::new(2.0_f32, col)));

        // Subtle marker on the dominant peak frequency
        let pk_x = map_x(entry.fft.peak_frequency_hz);
        let pk_y = map_y(entry.fft.peak_amplitude);
        clipped.circle_filled(Pos2::new(pk_x, pk_y), 3.0, col);

        // Closest FFT bin to cursor hover
        let nearest = target_freq.and_then(|tf| {
            entry
                .fft
                .bins
                .iter()
                .min_by(|a, b| (a.0 - tf).abs().total_cmp(&(b.0 - tf).abs()))
                .copied()
        });
        if let Some((bf, ba)) = nearest {
            let hx = map_x(bf);
            let hy = map_y(ba);
            crosshair_x.get_or_insert(hx);
            clipped.circle_filled(Pos2::new(hx, hy), 4.5, col);
            clipped.circle_stroke(
                Pos2::new(hx, hy),
                4.5,
                Stroke::new(1.2_f32, theme.background),
            );
        }
        hovered_bins.push(nearest);
    }

    if let Some(cx) = crosshair_x {
        clipped.line_segment(
            [Pos2::new(cx, area.top()), Pos2::new(cx, area.bottom())],
            Stroke::new(1.0_f32, theme.muted.linear_multiply(0.55)),
        );
    }

    // Top-right readout: shows hovered (Hz, amplitude) when hovering, or dominant peak otherwise.
    let mut rx = area.right();
    for (entry, nearest) in ffts.iter().zip(hovered_bins.iter()).rev() {
        let col = theme.series_color(entry.color_index, entry.custom_color.as_deref());
        let text = if let Some((bf, ba)) = nearest {
            format!("● {}: {bf:.2} Hz ({ba:.3})", entry.label)
        } else {
            format!(
                "● {} peak: {:.2} Hz",
                entry.label, entry.fft.peak_frequency_hz
            )
        };
        let galley = painter.layout_no_wrap(text, FontId::proportional(legend_font), col);
        let w = galley.size().x;
        painter.galley(Pos2::new(rx - w, full_rect.top() + 5.0), galley, col);
        rx -= w + 14.0 * fs.min(1.4);
    }

    painter.text(
        Pos2::new(area.right(), full_rect.bottom() - 3.0),
        Align2::RIGHT_BOTTOM,
        "Frequency (Hz)",
        FontId::proportional(tick_font),
        theme.muted,
    );

    // Pointer interactions: axis-drag scaling, pan, scroll zoom, double-click auto-fit reset.
    let drag_state = drag_states.entry(cfg.id).or_default();

    if response.hovered() || drag_state.kind != DragKind::None {
        let icon = match (drag_state.kind, region) {
            (DragKind::Pan, _) => CursorIcon::Grabbing,
            (DragKind::ScaleY, _) | (DragKind::None, HitRegion::YAxis) => {
                CursorIcon::ResizeVertical
            }
            (DragKind::ScaleX, _) | (DragKind::None, HitRegion::XAxis) => {
                CursorIcon::ResizeHorizontal
            }
            (DragKind::None, HitRegion::PlotArea) => CursorIcon::Crosshair,
            _ => CursorIcon::Default,
        };
        ui.ctx().set_cursor_icon(icon);
    }

    if response.double_clicked() {
        out.reset_view = true;
    }

    if response.hovered() {
        let (scroll_y, shift, ctrl) =
            ui.input(|i| (i.raw_scroll_delta.y, i.modifiers.shift, i.modifiers.ctrl));
        if scroll_y.abs() > 0.0
            && let Some(pos) = response.hover_pos()
        {
            let factor = if scroll_y > 0.0 { 0.85 } else { 1.0 / 0.85 };
            let zoom_x = !ctrl || shift;
            let zoom_y = !shift || ctrl;
            let new_x = if zoom_x {
                let cx = unmap_x(pos.x.clamp(area.left(), area.right()), (x_min, x_max));
                let span = (x_span * factor).max(1e-6);
                let frac = (cx - x_min) / x_span;
                Some((cx - frac * span, cx + (1.0 - frac) * span))
            } else {
                None
            };
            let new_y = if zoom_y {
                let cy = unmap_y(pos.y.clamp(area.top(), area.bottom()), (y_min, y_max));
                let span = (y_span * factor).max(1e-6);
                let frac = (cy - y_min) / y_span;
                Some((cy - frac * span, cy + (1.0 - frac) * span))
            } else {
                None
            };
            out.set_view = Some((new_x, new_y));
        }
    }

    if response.drag_started()
        && let Some(pos) = ui.input(|i| i.pointer.press_origin()).or(pointer_pos)
    {
        drag_state.start_pos = pos;
        drag_state.start_x = (x_min, x_max);
        drag_state.start_y = (y_min, y_max);
        drag_state.anchor_x = unmap_x(pos.x.clamp(area.left(), area.right()), (x_min, x_max));
        drag_state.kind = match hit_region(pos, area, full_rect, None) {
            HitRegion::XAxis => DragKind::ScaleX,
            HitRegion::YAxis => DragKind::ScaleY,
            HitRegion::PlotArea => DragKind::Pan,
            _ => DragKind::None,
        };
    }

    if response.dragged()
        && let Some(pos) = pointer_pos
    {
        match drag_state.kind {
            DragKind::Pan => {
                let dx_px = pos.x - drag_state.start_pos.x;
                let dy_px = pos.y - drag_state.start_pos.y;
                let sx = drag_state.start_x;
                let sy = drag_state.start_y;
                let dx = -f64::from(dx_px / area.width()) * (sx.1 - sx.0);
                let dy = f64::from(dy_px / area.height()) * (sy.1 - sy.0);
                out.set_view = Some((Some((sx.0 + dx, sx.1 + dx)), Some((sy.0 + dy, sy.1 + dy))));
            }
            DragKind::ScaleX => {
                let dx_px = f64::from(pos.x - drag_state.start_pos.x);
                let scale = (-dx_px * 0.008).exp().clamp(0.1, 10.0);
                let (s0, s1) = drag_state.start_x;
                let mid = 0.5 * (s0 + s1);
                let half = (0.5 * (s1 - s0) * scale).max(1e-6);
                out.set_view = Some((Some((mid - half, mid + half)), None));
            }
            DragKind::ScaleY => {
                let dy_px = f64::from(pos.y - drag_state.start_pos.y);
                let scale = (dy_px * 0.008).exp().clamp(0.1, 10.0);
                let (s0, s1) = drag_state.start_y;
                let mid = 0.5 * (s0 + s1);
                let half = (0.5 * (s1 - s0) * scale).max(1e-6);
                out.set_view = Some((None, Some((mid - half, mid + half))));
            }
            _ => {}
        }
    }

    if response.drag_stopped()
        || (drag_state.kind != DragKind::None && !ui.input(|i| i.pointer.any_down()))
    {
        drag_state.kind = DragKind::None;
    }

    out
}

fn paint_range_edge_handle(
    painter: &egui::Painter,
    theme: &AppTheme,
    area: Rect,
    x: f32,
    active: bool,
) {
    let line_width = if active { 2.2_f32 } else { 1.4_f32 };
    let line_color = if active {
        theme.accent
    } else {
        theme.accent.linear_multiply(0.8)
    };
    painter.line_segment(
        [Pos2::new(x, area.top()), Pos2::new(x, area.bottom())],
        Stroke::new(line_width, line_color),
    );

    // Centered pill grip handle on the selection edge
    let half_w = if active { 5.5_f32 } else { 4.5_f32 };
    let half_h = (area.height() * 0.14).clamp(11.0_f32, 18.0_f32);
    let cy = area.center().y;
    let handle_rect = Rect::from_min_max(
        Pos2::new((x - half_w).max(area.left() - half_w), cy - half_h),
        Pos2::new((x + half_w).min(area.right() + half_w), cy + half_h),
    );
    let fill = if active { theme.accent } else { theme.card };
    let grip_col = if active {
        theme.accent_fg
    } else {
        theme.accent
    };
    painter.rect_filled(handle_rect, CornerRadius::same(4), fill);
    painter.rect_stroke(
        handle_rect,
        CornerRadius::same(4),
        Stroke::new(1.2_f32, theme.accent),
        egui::StrokeKind::Inside,
    );
    // Subtle vertical grip lines inside the handle
    let tick_half = (half_h - 5.0_f32).max(3.0_f32);
    let cx = handle_rect.center().x;
    for dx in [-1.5_f32, 1.5_f32] {
        painter.line_segment(
            [
                Pos2::new(cx + dx, cy - tick_half),
                Pos2::new(cx + dx, cy + tick_half),
            ],
            Stroke::new(1.0_f32, grip_col),
        );
    }
}

fn hit_region(
    pos: Pos2,
    area: Rect,
    full_rect: Rect,
    range_edges: Option<(f32, f32)>,
) -> HitRegion {
    // Check range handles first (even if a handle sits flush on area.left() / area.right()).
    if pos.y >= area.top()
        && pos.y <= area.bottom()
        && let Some((rx0, rx1)) = range_edges
    {
        const HANDLE_HIT_PX: f32 = 10.0;
        let d0 = (pos.x - rx0).abs();
        let d1 = (pos.x - rx1).abs();
        if d0 <= HANDLE_HIT_PX || d1 <= HANDLE_HIT_PX {
            return if d0 <= d1 {
                HitRegion::RangeHandleLeft
            } else {
                HitRegion::RangeHandleRight
            };
        }
    }
    if area.contains(pos) {
        return HitRegion::PlotArea;
    }
    if pos.x >= full_rect.left()
        && pos.x < area.left()
        && pos.y >= area.top()
        && pos.y <= area.bottom()
    {
        return HitRegion::YAxis;
    }
    if pos.y > area.bottom()
        && pos.y <= full_rect.bottom()
        && pos.x >= area.left()
        && pos.x <= area.right()
    {
        return HitRegion::XAxis;
    }
    HitRegion::None
}

fn compute_auto_bounds(series: &[PlotSeries]) -> ((f64, f64), (f64, f64)) {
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
        return ((0.0, 5.0), (0.0, 1.0));
    }
    if (x_max - x_min).abs() < 1e-9 {
        let pad = (x_min.abs() * 0.2).max(0.5);
        x_min -= pad;
        x_max += pad;
    }
    if (y_max - y_min).abs() < 1e-6 {
        let pad = (y_min.abs() * 0.25).max(0.5);
        y_min -= pad;
        y_max += pad;
    } else {
        let pad = (y_max - y_min) * 0.1;
        y_min -= pad;
        y_max += pad;
    }
    ((x_min, x_max), (y_min, y_max))
}

fn format_readout(value: f64, unit: &str) -> String {
    let abs = value.abs();
    let prec = if abs >= 100.0 {
        1
    } else if abs >= 10.0 {
        2
    } else {
        3
    };
    if unit.is_empty() {
        format!("{value:.prec$}")
    } else {
        format!("{value:.prec$} {unit}")
    }
}

fn draw_dashed_line(
    painter: &egui::Painter,
    start: Pos2,
    end: Pos2,
    stroke: Stroke,
    dash: f32,
    gap: f32,
) {
    let delta = end - start;
    let len = delta.length();
    if len <= 1e-3 {
        return;
    }
    let dir = delta / len;
    let mut d = 0.0;
    while d < len {
        let a = start + dir * d;
        let b = start + dir * (d + dash).min(len);
        painter.line_segment([a, b], stroke);
        d += dash + gap;
    }
}

#[cfg(test)]
mod tests {
    use super::empty_graph_hint;

    #[test]
    fn empty_graph_hint_matches_connected_sensor_types() {
        assert_eq!(
            empty_graph_hint(0, 0, false),
            "Connect a sensor or add a simulated sensor to plot data"
        );
        assert_eq!(
            empty_graph_hint(0, 0, true),
            "No visible data for this graph"
        );
        assert_eq!(
            empty_graph_hint(1, 0, false),
            "Press Record (Space) to plot live data"
        );
        assert_eq!(
            empty_graph_hint(1, 1, false),
            "Press Record (Space) or +5 s (F) to plot live data"
        );
        assert_eq!(
            empty_graph_hint(2, 1, true),
            "Press Record (Space) or +5 s (F) to plot live data"
        );
    }
}
