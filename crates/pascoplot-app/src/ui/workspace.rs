//! Dynamic tiling & tabbed workspace built on `egui_tiles` with one-click layout presets
//! (`Stack`, `Columns`, `Grid`, `Tabs`) and per-pane maximize (`⛶`).

use std::collections::HashMap;

use egui::{Color32, RichText, Stroke, Ui, WidgetText};
use egui_tiles::{
    Behavior, Container, Linear, LinearDir, SimplificationOptions, TabState, Tile, TileId, Tiles,
    Tree, UiResponse,
};
use pascoplot_core::Session;
use pascoplot_core::analysis::AnalysisMode;
use pascoplot_core::kinematics::SmoothingMode;
use serde::{Deserialize, Serialize};

use crate::theme::{AppTheme, blend};
use crate::ui::data_table::show_data_table;
use crate::ui::plot_canvas::{PlotDragState, show_plot_canvas};
use crate::ui::widgets::{badge_pill, color_chip, toggle_button};

/// One leaf pane inside the dynamic tiling workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WorkspacePane {
    /// Interactive plot card for `Session::graphs` with the given `graph_id`.
    Graph(usize),
    /// Virtualized live data table for the active run.
    DataTable,
}

/// One-click layout presets that reorganize all open panes cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayoutPreset {
    /// Stacked vertically (classic PascoPlot layout, aligned X axes).
    Stack,
    /// Side-by-side horizontal columns.
    Columns,
    /// Automatic 2D grid (ideal for 3–4 graphs).
    Grid,
    /// Full-space tabbed view (one graph or table takes 100% of the canvas).
    Tabs,
}

impl LayoutPreset {
    /// All presets in toolbar order.
    pub const ALL: [Self; 4] = [Self::Stack, Self::Columns, Self::Grid, Self::Tabs];

    /// Short toolbar label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Stack => "Stack",
            Self::Columns => "Columns",
            Self::Grid => "Grid",
            Self::Tabs => "Tabs",
        }
    }
}

/// Manages the `egui_tiles::Tree`, active preset hint, and optional single-pane maximize state.
#[derive(Serialize, Deserialize)]
pub struct WorkspaceLayout {
    pub tree: Tree<WorkspacePane>,
    pub active_preset: LayoutPreset,
    pub maximized: Option<WorkspacePane>,
}

impl WorkspaceLayout {
    /// Serialize the current tiling/tab workspace layout to JSON for `.pascoplot` project files.
    #[must_use]
    pub fn to_json(&self) -> Option<serde_json::Value> {
        serde_json::to_value(self).ok()
    }

    /// Restore a saved layout from JSON (reconciling graph IDs with `session`), or fall back to
    /// the default vertical stack if no saved layout exists or it is invalid.
    #[must_use]
    pub fn from_json_or_session(val: Option<&serde_json::Value>, session: &Session) -> Self {
        if let Some(v) = val
            && let Ok(mut restored) = serde_json::from_value::<Self>(v.clone())
        {
            restored.sync_with_session(session);
            return restored;
        }
        Self::from_session(session, LayoutPreset::Stack, false)
    }

    /// Create a fresh layout initialized with the graphs currently in `session`.
    #[must_use]
    pub fn from_session(session: &Session, preset: LayoutPreset, include_table: bool) -> Self {
        let mut panes: Vec<WorkspacePane> = session
            .graphs
            .iter()
            .map(|g| WorkspacePane::Graph(g.id))
            .collect();
        if include_table {
            panes.push(WorkspacePane::DataTable);
        }
        let tree = build_tree(&panes, preset);
        Self {
            tree,
            active_preset: preset,
            maximized: None,
        }
    }

    /// Rebuild the tile tree into one of the four one-click presets, preserving all open panes.
    pub fn apply_preset(&mut self, session: &Session, preset: LayoutPreset) {
        let has_table = self.has_pane(WorkspacePane::DataTable);
        let mut panes: Vec<WorkspacePane> = session
            .graphs
            .iter()
            .map(|g| WorkspacePane::Graph(g.id))
            .collect();
        if has_table {
            panes.push(WorkspacePane::DataTable);
        }
        self.tree = build_tree(&panes, preset);
        self.active_preset = preset;
        self.maximized = None;
    }

    /// Check whether a specific pane is currently present in the tree.
    #[must_use]
    pub fn has_pane(&self, target: WorkspacePane) -> bool {
        self.find_tile(target).is_some()
    }

    /// Find the `TileId` of a specific leaf pane, if open.
    #[must_use]
    pub fn find_tile(&self, target: WorkspacePane) -> Option<TileId> {
        self.tree.tiles.iter().find_map(|(&id, tile)| match tile {
            Tile::Pane(p) if *p == target => Some(id),
            _ => None,
        })
    }

    /// Insert a new pane cleanly into the current layout (respecting active preset).
    pub fn add_pane(&mut self, pane: WorkspacePane) {
        if self.has_pane(pane) {
            return;
        }
        let new_tile = self.tree.tiles.insert_pane(pane);
        let Some(root_id) = self.tree.root else {
            let tabs = self.tree.tiles.insert_tab_tile(vec![new_tile]);
            self.tree.root = Some(tabs);
            return;
        };

        let add_to_root_tabs = self.active_preset == LayoutPreset::Tabs
            && matches!(
                self.tree.tiles.get(root_id),
                Some(Tile::Container(Container::Tabs(_)))
            );
        if add_to_root_tabs {
            if let Some(Tile::Container(Container::Tabs(tabs))) = self.tree.tiles.get_mut(root_id) {
                tabs.add_child(new_tile);
                tabs.set_active(new_tile);
            }
            return;
        }

        let wrapped = self.tree.tiles.insert_tab_tile(vec![new_tile]);
        match self.tree.tiles.get_mut(root_id) {
            Some(Tile::Container(Container::Linear(linear))) => {
                if pane == WorkspacePane::DataTable {
                    linear.shares.set_share(wrapped, 0.55);
                }
                linear.add_child(wrapped);
            }
            Some(Tile::Container(Container::Grid(grid))) => {
                grid.add_child(wrapped);
            }
            _ => {
                let new_root = match self.active_preset {
                    LayoutPreset::Columns => self.tree.tiles.insert_container(Linear::new(
                        LinearDir::Horizontal,
                        vec![root_id, wrapped],
                    )),
                    LayoutPreset::Grid => self.tree.tiles.insert_grid_tile(vec![root_id, wrapped]),
                    LayoutPreset::Stack | LayoutPreset::Tabs => {
                        let mut linear = Linear::new(LinearDir::Vertical, vec![root_id, wrapped]);
                        if pane == WorkspacePane::DataTable {
                            linear.shares.set_share(wrapped, 0.55);
                        }
                        self.tree.tiles.insert_container(linear)
                    }
                };
                self.tree.root = Some(new_root);
            }
        }
    }

    /// Remove a pane from the tile tree if present.
    pub fn remove_pane(&mut self, pane: WorkspacePane) {
        if self.maximized == Some(pane) {
            self.maximized = None;
        }
        if let Some(tid) = self.find_tile(pane) {
            self.tree.tiles.remove(tid);
            self.tree.simplify(&simplification_options());
        }
    }

    /// Toggle the Data Table pane in/out of the workspace tree.
    pub fn toggle_data_table(&mut self) {
        if self.has_pane(WorkspacePane::DataTable) {
            self.remove_pane(WorkspacePane::DataTable);
        } else {
            self.add_pane(WorkspacePane::DataTable);
            if self.maximized.is_some() {
                self.maximized = Some(WorkspacePane::DataTable);
            }
        }
    }

    /// Ensure the tile tree matches `session.graphs` (adds missing graphs, drops deleted ones).
    pub fn sync_with_session(&mut self, session: &Session) {
        let valid_graph_ids: Vec<usize> = session.graphs.iter().map(|g| g.id).collect();
        let stale: Vec<WorkspacePane> = self
            .tree
            .tiles
            .iter()
            .filter_map(|(_, tile)| match tile {
                Tile::Pane(WorkspacePane::Graph(gid)) if !valid_graph_ids.contains(gid) => {
                    Some(WorkspacePane::Graph(*gid))
                }
                _ => None,
            })
            .collect();
        for p in stale {
            self.remove_pane(p);
        }
        for gid in valid_graph_ids {
            if !self.has_pane(WorkspacePane::Graph(gid)) {
                self.add_pane(WorkspacePane::Graph(gid));
            }
        }
    }
}

fn simplification_options() -> SimplificationOptions {
    SimplificationOptions {
        all_panes_must_have_tabs: true,
        prune_empty_tabs: true,
        prune_empty_containers: true,
        prune_single_child_tabs: false,
        prune_single_child_containers: true,
        join_nested_linear_containers: true,
    }
}

fn build_tree(panes: &[WorkspacePane], preset: LayoutPreset) -> Tree<WorkspacePane> {
    let mut tiles = Tiles::default();
    if panes.is_empty() {
        return Tree::empty("pascoplot_workspace");
    }

    let leaf_ids: Vec<TileId> = panes.iter().map(|&p| tiles.insert_pane(p)).collect();

    let root = match preset {
        LayoutPreset::Tabs => tiles.insert_tab_tile(leaf_ids),
        LayoutPreset::Stack => {
            let tab_wrapped: Vec<TileId> = leaf_ids
                .into_iter()
                .map(|id| tiles.insert_tab_tile(vec![id]))
                .collect();
            tiles.insert_vertical_tile(tab_wrapped)
        }
        LayoutPreset::Columns => {
            let tab_wrapped: Vec<TileId> = leaf_ids
                .into_iter()
                .map(|id| tiles.insert_tab_tile(vec![id]))
                .collect();
            tiles.insert_horizontal_tile(tab_wrapped)
        }
        LayoutPreset::Grid => {
            let tab_wrapped: Vec<TileId> = leaf_ids
                .into_iter()
                .map(|id| tiles.insert_tab_tile(vec![id]))
                .collect();
            tiles.insert_grid_tile(tab_wrapped)
        }
    };

    Tree::new("pascoplot_workspace", root, tiles)
}

/// Pending actions emitted from inside tile panes to be handled after `tree.ui(...)`.
#[derive(Debug, Default)]
pub struct WorkspaceActions {
    pub remove_graph: Option<usize>,
    pub export_image: Option<(usize, bool)>,
    pub toggle_maximize: Option<WorkspacePane>,
}

/// `egui_tiles::Behavior` connecting `AppTheme`, `Session`, `PlotCanvas`, and `DataTable`.
pub struct WorkspaceBehavior<'a> {
    pub theme: &'a AppTheme,
    pub session: &'a mut Session,
    pub drag_states: &'a mut HashMap<usize, PlotDragState>,
    pub maximized: Option<WorkspacePane>,
    pub actions: WorkspaceActions,
}

impl Behavior<WorkspacePane> for WorkspaceBehavior<'_> {
    fn pane_ui(&mut self, ui: &mut Ui, _tile_id: TileId, pane: &mut WorkspacePane) -> UiResponse {
        render_pane_contents(
            ui,
            self.theme,
            self.session,
            self.drag_states,
            *pane,
            self.maximized == Some(*pane),
            &mut self.actions,
        );
        UiResponse::None
    }

    fn tab_title_for_pane(&mut self, pane: &WorkspacePane) -> WidgetText {
        match pane {
            WorkspacePane::DataTable => RichText::new("Data Table").size(12.0).into(),
            WorkspacePane::Graph(gid) => {
                if let Some(g) = self.session.graphs.iter().find(|g| g.id == *gid) {
                    let y = format_qty_short(self.session, &g.y_quantity);
                    let x = format_qty_short(self.session, &g.x_quantity);
                    let title = if g.show_fft {
                        format!("{y} (FFT)")
                    } else {
                        format!("{y} vs {x}")
                    };
                    RichText::new(title).size(12.0).into()
                } else {
                    RichText::new(format!("Graph {gid}")).size(12.0).into()
                }
            }
        }
    }

    fn is_tab_closable(&self, _tiles: &Tiles<WorkspacePane>, tile_id: TileId) -> bool {
        match _tiles.get(tile_id) {
            Some(Tile::Pane(WorkspacePane::DataTable)) => true,
            Some(Tile::Pane(WorkspacePane::Graph(_))) => self.session.graphs.len() > 1,
            _ => false,
        }
    }

    fn on_tab_close(&mut self, tiles: &mut Tiles<WorkspacePane>, tile_id: TileId) -> bool {
        match tiles.get(tile_id) {
            Some(Tile::Pane(WorkspacePane::DataTable)) => true,
            Some(Tile::Pane(WorkspacePane::Graph(gid))) if self.session.graphs.len() > 1 => {
                self.actions.remove_graph = Some(*gid);
                true
            }
            _ => false,
        }
    }

    fn simplification_options(&self) -> SimplificationOptions {
        simplification_options()
    }

    fn tab_bar_height(&self, _style: &egui::Style) -> f32 {
        26.0
    }

    fn gap_width(&self, _style: &egui::Style) -> f32 {
        6.0
    }

    fn tab_bar_color(&self, _visuals: &egui::Visuals) -> Color32 {
        self.theme.sidebar
    }

    fn tab_bg_color(
        &self,
        _visuals: &egui::Visuals,
        _tiles: &Tiles<WorkspacePane>,
        _tile_id: TileId,
        state: &TabState,
    ) -> Color32 {
        if state.active {
            self.theme.card
        } else if state.is_being_dragged {
            blend(self.theme.card, self.theme.accent, 0.25)
        } else {
            self.theme.sidebar
        }
    }

    fn tab_text_color(
        &self,
        _visuals: &egui::Visuals,
        _tiles: &Tiles<WorkspacePane>,
        _tile_id: TileId,
        state: &TabState,
    ) -> Color32 {
        if state.active {
            self.theme.foreground
        } else {
            self.theme.muted
        }
    }

    fn tab_outline_stroke(
        &self,
        _visuals: &egui::Visuals,
        _tiles: &Tiles<WorkspacePane>,
        _tile_id: TileId,
        state: &TabState,
    ) -> Stroke {
        if state.active {
            Stroke::new(1.0_f32, self.theme.accent)
        } else {
            Stroke::new(1.0_f32, self.theme.border)
        }
    }

    fn resize_stroke(&self, _style: &egui::Style, resize_state: egui_tiles::ResizeState) -> Stroke {
        match resize_state {
            egui_tiles::ResizeState::Idle => Stroke::new(1.0_f32, self.theme.border),
            egui_tiles::ResizeState::Hovering => Stroke::new(2.0_f32, self.theme.accent),
            egui_tiles::ResizeState::Dragging => Stroke::new(2.5_f32, self.theme.accent),
        }
    }

    fn drag_preview_stroke(&self, _visuals: &egui::Visuals) -> Stroke {
        Stroke::new(2.0_f32, self.theme.accent)
    }

    fn drag_preview_color(&self, _visuals: &egui::Visuals) -> Color32 {
        self.theme.accent.linear_multiply(0.18)
    }
}

/// Render either a Graph pane or the Data Table pane (used both inside `egui_tiles` and when
/// maximized full-screen).
pub fn render_pane_contents(
    ui: &mut Ui,
    theme: &AppTheme,
    session: &mut Session,
    drag_states: &mut HashMap<usize, PlotDragState>,
    pane: WorkspacePane,
    is_maximized: bool,
    actions: &mut WorkspaceActions,
) {
    egui::Frame::NONE
        .fill(theme.card)
        .stroke(Stroke::new(1.0_f32, theme.border))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| match pane {
            WorkspacePane::DataTable => {
                if show_data_table(ui, theme, session, is_maximized) {
                    actions.toggle_maximize = Some(WorkspacePane::DataTable);
                }
            }
            WorkspacePane::Graph(gid) => {
                render_graph_pane(ui, theme, session, drag_states, gid, is_maximized, actions);
            }
        });
}

fn render_graph_pane(
    ui: &mut Ui,
    theme: &AppTheme,
    session: &mut Session,
    drag_states: &mut HashMap<usize, PlotDragState>,
    gid: usize,
    is_maximized: bool,
    actions: &mut WorkspaceActions,
) {
    let Some(cfg_snapshot) = session.graphs.iter().find(|g| g.id == gid).cloned() else {
        return;
    };
    let series = session.series_for_graph(gid);
    let analyses = session.analyses_for_graph(gid, &series);
    let ffts = if cfg_snapshot.show_fft {
        session.fft_for_graph(gid, &series)
    } else {
        Vec::new()
    };

    // Compact graph header toolbar
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Y:").size(12.0).color(theme.muted));
        let mut y_qty = cfg_snapshot.y_quantity.clone();
        egui::ComboBox::from_id_salt(("y_qty", gid))
            .selected_text(format_qty_label(session, &y_qty))
            .show_ui(ui, |ui| {
                for q in &session.quantities {
                    let lbl = format_qty_label(session, &q.key);
                    ui.selectable_value(&mut y_qty, q.key.clone(), lbl);
                }
            });
        if y_qty != cfg_snapshot.y_quantity {
            let new_selected = session
                .find_quantity(&y_qty)
                .map(|q| q.sensor_ids.clone())
                .unwrap_or_default();
            if let Some(g) = session.graphs.iter_mut().find(|g| g.id == gid) {
                g.y_quantity = y_qty;
                g.selected_sensor_ids = new_selected;
                g.view_y = None;
            }
        }

        ui.label(RichText::new("X:").size(12.0).color(theme.muted));
        let mut x_qty = cfg_snapshot.x_quantity.clone();
        egui::ComboBox::from_id_salt(("x_qty", gid))
            .selected_text(format_qty_label(session, &x_qty))
            .show_ui(ui, |ui| {
                for q in &session.quantities {
                    let lbl = format_qty_label(session, &q.key);
                    ui.selectable_value(&mut x_qty, q.key.clone(), lbl);
                }
            });
        if x_qty != cfg_snapshot.x_quantity
            && let Some(g) = session.graphs.iter_mut().find(|g| g.id == gid)
        {
            g.x_quantity = x_qty;
            g.view_x = None;
        }

        if series.iter().any(|s| s.derived) {
            badge_pill(
                ui,
                "Derived",
                theme.muted,
                theme.background,
                theme.corner_radius,
            );
        }

        // Analysis dropdown
        let mut mode = cfg_snapshot.analysis_mode;
        egui::ComboBox::from_id_salt(("analysis", gid))
            .selected_text(mode.label())
            .show_ui(ui, |ui| {
                for m in AnalysisMode::ALL {
                    ui.selectable_value(&mut mode, m, m.label());
                }
            });
        if mode != cfg_snapshot.analysis_mode
            && let Some(g) = session.graphs.iter_mut().find(|g| g.id == gid)
        {
            g.analysis_mode = mode;
        }

        // Smoothing dropdown
        let mut sm = cfg_snapshot.smoothing;
        egui::ComboBox::from_id_salt(("smooth", gid))
            .selected_text(sm.label())
            .width(115.0)
            .show_ui(ui, |ui| {
                for opt in SmoothingMode::ALL {
                    ui.selectable_value(&mut sm, opt, opt.label());
                }
            });
        if sm != cfg_snapshot.smoothing
            && let Some(g) = session.graphs.iter_mut().find(|g| g.id == gid)
        {
            g.smoothing = sm;
        }

        if toggle_button(ui, theme, "FFT", cfg_snapshot.show_fft).clicked()
            && let Some(g) = session.graphs.iter_mut().find(|g| g.id == gid)
        {
            g.show_fft = !g.show_fft;
        }

        if toggle_button(ui, theme, "Slope", cfg_snapshot.show_tangent).clicked()
            && let Some(g) = session.graphs.iter_mut().find(|g| g.id == gid)
        {
            g.show_tangent = !g.show_tangent;
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let max_lbl = if is_maximized { "Restore" } else { "Max" };
            if ui.small_button(max_lbl).clicked() {
                actions.toggle_maximize = Some(WorkspacePane::Graph(gid));
            }
            if ui.small_button("PNG").clicked() {
                actions.export_image = Some((gid, true));
            }
            if ui.small_button("SVG").clicked() {
                actions.export_image = Some((gid, false));
            }
        });
    });

    // Multi-sensor overlay toggle chips & range pill
    let y_sensors: Vec<(String, String, usize, Option<String>, bool)> = session
        .find_quantity(&cfg_snapshot.y_quantity)
        .map(|q| {
            q.sensor_ids
                .iter()
                .filter_map(|sid| {
                    session.sensors.iter().find(|s| &s.id == sid).map(|s| {
                        (
                            s.id.clone(),
                            s.name.clone(),
                            s.color_index,
                            s.custom_color.clone(),
                            cfg_snapshot
                                .selected_sensor_ids
                                .iter()
                                .any(|id| id == &s.id),
                        )
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let calc_col_info: Option<(String, String)> = session
        .calculated_columns
        .iter()
        .find(|c| c.name == cfg_snapshot.y_quantity)
        .map(|c| (c.name.clone(), c.formula.clone()));

    if !y_sensors.is_empty() || calc_col_info.is_some() {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let can_toggle = y_sensors.len() > 1;
            for (sid, sname, cidx, ccustom, selected) in y_sensors {
                let col = theme.series_color(cidx, ccustom.as_deref());
                let resp = color_chip(ui, theme, &sname, col, selected);
                if can_toggle
                    && resp.clicked()
                    && let Some(g) = session.graphs.iter_mut().find(|g| g.id == gid)
                {
                    if selected && g.selected_sensor_ids.len() > 1 {
                        g.selected_sensor_ids.retain(|id| id != &sid);
                    } else if !selected {
                        g.selected_sensor_ids.push(sid);
                    }
                }
            }
            if let Some((cname, formula)) = calc_col_info {
                let _ = color_chip(
                    ui,
                    theme,
                    &format!("ƒ(x) {cname} = {formula}"),
                    theme.accent,
                    true,
                );
            }
        });
    }

    ui.add_space(4.0);

    // Reserve exact height for range pill + analysis readout strip below plot if active
    let mut footer_reserve = 0.0_f32;
    if cfg_snapshot.range.is_some() {
        footer_reserve += 24.0;
    }
    if !analyses.is_empty() && !cfg_snapshot.show_fft {
        footer_reserve += (analyses.len() as f32) * 22.0 + 6.0;
    }
    let canvas_h = (ui.available_height() - footer_reserve).max(110.0);

    let x_label = format_qty_label(session, &cfg_snapshot.x_quantity);
    let y_unit = session.quantity_unit(&cfg_snapshot.y_quantity).to_string();

    let inter = show_plot_canvas(
        ui,
        theme,
        &cfg_snapshot,
        &series,
        &analyses,
        &ffts,
        &x_label,
        &y_unit,
        session.interaction_mode,
        session.hover_index,
        drag_states,
        canvas_h,
    );

    if let Some((nx, ny)) = inter.set_view {
        session.set_graph_view(gid, nx, ny);
    }
    if inter.reset_view {
        session.reset_graph_view(gid);
    }
    if let Some(new_range) = inter.set_range
        && let Some(g) = session.graphs.iter_mut().find(|g| g.id == gid)
    {
        g.range = new_range;
    }
    if let Some(new_hover) = inter.set_hover {
        session.hover_index = new_hover;
    }

    if let Some((r0, r1)) = cfg_snapshot.range {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui
                .small_button(format!("Range: [{r0:.2}, {r1:.2}] ×"))
                .clicked()
                && let Some(g) = session.graphs.iter_mut().find(|g| g.id == gid)
            {
                g.range = None;
            }
        });
    }

    if !analyses.is_empty() && !cfg_snapshot.show_fft {
        ui.add_space(4.0);
        for entry in &analyses {
            let col = theme.series_color(entry.color_index, entry.custom_color.as_deref());
            let summary = entry.result.summary();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("● {}: {summary}", entry.label))
                        .size(12.0)
                        .color(col),
                );
                if entry.result.valid && ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(summary);
                }
            });
        }
    }
}

fn format_qty_label(session: &Session, key: &str) -> String {
    let display = if key == "time" { "Time" } else { key };
    let unit = session.quantity_unit(key);
    if unit.is_empty() {
        display.to_string()
    } else {
        format!("{display} ({unit})")
    }
}

fn format_qty_short(session: &Session, key: &str) -> String {
    let _ = session;
    if key == "time" {
        "Time".into()
    } else {
        key.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_preset_stays_vertical_after_single_pane_simplification() {
        let mut session = Session::new();
        let mut ws = WorkspaceLayout::from_session(&session, LayoutPreset::Stack, false);
        // Simulate egui_tiles simplifying a single-child vertical container down to Tabs.
        ws.tree.simplify(&simplification_options());

        let g2 = session.add_graph().expect("second graph");
        ws.add_pane(WorkspacePane::Graph(g2));

        let root_id = ws.tree.root.expect("root");
        assert!(matches!(
            ws.tree.tiles.get(root_id),
            Some(Tile::Container(Container::Linear(l))) if l.dir == LinearDir::Vertical && l.children.len() == 2
        ));
    }

    #[test]
    fn presets_and_data_table_toggle_and_sync_work() {
        let mut session = Session::new();
        let g2 = session.add_graph().expect("second graph");
        let mut ws = WorkspaceLayout::from_session(&session, LayoutPreset::Tabs, false);

        let root_id = ws.tree.root.expect("root");
        assert!(matches!(
            ws.tree.tiles.get(root_id),
            Some(Tile::Container(Container::Tabs(t))) if t.children.len() == 2
        ));

        ws.toggle_data_table();
        assert!(ws.has_pane(WorkspacePane::DataTable));

        ws.apply_preset(&session, LayoutPreset::Columns);
        let root_id = ws.tree.root.expect("root");
        assert!(matches!(
            ws.tree.tiles.get(root_id),
            Some(Tile::Container(Container::Linear(l))) if l.dir == LinearDir::Horizontal && l.children.len() == 3
        ));

        ws.apply_preset(&session, LayoutPreset::Grid);
        let root_id = ws.tree.root.expect("root");
        assert!(matches!(
            ws.tree.tiles.get(root_id),
            Some(Tile::Container(Container::Grid(_)))
        ));

        ws.maximized = Some(WorkspacePane::Graph(g2));
        session.remove_graph(g2);
        ws.sync_with_session(&session);
        assert!(!ws.has_pane(WorkspacePane::Graph(g2)));
        assert_eq!(ws.maximized, None);
    }

    #[test]
    fn workspace_layout_json_round_trip_preserves_splits_table_and_preset() {
        let mut session = Session::new();
        let g2 = session.add_graph().expect("second graph");
        let mut ws = WorkspaceLayout::from_session(&session, LayoutPreset::Columns, true);
        ws.maximized = Some(WorkspacePane::Graph(g2));

        let json = ws.to_json().expect("serialize workspace layout");
        let restored = WorkspaceLayout::from_json_or_session(Some(&json), &session);

        assert_eq!(restored.active_preset, LayoutPreset::Columns);
        assert_eq!(restored.maximized, Some(WorkspacePane::Graph(g2)));
        assert!(restored.has_pane(WorkspacePane::DataTable));
        assert!(restored.has_pane(WorkspacePane::Graph(1)));
        assert!(restored.has_pane(WorkspacePane::Graph(g2)));
        let root_id = restored.tree.root.expect("root");
        assert!(matches!(
            restored.tree.tiles.get(root_id),
            Some(Tile::Container(Container::Linear(l))) if l.dir == LinearDir::Horizontal && l.children.len() == 3
        ));
    }
}
