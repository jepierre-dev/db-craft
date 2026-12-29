mod connections;
mod tree;

use dbcraft_core::{ConnectionConfig, EngineKind, ObjectPath};
use egui::{CornerRadius, Margin, RichText, Stroke, TextEdit};
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::state::DiagramView;
use crate::theme::{self, exact_text, icons, Icon, Palette};

enum ExplorerAction {
    Connect(ConnectionConfig),
    CancelConnecting,
    Disconnect,
    NewConnection(EngineKind),
    EditConnection(ConnectionConfig),
    DuplicateConnection(ConnectionConfig),
    MoveToGroup(Uuid, Option<String>),
    DeleteConnection(Uuid),
    NewConsole,
    RefreshSchema,
    LoadChildren(ObjectPath),
    OpenTable(ObjectPath),
    CountRows(ObjectPath),
    InspectTable(ObjectPath),
    ShowDiagram(DiagramView),
    InsertText(String),
}

pub fn render_explorer_panel(app: &mut DbCraftApp, root: &mut egui::Ui) {
    let p = app.palette();
    let mut actions = Vec::new();
    // On a small window the explorer must leave room for the console.
    let max_width = (root.content_rect().width() * 0.45).clamp(205.0, 520.0);

    egui::Panel::left("explorer_panel")
        .resizable(true)
        .default_size(270.0)
        .size_range(205.0..=max_width)
        .frame(
            egui::Frame::new()
                .fill(p.bg_panel)
                .inner_margin(Margin::same(8)),
        )
        .show(root, |ui| {
            header(app, ui, &p, &mut actions);
            ui.add_space(8.0);
            connections::render_connections(app, ui, &p, &mut actions);
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);
            filter_box(app, ui, &p);
            ui.add_space(6.0);
            tree::render_tree(app, ui, &p, &mut actions);
        });

    for action in actions {
        match action {
            ExplorerAction::Connect(cfg) => app.connect_to_saved(cfg),
            ExplorerAction::CancelConnecting => app.cancel_connecting(),
            ExplorerAction::Disconnect => app.request_disconnect(),
            ExplorerAction::NewConnection(engine) => app.conn_form.open_new(engine),
            ExplorerAction::EditConnection(cfg) => app.edit_connection(&cfg),
            ExplorerAction::DuplicateConnection(cfg) => app.duplicate_connection(&cfg),
            ExplorerAction::MoveToGroup(id, group) => app.move_connection_to_group(id, group),
            ExplorerAction::DeleteConnection(id) => app.request_delete_connection(id),
            ExplorerAction::NewConsole => app.open_new_tab(),
            ExplorerAction::RefreshSchema => app.refresh_schema(),
            ExplorerAction::LoadChildren(path) => app.load_children(path),
            ExplorerAction::OpenTable(path) => app.open_table_preview(path),
            ExplorerAction::CountRows(path) => app.count_table_rows(path),
            ExplorerAction::InspectTable(path) => app.inspect_table(path),
            ExplorerAction::ShowDiagram(view) => app.request_diagram(root.ctx(), Some(view)),
            ExplorerAction::InsertText(text) => app.insert_text_into_editor(&text),
        }
    }
}

fn header(app: &DbCraftApp, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<ExplorerAction>) {
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ICON_BUTTON_SIZE);
        ui.label(
            RichText::new("Explorador")
                .color(p.text_primary)
                .size(13.0)
                .strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let connected = app.active_connection.is_some();
            if theme::icon_button(
                ui,
                p,
                Icon::Refresh,
                p.text_secondary,
                "Refrescar esquema (F5)",
                connected,
            )
            .clicked()
            {
                actions.push(ExplorerAction::RefreshSchema);
            }
            if theme::icon_button(ui, p, Icon::Plus, p.text_secondary, "Nueva conexión", true)
                .clicked()
            {
                actions.push(ExplorerAction::NewConnection(EngineKind::Postgres));
            }
            diagram_button(ui, p, connected, actions);
        });
    });
}

/// With its name while it fits, because an icon alone does not say what a diagram is.
fn diagram_button(
    ui: &mut egui::Ui,
    p: &Palette,
    connected: bool,
    actions: &mut Vec<ExplorerAction>,
) {
    let tip = if connected {
        "Ver diagrama de la base de datos"
    } else {
        "Ver diagrama de la base de datos: conéctate antes a una"
    };
    let button = if ui.available_width() > 92.0 {
        let icon = Some((Icon::Diagram, p.accent_fg));
        theme::ghost_button(ui, p, "Diagrama", icon, connected).on_hover_text(tip)
    } else {
        theme::icon_button(ui, p, Icon::Diagram, p.accent_fg, tip, connected)
    };
    if button.clicked() {
        actions.push(ExplorerAction::ShowDiagram(DiagramView::All));
    }
}

fn filter_box(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    if app.active_connection.is_none() {
        return;
    }
    egui::Frame::new()
        .fill(p.bg_input)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(7, 0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.set_height(theme::ICON_BUTTON_SIZE);
                icons::draw_inline_icon(ui, 13.0, Icon::Search, p.text_muted);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let tip = "Quitar el filtro";
                    let icon = Icon::Close;
                    if !app.explorer_filter.is_empty()
                        && theme::icon_button(ui, p, icon, p.text_secondary, tip, true).clicked()
                    {
                        app.explorer_filter.clear();
                    }
                    let input = ui.add(
                        TextEdit::singleline(&mut app.explorer_filter)
                            .layouter(&mut exact_text::line())
                            // Fixed: the button that appears before it would shift an automatic id
                            // and take the focus after the first letter.
                            .id(egui::Id::unique("explorer_filter"))
                            .frame(theme::bare_field())
                            .hint_text(theme::placeholder("Filtrar tablas y columnas...", p))
                            .desired_width(f32::INFINITY),
                    );
                    if input.changed() {
                        app.load_for_filter();
                    }
                });
            });
        });
}
