//! Built-in User Manual reader rendered from the embedded `MANUAL.md` in an independent OS window
//! (secondary `eframe` viewport) so teachers and students can place it on another monitor or
//! workspace while using PascoPlot.

use std::sync::{Arc, OnceLock};

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Color32, Context, FontFamily, FontId, Id, Key, Margin, RichText, ScrollArea, SidePanel,
    Stroke, TextEdit, Ui, Vec2, ViewportBuilder, ViewportClass, ViewportId, Window,
};

use crate::theme::{AppTheme, blend};

const MANUAL_MD: &str = include_str!("../../../../MANUAL.md");

/// Persistent UI state for the built-in User Manual window.
#[derive(Debug, Default)]
pub struct ManualState {
    pub open: bool,
    pub active_section: usize,
    pub search: String,
    scroll_to_top: bool,
    focus_search: bool,
    focus_window: bool,
    was_open: bool,
}

impl ManualState {
    /// Open (or focus) the manual window, optionally jumping to a specific section index.
    pub fn open_window(&mut self, section: Option<usize>) {
        self.open = true;
        self.focus_window = true;
        if let Some(idx) = section {
            let doc = manual_doc();
            if idx < doc.sections.len() {
                self.active_section = idx;
                self.scroll_to_top = true;
            }
        }
    }

    /// Toggle the manual window open/closed.
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }
}

/// Parsed manual document split into navigable `##` sections.
#[derive(Debug, Clone)]
pub struct ManualDoc {
    pub title: String,
    pub intro: Vec<Block>,
    pub sections: Vec<ManualSection>,
}

/// One top-level `##` manual category.
#[derive(Debug, Clone)]
pub struct ManualSection {
    pub title: String,
    pub blocks: Vec<Block>,
    search_blob: String,
}

impl ManualSection {
    /// Case-insensitive substring check matching all space-separated search terms.
    #[must_use]
    pub fn matches_query(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        q.split_whitespace()
            .all(|word| self.search_blob.contains(word))
    }
}

/// Block-level Markdown element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Subheading(String),
    Paragraph(Vec<Span>),
    BulletList(Vec<Vec<Span>>),
    NumberedList(Vec<(String, Vec<Span>)>),
    Callout {
        kind: CalloutKind,
        spans: Vec<Span>,
    },
    Table {
        headers: Vec<Vec<Span>>,
        rows: Vec<Vec<Vec<Span>>>,
    },
    Divider,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutKind {
    Tip,
    Note,
}

/// Inline styled span within a paragraph, list item, callout, or table cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Span {
    Text(String),
    Bold(String),
    Italic(String),
    Code(String),
}

static PARSED_MANUAL: OnceLock<ManualDoc> = OnceLock::new();

/// Access the lazily-parsed embedded `MANUAL.md`.
pub fn manual_doc() -> &'static ManualDoc {
    PARSED_MANUAL.get_or_init(|| parse_markdown(MANUAL_MD))
}

/// Parse `MANUAL.md` into structured sections and blocks.
#[must_use]
pub fn parse_markdown(md: &str) -> ManualDoc {
    let mut title = String::from("PascoPlot User Manual");
    let mut intro: Vec<Block> = Vec::new();
    let mut sections: Vec<(String, Vec<Block>, String)> = Vec::new();

    let lines: Vec<&str> = md.lines().collect();
    let mut idx = 0usize;

    let push_block = |sections: &mut Vec<(String, Vec<Block>, String)>,
                      intro: &mut Vec<Block>,
                      block: Block,
                      raw_text: &str| {
        if let Some((_, blocks, blob)) = sections.last_mut() {
            blocks.push(block);
            blob.push(' ');
            blob.push_str(&raw_text.to_lowercase());
        } else {
            intro.push(block);
        }
    };

    while idx < lines.len() {
        let line = lines[idx].trim_end();
        let trimmed = line.trim();

        if trimmed.is_empty() {
            idx += 1;
            continue;
        }

        // Document title (`# ...`)
        if let Some(rest) = trimmed.strip_prefix("# ") {
            title = rest.trim().to_string();
            idx += 1;
            continue;
        }

        // Top-level category (`## ...`)
        if let Some(rest) = trimmed.strip_prefix("## ") {
            let heading = rest.trim().to_string();
            let blob = heading.to_lowercase();
            sections.push((heading, Vec::new(), blob));
            idx += 1;
            continue;
        }

        // Subheading (`### ...`)
        if let Some(rest) = trimmed.strip_prefix("### ") {
            let sub = rest.trim().to_string();
            push_block(
                &mut sections,
                &mut intro,
                Block::Subheading(sub.clone()),
                &sub,
            );
            idx += 1;
            continue;
        }

        // Horizontal rule (`---`)
        if trimmed == "---" || trimmed == "***" {
            // Skip trailing section dividers right before the next `##` heading so each
            // individual section view stays clean without a stray rule at the bottom.
            let mut look = idx + 1;
            while look < lines.len() && lines[look].trim().is_empty() {
                look += 1;
            }
            if look < lines.len() && !lines[look].trim().starts_with("## ") {
                push_block(&mut sections, &mut intro, Block::Divider, "");
            }
            idx += 1;
            continue;
        }

        // Callout blockquote (`> ...`)
        if trimmed.starts_with('>') {
            let mut parts = Vec::new();
            while idx < lines.len() {
                let t = lines[idx].trim();
                if let Some(rest) = t.strip_prefix('>') {
                    parts.push(rest.trim());
                    idx += 1;
                } else {
                    break;
                }
            }
            let combined = parts.join(" ");
            let kind = if combined.starts_with("**Tip:**") || combined.starts_with("Tip:") {
                CalloutKind::Tip
            } else {
                CalloutKind::Note
            };
            let spans = parse_inline(&combined);
            push_block(
                &mut sections,
                &mut intro,
                Block::Callout { kind, spans },
                &combined,
            );
            continue;
        }

        // Pipe table (`| a | b |` followed by `| --- | --- |`)
        if trimmed.starts_with('|')
            && idx + 1 < lines.len()
            && is_table_separator(lines[idx + 1].trim())
        {
            let header_cells = split_table_row(trimmed);
            let headers: Vec<Vec<Span>> = header_cells.iter().map(|c| parse_inline(c)).collect();
            let mut raw_acc = header_cells.join(" ");
            idx += 2;
            let mut rows = Vec::new();
            while idx < lines.len() {
                let rt = lines[idx].trim();
                if !rt.starts_with('|') {
                    break;
                }
                let cells = split_table_row(rt);
                raw_acc.push(' ');
                raw_acc.push_str(&cells.join(" "));
                rows.push(cells.iter().map(|c| parse_inline(c)).collect());
                idx += 1;
            }
            push_block(
                &mut sections,
                &mut intro,
                Block::Table { headers, rows },
                &raw_acc,
            );
            continue;
        }

        // Bullet list (`- ` or `* `)
        if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
            let mut items = Vec::new();
            let mut raw_acc = String::new();
            while idx < lines.len() {
                let t = lines[idx].trim();
                if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                    raw_acc.push(' ');
                    raw_acc.push_str(rest);
                    items.push(parse_inline(rest.trim()));
                    idx += 1;
                } else {
                    break;
                }
            }
            push_block(
                &mut sections,
                &mut intro,
                Block::BulletList(items),
                &raw_acc,
            );
            continue;
        }

        // Numbered list (`1. `, `2. `, ...)
        if let Some((num, _)) = split_numbered_item(trimmed) {
            let _ = num;
            let mut items = Vec::new();
            let mut raw_acc = String::new();
            while idx < lines.len() {
                let t = lines[idx].trim();
                if let Some((n, rest)) = split_numbered_item(t) {
                    raw_acc.push(' ');
                    raw_acc.push_str(rest);
                    items.push((n.to_string(), parse_inline(rest.trim())));
                    idx += 1;
                } else {
                    break;
                }
            }
            push_block(
                &mut sections,
                &mut intro,
                Block::NumberedList(items),
                &raw_acc,
            );
            continue;
        }

        // Paragraph (accumulate consecutive plain lines)
        let mut para_lines = Vec::new();
        while idx < lines.len() {
            let t = lines[idx].trim();
            if t.is_empty()
                || t.starts_with('#')
                || t.starts_with('>')
                || t.starts_with("- ")
                || t.starts_with("* ")
                || t.starts_with('|')
                || t == "---"
                || t == "***"
                || split_numbered_item(t).is_some()
            {
                break;
            }
            para_lines.push(t);
            idx += 1;
        }
        let combined = para_lines.join(" ");
        let spans = parse_inline(&combined);
        push_block(
            &mut sections,
            &mut intro,
            Block::Paragraph(spans),
            &combined,
        );
    }

    ManualDoc {
        title,
        intro,
        sections: sections
            .into_iter()
            .map(|(title, blocks, search_blob)| ManualSection {
                title,
                blocks,
                search_blob,
            })
            .collect(),
    }
}

fn is_table_separator(line: &str) -> bool {
    line.starts_with('|')
        && line.contains("---")
        && line
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn split_table_row(line: &str) -> Vec<String> {
    let inner = line.trim().trim_start_matches('|').trim_end_matches('|');
    inner.split('|').map(|c| c.trim().to_string()).collect()
}

fn split_numbered_item(line: &str) -> Option<(&str, &str)> {
    let dot = line.find(". ")?;
    let prefix = &line[..dot];
    if !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit()) {
        Some((prefix, &line[dot + 2..]))
    } else {
        None
    }
}

/// Parse inline `` `code` ``, `**bold**`, and `*italic*` spans.
#[must_use]
pub fn parse_inline(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;

    let flush_text = |buf: &mut String, out: &mut Vec<Span>| {
        if !buf.is_empty() {
            out.push(Span::Text(std::mem::take(buf)));
        }
    };

    while i < bytes.len() {
        // Inline code: `...`
        if bytes[i] == b'`'
            && let Some(rel_end) = text[i + 1..].find('`')
        {
            flush_text(&mut buf, &mut out);
            out.push(Span::Code(text[i + 1..i + 1 + rel_end].to_string()));
            i += rel_end + 2;
            continue;
        }

        // Bold: **...**
        if bytes[i] == b'*'
            && i + 1 < bytes.len()
            && bytes[i + 1] == b'*'
            && let Some(rel_end) = text[i + 2..].find("**")
            && rel_end > 0
        {
            flush_text(&mut buf, &mut out);
            out.push(Span::Bold(text[i + 2..i + 2 + rel_end].to_string()));
            i += rel_end + 4;
            continue;
        }

        // Italic: *...* (only when not adjacent to spaces or another `*`)
        if bytes[i] == b'*'
            && i + 1 < bytes.len()
            && bytes[i + 1] != b' '
            && bytes[i + 1] != b'*'
            && let Some(rel_end) = text[i + 1..].find('*')
            && rel_end > 0
            && !text[i + 1..i + 1 + rel_end].ends_with(' ')
        {
            flush_text(&mut buf, &mut out);
            out.push(Span::Italic(text[i + 1..i + 1 + rel_end].to_string()));
            i += rel_end + 2;
            continue;
        }

        // Regular UTF-8 character
        let ch = text[i..].chars().next().unwrap_or(' ');
        buf.push(ch);
        i += ch.len_utf8();
    }

    flush_text(&mut buf, &mut out);
    out
}

/// Show the User Manual in a separate OS window when `state.open` is true.
///
/// Falls back gracefully to an in-app floating window if the backend reports
/// [`ViewportClass::Embedded`].
pub fn show_manual_window(
    ctx: &Context,
    theme: &AppTheme,
    state: &mut ManualState,
    window_icon: Option<Arc<egui::IconData>>,
) {
    if !state.open {
        state.was_open = false;
        return;
    }

    let viewport_id = ViewportId::from_hash_of("pascoplot_user_manual");
    let mut builder = ViewportBuilder::default()
        .with_app_id("pascoplot-manual")
        .with_title("PascoPlot — User Manual")
        .with_inner_size([960.0, 680.0])
        .with_min_inner_size([640.0, 420.0]);
    if let Some(icon) = window_icon {
        builder = builder.with_icon(icon);
    }

    ctx.show_viewport_immediate(viewport_id, builder, |vctx, class| {
        if class == ViewportClass::Embedded {
            let mut open = state.open;
            Window::new("PascoPlot — User Manual")
                .default_size([860.0, 620.0])
                .resizable(true)
                .collapsible(false)
                .open(&mut open)
                .show(vctx, |ui| {
                    render_manual_contents(ui, theme, state);
                });
            if !open {
                state.open = false;
            }
            return;
        }

        // Handle OS window close button (`X`) without closing the main PascoPlot window.
        if vctx.input(|i| i.viewport().close_requested()) {
            state.open = false;
            return;
        }

        if state.focus_window {
            vctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            state.focus_window = false;
        }

        // Keyboard shortcuts scoped to the manual window:
        // - Ctrl+F focuses search
        // - F1 closes the manual window
        // - Esc clears active search or closes the manual window
        let mut close_now = false;
        vctx.input(|i| {
            let cmd = i.modifiers.command || i.modifiers.ctrl;
            if cmd && i.key_pressed(Key::F) {
                state.focus_search = true;
            } else if i.key_pressed(Key::F1) && state.was_open {
                close_now = true;
            } else if i.key_pressed(Key::Escape) {
                if !state.search.is_empty() {
                    state.search.clear();
                } else {
                    close_now = true;
                }
            }
        });
        if close_now {
            state.open = false;
            return;
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(theme.background))
            .show(vctx, |ui| {
                render_manual_contents(ui, theme, state);
            });
    });

    state.was_open = state.open;
}

fn render_manual_contents(ui: &mut Ui, theme: &AppTheme, state: &mut ManualState) {
    let doc = manual_doc();
    let matching_indices: Vec<usize> = doc
        .sections
        .iter()
        .enumerate()
        .filter(|(_, s)| s.matches_query(&state.search))
        .map(|(idx, _)| idx)
        .collect();

    if !matching_indices.is_empty() && !matching_indices.contains(&state.active_section) {
        state.active_section = matching_indices[0];
        state.scroll_to_top = true;
    }

    // Adapt sidebar width cleanly on narrower windows so the reading pane stays comfortable.
    let total_w = ui.available_width();
    let toc_width = if total_w < 740.0 { 184.0 } else { 226.0 };

    // Left category navigation sidebar
    SidePanel::left("manual_toc_panel")
        .exact_width(toc_width)
        .resizable(false)
        .frame(
            egui::Frame::NONE
                .fill(theme.sidebar)
                .stroke(Stroke::new(1.0_f32, theme.border))
                .inner_margin(Margin::same(12)),
        )
        .show_inside(ui, |ui| {
            ui.set_max_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    RichText::new(&doc.title)
                        .size(15.0)
                        .strong()
                        .color(theme.foreground),
                )
                .wrap(),
            );
            ui.label(
                RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                    .size(11.5)
                    .color(theme.muted),
            );
            ui.add_space(8.0);

            // Search box (`Ctrl+F`)
            let search_id = Id::new("manual_search_input");
            ui.horizontal(|ui| {
                let width = if state.search.is_empty() {
                    ui.available_width()
                } else {
                    (ui.available_width() - 26.0).max(80.0)
                };
                let resp = ui.add_sized(
                    [width, 26.0],
                    TextEdit::singleline(&mut state.search)
                        .id(search_id)
                        .hint_text("Search... (Ctrl+F)"),
                );
                if state.focus_search {
                    resp.request_focus();
                    state.focus_search = false;
                }
                if !state.search.is_empty()
                    && ui
                        .small_button("×")
                        .on_hover_text("Clear search (Esc)")
                        .clicked()
                {
                    state.search.clear();
                }
            });

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);

            ScrollArea::vertical()
                .id_salt("manual_toc_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if matching_indices.is_empty() {
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new("No matching topics found.")
                                    .size(12.5)
                                    .color(theme.muted),
                            )
                            .wrap(),
                        );
                        return;
                    }

                    for &sec_idx in &matching_indices {
                        let sec = &doc.sections[sec_idx];
                        let selected = sec_idx == state.active_section;
                        let fill = if selected {
                            theme.accent
                        } else {
                            Color32::TRANSPARENT
                        };
                        let fg = if selected {
                            theme.accent_fg
                        } else {
                            theme.foreground
                        };
                        let btn = egui::Button::new(
                            RichText::new(&sec.title).size(12.5).strong().color(fg),
                        )
                        .wrap()
                        .fill(fill)
                        .stroke(if selected {
                            Stroke::NONE
                        } else {
                            Stroke::new(0.0_f32, Color32::TRANSPARENT)
                        })
                        .min_size(Vec2::new(ui.available_width(), 28.0))
                        .corner_radius(egui::CornerRadius::same(theme.corner_radius.round() as u8));

                        if ui
                            .with_layout(egui::Layout::top_down_justified(Align::LEFT), |ui| {
                                ui.add(btn)
                            })
                            .inner
                            .clicked()
                        {
                            state.active_section = sec_idx;
                            state.scroll_to_top = true;
                        }
                        ui.add_space(3.0);
                    }
                });
        });

    // Main readable content area
    let h_margin: i8 = if total_w < 740.0 { 16 } else { 26 };
    egui::CentralPanel::default()
        .frame(
            egui::Frame::NONE
                .fill(theme.background)
                .inner_margin(Margin::symmetric(h_margin, 18)),
        )
        .show_inside(ui, |ui| {
            // Compute content width dynamically every frame from the current window width so
            // tiling/fullscreen/monitor changes (e.g. Hyprland) reflow smoothly without clipping.
            let content_width = (ui.available_width() - 16.0).max(220.0);

            let mut scroll = ScrollArea::vertical()
                .id_salt("manual_content_scroll")
                .auto_shrink([false, false]);
            if state.scroll_to_top {
                scroll = scroll.vertical_scroll_offset(0.0);
                state.scroll_to_top = false;
            }

            scroll.show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(content_width, 0.0),
                    egui::Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.set_width(content_width);
                        ui.set_max_width(content_width);

                        if matching_indices.is_empty() {
                            ui.add_space(24.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!(
                                        "No sections match \"{}\".",
                                        state.search.trim()
                                    ))
                                    .size(15.0)
                                    .color(theme.muted),
                                )
                                .wrap(),
                            );
                            ui.add_space(8.0);
                            if ui.button("Clear Search").clicked() {
                                state.search.clear();
                            }
                            return;
                        }

                        let Some(section) = doc.sections.get(state.active_section) else {
                            return;
                        };

                        // Intro banner on Getting Started
                        if state.active_section == 0 && !doc.intro.is_empty() {
                            for b in &doc.intro {
                                render_block(ui, theme, b, content_width);
                            }
                            ui.add_space(6.0);
                        }

                        ui.add(
                            egui::Label::new(
                                RichText::new(&section.title)
                                    .size(22.0)
                                    .strong()
                                    .color(theme.foreground),
                            )
                            .wrap(),
                        );
                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(10.0);

                        for block in &section.blocks {
                            render_block(ui, theme, block, content_width);
                        }

                        // Bottom Previous / Next topic buttons constrained strictly to content_width
                        ui.add_space(18.0);
                        ui.separator();
                        ui.add_space(10.0);
                        let pos = matching_indices
                            .iter()
                            .position(|&i| i == state.active_section);
                        ui.horizontal_wrapped(|ui| {
                            ui.set_width(content_width);
                            if let Some(p) = pos
                                && p > 0
                            {
                                let prev_idx = matching_indices[p - 1];
                                let prev_title = &doc.sections[prev_idx].title;
                                if ui.button(format!("← {prev_title}")).clicked() {
                                    state.active_section = prev_idx;
                                    state.scroll_to_top = true;
                                }
                            }
                            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                if let Some(p) = pos
                                    && p + 1 < matching_indices.len()
                                {
                                    let next_idx = matching_indices[p + 1];
                                    let next_title = &doc.sections[next_idx].title;
                                    if ui.button(format!("{next_title} →")).clicked() {
                                        state.active_section = next_idx;
                                        state.scroll_to_top = true;
                                    }
                                }
                            });
                        });
                        ui.add_space(16.0);
                    },
                );
            });
        });
}

fn render_block(ui: &mut Ui, theme: &AppTheme, block: &Block, content_width: f32) {
    match block {
        Block::Subheading(text) => {
            ui.add_space(10.0);
            ui.add(
                egui::Label::new(RichText::new(text).size(16.5).strong().color(theme.accent))
                    .wrap(),
            );
            ui.add_space(5.0);
        }
        Block::Paragraph(spans) => {
            let job = spans_to_layout_job(spans, theme, 13.5, theme.foreground, content_width);
            ui.add(egui::Label::new(job).wrap());
            ui.add_space(8.0);
        }
        Block::BulletList(items) => {
            let text_width = (content_width - 24.0).max(120.0);
            for item in items {
                ui.horizontal_top(|ui| {
                    ui.set_max_width(content_width);
                    ui.add_space(6.0);
                    ui.label(RichText::new("•").size(13.5).strong().color(theme.accent));
                    ui.add_space(4.0);
                    let job = spans_to_layout_job(item, theme, 13.5, theme.foreground, text_width);
                    ui.add(egui::Label::new(job).wrap());
                });
                ui.add_space(4.0);
            }
            ui.add_space(6.0);
        }
        Block::NumberedList(items) => {
            let text_width = (content_width - 30.0).max(120.0);
            for (num, item) in items {
                ui.horizontal_top(|ui| {
                    ui.set_max_width(content_width);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("{num}."))
                            .size(13.5)
                            .strong()
                            .color(theme.accent),
                    );
                    ui.add_space(4.0);
                    let job = spans_to_layout_job(item, theme, 13.5, theme.foreground, text_width);
                    ui.add(egui::Label::new(job).wrap());
                });
                ui.add_space(4.0);
            }
            ui.add_space(6.0);
        }
        Block::Callout { kind, spans } => {
            let stripe_color = match kind {
                CalloutKind::Tip => theme.green,
                CalloutKind::Note => theme.accent,
            };
            // Neutral elevated card surface with a crisp left accent stripe ensures full
            // readability of body text, bold labels, and inline code across Dark, Light, and
            // custom Omarchy desktop themes.
            let inner_w = (content_width - 28.0).max(140.0);
            let resp = egui::Frame::NONE
                .fill(theme.card)
                .stroke(Stroke::new(1.0_f32, theme.border))
                .corner_radius(egui::CornerRadius::same(theme.corner_radius.round() as u8))
                .inner_margin(Margin {
                    left: 15,
                    right: 12,
                    top: 9,
                    bottom: 9,
                })
                .show(ui, |ui| {
                    ui.set_width(inner_w);
                    ui.set_max_width(inner_w);
                    let job = spans_to_layout_job(spans, theme, 13.0, theme.foreground, inner_w);
                    ui.add(egui::Label::new(job).wrap());
                });
            // Draw crisp 3.5px left accent stripe inside the callout border.
            let r = resp.response.rect;
            let stripe_rect = egui::Rect::from_min_max(
                egui::pos2(r.left() + 1.0, r.top() + 2.0),
                egui::pos2(r.left() + 4.5, r.bottom() - 2.0),
            );
            ui.painter().rect_filled(stripe_rect, 2.0, stripe_color);
            ui.add_space(10.0);
        }
        Block::Table { headers, rows } => {
            let num_cols = headers.len().max(1);
            let outer_w = (content_width - 4.0).max(180.0);
            let row_w = (outer_w - 16.0).max(160.0);
            let col_gap = 16.0_f32;
            let col_widths: Vec<f32> = if num_cols == 2 {
                let usable = (row_w - col_gap).max(120.0);
                vec![usable * 0.42, usable * 0.58]
            } else {
                let gap = col_gap * (num_cols.saturating_sub(1) as f32);
                let each = ((row_w - gap) / num_cols as f32).max(60.0);
                vec![each; num_cols]
            };

            let render_row =
                |ui: &mut Ui, cells: &[Vec<Span>], text_color: Color32, bg: Color32| {
                    egui::Frame::NONE
                        .fill(bg)
                        .inner_margin(Margin::symmetric(8, 6))
                        .show(ui, |ui| {
                            ui.set_width(row_w);
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = col_gap;
                                for (cidx, cell) in cells.iter().enumerate() {
                                    let cw = col_widths.get(cidx).copied().unwrap_or(100.0);
                                    ui.vertical(|ui| {
                                        ui.set_width(cw);
                                        ui.set_max_width(cw);
                                        let job =
                                            spans_to_layout_job(cell, theme, 13.0, text_color, cw);
                                        ui.add(egui::Label::new(job).wrap());
                                    });
                                }
                            });
                        });
                };

            let stripe_bg = blend(theme.card, theme.background, 0.48);
            egui::Frame::NONE
                .fill(theme.card)
                .stroke(Stroke::new(1.0_f32, theme.border))
                .corner_radius(egui::CornerRadius::same(theme.corner_radius.round() as u8))
                .inner_margin(Margin::same(4))
                .show(ui, |ui| {
                    ui.set_width(outer_w);
                    ui.set_max_width(outer_w);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    render_row(ui, headers, theme.accent, Color32::TRANSPARENT);
                    ui.separator();
                    for (ridx, row) in rows.iter().enumerate() {
                        let bg = if ridx % 2 == 1 {
                            stripe_bg
                        } else {
                            Color32::TRANSPARENT
                        };
                        render_row(ui, row, theme.foreground, bg);
                    }
                });
            ui.add_space(10.0);
        }
        Block::Divider => {
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(8.0);
        }
    }
}

fn spans_to_layout_job(
    spans: &[Span],
    theme: &AppTheme,
    size: f32,
    base_color: Color32,
    wrap_width: f32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width.max(60.0);

    let regular = TextFormat {
        font_id: FontId::new(size, FontFamily::Proportional),
        color: base_color,
        ..Default::default()
    };
    let bold_color = if theme.is_light {
        Color32::BLACK
    } else {
        Color32::WHITE
    };
    let bold = TextFormat {
        font_id: FontId::new(size + 0.3, FontFamily::Proportional),
        color: bold_color,
        ..Default::default()
    };
    let italic = TextFormat {
        font_id: FontId::new(size, FontFamily::Proportional),
        color: theme.muted,
        italics: true,
        ..Default::default()
    };
    // High-contrast neutral pill background + crisp accent foreground so inline code / keycaps
    // stay legible on both page background and inside Tip/Note/Table cards across all themes.
    let (code_bg, code_fg) = if theme.is_light {
        (
            blend(theme.card, Color32::BLACK, 0.08),
            blend(theme.accent, Color32::BLACK, 0.18),
        )
    } else {
        (
            blend(theme.card, Color32::WHITE, 0.09),
            blend(theme.accent, Color32::WHITE, 0.25),
        )
    };
    let code = TextFormat {
        font_id: FontId::new(size - 0.5, FontFamily::Monospace),
        color: code_fg,
        background: code_bg,
        ..Default::default()
    };

    for span in spans {
        match span {
            Span::Text(t) => job.append(t, 0.0, regular.clone()),
            Span::Bold(t) => job.append(t, 0.0, bold.clone()),
            Span::Italic(t) => job.append(t, 0.0, italic.clone()),
            Span::Code(t) => {
                // Pad inline code slightly so the neutral pill looks crisp
                job.append(&format!(" {t} "), 0.0, code.clone());
            }
        }
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_manual_parses_all_expected_sections_and_tables() {
        let doc = manual_doc();
        assert_eq!(doc.title, "PascoPlot User Manual");
        assert!(
            doc.sections.len() >= 8,
            "expected at least 8 sections, got {}",
            doc.sections.len()
        );
        assert_eq!(doc.sections[0].title, "Getting Started");

        // Search matches across sections
        assert!(doc.sections.iter().any(|s| s.matches_query("csv export")));
        assert!(doc.sections.iter().any(|s| s.matches_query("follow flip")));
        assert!(doc.sections.iter().any(|s| s.matches_query("buffer")));
        assert!(!doc.sections[0].matches_query("zzznonexistenttopiczzz"));

        // Shortcuts section contains a parsed table
        let shortcuts_sec = doc
            .sections
            .iter()
            .find(|s| s.title.contains("Shortcuts"))
            .expect("Shortcuts section missing");
        assert!(
            shortcuts_sec
                .blocks
                .iter()
                .any(|b| matches!(b, Block::Table { rows, .. } if rows.len() >= 10)),
            "expected populated keyboard shortcuts table"
        );
    }

    #[test]
    fn inline_parser_handles_bold_italic_code_and_plain_asterisks() {
        let spans = parse_inline("Press **Record** (`Space`) or *drag* and check **Trigger ***");
        assert!(spans.iter().any(|s| s == &Span::Bold("Record".into())));
        assert!(spans.iter().any(|s| s == &Span::Code("Space".into())));
        assert!(spans.iter().any(|s| s == &Span::Italic("drag".into())));
    }
}
