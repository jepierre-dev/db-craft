use dbcraft_core::ExecutionOutcome;
use egui::{CursorIcon, Margin, Pos2, ScrollArea, Sense, Stroke, Vec2};

use crate::app::DbCraftApp;
use crate::state::BottomTab;
use crate::theme::{self, Icon, Palette};
use crate::views::{
    console_toolbar, count, diagram, history, messages, results, sql_editor, structure,
};

/// Central area: consoles on top, results and tool panels below.
pub fn render_workspace_panel(app: &mut DbCraftApp, root: &mut egui::Ui) {
    let p = app.palette();
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(p.bg_canvas))
        .show(root, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;

            console_tabs(app, ui, &p);
            theme::hairline(ui, p.border);
            if diagram::visible_diagram(app).is_some() {
                diagram::render_diagram_view(app, ui, &p);
                return;
            }
            console_toolbar::render_console_toolbar(app, ui, &p);
            theme::hairline(ui, p.border_subtle);

            let work_height = ui.available_height().max(240.0);
            let editor_height =
                (work_height * app.editor_ratio).clamp(100.0, (work_height - 140.0).max(100.0));
            sql_editor::render_sql_editor(app, ui, &p, editor_height);
            splitter(app, ui, &p, work_height);

            bottom_tabs(app, ui, &p);
            theme::hairline(ui, p.border);

            let padded = egui::Frame::new().inner_margin(Margin::same(10));
            match app.bottom_tab {
                BottomTab::Results => results::render_results_panel(app, ui, &p),
                BottomTab::Structure => {
                    padded.show(ui, |ui| structure::render_structure_panel(app, ui));
                }
                BottomTab::History => {
                    padded.show(ui, |ui| history::render_history_panel(app, ui));
                }
                BottomTab::Messages => {
                    padded.show(ui, |ui| messages::render_messages_panel(app, ui));
                }
            }
        });
}

fn console_tabs(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let env_color = app.active_env_color();
    let mut clicked_idx = None;
    let mut close_idx = None;
    let mut add_tab = false;
    let reveal = std::mem::take(&mut app.reveal_active_tab);
    let in_diagram = app.diagram_in_front();
    let (mut show_diagram, mut close_diagram) = (false, false);

    egui::Frame::new()
        .fill(p.bg_panel)
        .inner_margin(Margin::symmetric(8, 0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let strip_width = (ui.available_width() - 34.0).max(80.0);
                ScrollArea::horizontal()
                    .id_salt("console_tabs_scroll")
                    .max_width(strip_width)
                    .show(ui, |ui| {
                        // Lets a plain mouse wheel move along the strip.
                        ui.style_mut().always_scroll_the_only_direction = true;
                        let closable = app.tabs.len() > 1;
                        for (idx, tab) in app.tabs.iter().enumerate() {
                            let selected = idx == app.active_tab_idx && !in_diagram;
                            let start_x = ui.cursor().left();
                            let (clicked, closed) = theme::underline_tab(
                                ui,
                                &tab.label(),
                                selected,
                                tab.is_running(),
                                closable,
                                p,
                            );
                            if selected {
                                let tab_rect = egui::Rect::from_min_max(
                                    Pos2::new(start_x, ui.max_rect().top()),
                                    Pos2::new(ui.cursor().left(), ui.max_rect().bottom()),
                                );
                                if let Some(color) = env_color {
                                    let x = (tab_rect.left() + 4.0)..=(tab_rect.right() - 6.0);
                                    ui.painter().hline(
                                        x,
                                        tab_rect.top() + 1.0,
                                        Stroke::new(2.0_f32, color),
                                    );
                                }
                                if reveal {
                                    ui.scroll_to_rect(tab_rect, None);
                                }
                            }
                            if clicked {
                                clicked_idx = Some(idx);
                            }
                            if closed {
                                close_idx = Some(idx);
                            }
                        }
                        if let Some(diagram) = &app.diagram {
                            (show_diagram, close_diagram) = theme::underline_tab(
                                ui,
                                &diagram.title(),
                                in_diagram,
                                diagram.reading.is_some(),
                                true,
                                p,
                            );
                        }
                    });
                ui.add_space(2.0);
                add_tab = theme::icon_button(
                    ui,
                    p,
                    Icon::Plus,
                    p.text_secondary,
                    &theme::keys(ui.ctx(), "Nueva consola SQL (Ctrl+T)"),
                    true,
                )
                .clicked();
            });
        });

    if close_diagram {
        app.request_close_diagram(ui.ctx());
    } else if let (true, Some(diagram)) = (show_diagram, &mut app.diagram) {
        diagram.visible = true;
    }
    if let Some(idx) = clicked_idx {
        app.activate_tab(idx);
    }
    if let Some(idx) = close_idx {
        app.request_close_tab(idx);
    }
    if add_tab {
        app.open_new_tab();
    }
}

fn splitter(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette, work_height: f32) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::drag());
    let active = resp.hovered() || resp.dragged();
    if active {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
    }
    if resp.dragged() {
        let delta = resp.drag_delta().y / work_height;
        app.editor_ratio = (app.editor_ratio + delta).clamp(0.15, 0.78);
    }
    if resp.drag_stopped() {
        app.remember("editor_ratio", &app.editor_ratio.to_string());
    }
    let stroke = if active {
        Stroke::new(2.0_f32, p.accent)
    } else {
        Stroke::new(1.0_f32, p.border)
    };
    ui.painter().hline(rect.x_range(), rect.center().y, stroke);
}

fn bottom_tabs(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let compact = ui.available_width() < 430.0;
    let with_count = |label: &str, count: usize| match (compact, count) {
        (true, _) | (_, 0) => label.to_string(),
        (false, count) => format!("{label} ({count})"),
    };
    let tabs = [
        (BottomTab::Results, "Resultados".to_string()),
        (BottomTab::Structure, "Estructura".to_string()),
        (
            BottomTab::History,
            with_count("Historial", app.history.len()),
        ),
        (
            BottomTab::Messages,
            with_count("Mensajes", app.messages.entries().len()),
        ),
    ];
    egui::Frame::new()
        .fill(p.bg_panel)
        .inner_margin(Margin::symmetric(8, 0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (tab, label) in &tabs {
                    let selected = app.bottom_tab == *tab;
                    if theme::underline_tab(ui, label, selected, false, false, p).0 {
                        app.bottom_tab = *tab;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let width = ui.available_width();
                    if let (Some(summary), true) = (result_summary(app), width > 60.0) {
                        let font = egui::FontId::proportional(12.0);
                        theme::elided_label(ui, &summary, font, p.text_secondary, width);
                    }
                });
            });
        });
}

fn result_summary(app: &DbCraftApp) -> Option<String> {
    let tab = app.active_tab()?;
    if tab.is_running() || tab.last_error.is_some() {
        return None;
    }
    Some(match tab.last_result.as_ref()? {
        ExecutionOutcome::Rows(rs) => format!(
            "{}{} · {} · {} ms",
            count(rs.rows.len(), "fila"),
            if rs.truncated { " (hay más)" } else { "" },
            count(rs.columns.len(), "columna"),
            rs.elapsed_ms
        ),
        ExecutionOutcome::Affected {
            rows_affected,
            elapsed_ms,
        } => format!("Filas afectadas: {rows_affected} · {elapsed_ms} ms"),
    })
}
