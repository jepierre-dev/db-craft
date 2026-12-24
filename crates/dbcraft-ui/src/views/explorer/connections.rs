use std::collections::BTreeMap;

use dbcraft_core::ConnectionConfig;
use egui::collapsing_header::CollapsingState;
use egui::{Align, CornerRadius, FontId, Layout, Rect, RichText, Sense, Stroke, UiBuilder, Vec2};

use super::ExplorerAction;
use crate::app::DbCraftApp;
use crate::state::DiagramView;
use crate::theme::{self, Palette};
use crate::views::{engine_tag, LOST_HINT};

const NO_GROUP: &str = "Sin grupo";
const GROUPS: [&str; 4] = ["Producción", "Staging", "Desarrollo", "Local"];

/// Saved connections arranged in folders, known environments first.
pub fn render_connections(
    app: &DbCraftApp,
    ui: &mut egui::Ui,
    p: &Palette,
    actions: &mut Vec<ExplorerAction>,
) {
    let mut groups: BTreeMap<(usize, &str), Vec<&ConnectionConfig>> = BTreeMap::new();
    for cfg in &app.saved_connections {
        let name = cfg
            .group
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(NO_GROUP);
        let order = match GROUPS.iter().position(|g| *g == name) {
            Some(idx) => idx,
            None if name == NO_GROUP => GROUPS.len() + 1,
            None => GROUPS.len(),
        };
        groups.entry((order, name)).or_default().push(cfg);
    }

    // Many saved connections must not push the schema tree off the screen.
    egui::ScrollArea::vertical()
        .id_salt("explorer_connections_scroll")
        .auto_shrink([false, true])
        .max_height(ui.available_height() * 0.45)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for ((_, name), connections) in groups {
                let id = ui.make_persistent_id(format!("conn_group_{name}"));
                CollapsingState::load_with_default_open(ui.ctx(), id, true)
                    .show_header(ui, |ui| {
                        let title = format!("{name} ({})", connections.len());
                        ui.label(RichText::new(title).color(p.text_secondary).size(12.0));
                    })
                    .body_unindented(|ui| {
                        for cfg in connections {
                            connection_row(app, ui, p, cfg, actions);
                        }
                    });
            }
        });
}

fn connection_row(
    app: &DbCraftApp,
    ui: &mut egui::Ui,
    p: &Palette,
    cfg: &ConnectionConfig,
    actions: &mut Vec<ExplorerAction>,
) {
    let is_active = app.is_active(cfg.id);
    let is_connecting = app.connecting.as_ref().is_some_and(|c| c.id == cfg.id);
    let waits_for_vault = app.waits_for_vault(cfg.id);
    let can_connect = !is_active && app.connecting.is_none() && !app.is_unusable(cfg.id);

    let size = Vec2::new(ui.available_width(), 27.0);
    let name = cfg.id.to_string();
    let (rect, resp) =
        theme::with_name(ui, &name, |ui| ui.allocate_exact_size(size, Sense::click()));
    let hovered = ui.rect_contains_pointer(rect);
    if is_active {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(5), p.bg_selected);
    } else if hovered || resp.context_menu_opened() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(5), p.bg_hover);
    }
    if let Some(color) = Palette::env_tag_color(cfg.color_tag.as_deref()) {
        let bar =
            Rect::from_center_size(rect.left_center() + Vec2::new(4.0, 0.0), [3.0, 14.0].into());
        ui.painter().rect_filled(bar, CornerRadius::same(2), color);
    }

    let content = rect.shrink2(Vec2::new(12.0, 2.0));
    let builder = UiBuilder::new()
        .max_rect(content)
        .layout(Layout::left_to_right(Align::Center));
    ui.allocate_new_ui(builder, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (tag, fg, bg) = engine_tag(cfg.engine, p);
        theme::compact_tag(ui, tag, fg, bg);

        let status = if is_active {
            70.0
        } else if is_connecting || waits_for_vault || (hovered && can_connect) {
            72.0
        } else {
            0.0
        };
        let font = FontId::proportional(13.0);
        let width = ui.available_width() - status;
        theme::elided_label(ui, &cfg.name, font, p.text_primary, width);

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if is_active {
                if app.active_connection.as_ref().is_some_and(|c| c.lost) {
                    ui.scope(|ui| theme::compact_tag(ui, "PERDIDA", p.warning, p.warning_bg))
                        .response
                        .on_hover_text(LOST_HINT);
                } else {
                    theme::compact_tag(ui, "ACTIVA", p.success, p.success_bg);
                }
            } else if is_connecting {
                ui.spinner();
            } else if waits_for_vault {
                ui.spinner()
                    .on_hover_text("Esperando al llavero del sistema");
            } else if hovered && can_connect {
                let button =
                    egui::Button::new(RichText::new("Conectar").color(p.accent_fg).small())
                        .fill(p.bg_elevated)
                        .stroke(Stroke::new(1.0_f32, p.border));
                if ui.add(button).clicked() {
                    actions.push(ExplorerAction::Connect(cfg.clone()));
                }
            }
        });
    });

    theme::as_button(ui, p, &resp, can_connect, &cfg.name);
    if resp.clicked() && can_connect {
        actions.push(ExplorerAction::Connect(cfg.clone()));
    }
    resp.context_menu(|ui| context_menu(app, ui, p, cfg, is_active, actions));
}

fn context_menu(
    app: &DbCraftApp,
    ui: &mut egui::Ui,
    p: &Palette,
    cfg: &ConnectionConfig,
    is_active: bool,
    actions: &mut Vec<ExplorerAction>,
) {
    let mut item = |ui: &mut egui::Ui, label: RichText, enabled: bool, action: ExplorerAction| {
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            actions.push(action);
            ui.close_menu();
        }
    };
    if is_active {
        item(ui, "Desconectar".into(), true, ExplorerAction::Disconnect);
        item(
            ui,
            "Nueva consola SQL".into(),
            true,
            ExplorerAction::NewConsole,
        );
        let action = ExplorerAction::ShowDiagram(DiagramView::All);
        item(ui, "Ver diagrama".into(), true, action);
    } else if app.connecting.as_ref().is_some_and(|c| c.id == cfg.id) {
        let action = ExplorerAction::CancelConnecting;
        item(ui, "Cancelar la conexión".into(), true, action);
    } else {
        let can_connect = app.connecting.is_none() && !app.is_unusable(cfg.id);
        let action = ExplorerAction::Connect(cfg.clone());
        item(ui, "Conectar".into(), can_connect, action);
    }
    ui.separator();
    let action = ExplorerAction::EditConnection(cfg.clone());
    item(ui, "Editar...".into(), true, action);
    let action = ExplorerAction::DuplicateConnection(cfg.clone());
    item(ui, "Duplicar...".into(), true, action);
    ui.menu_button("Mover a grupo", |ui| {
        for group in GROUPS {
            let action = ExplorerAction::MoveToGroup(cfg.id, Some(group.to_string()));
            item(ui, group.into(), true, action);
        }
        item(
            ui,
            NO_GROUP.into(),
            true,
            ExplorerAction::MoveToGroup(cfg.id, None),
        );
    });
    ui.separator();
    let label = RichText::new("Eliminar conexión...").color(p.danger);
    item(ui, label, true, ExplorerAction::DeleteConnection(cfg.id));
}
