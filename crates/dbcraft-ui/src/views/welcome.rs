use dbcraft_core::{ConnectionConfig, EngineKind, ObjectKind, ObjectPath};
use egui::{Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, TextStyle, Vec2};

use crate::app::DbCraftApp;
use crate::state::DiagramView;
use crate::theme::{self, icons, Icon, Palette};

const MAX_TABLE_SHORTCUTS: usize = 6;

pub(crate) const SHORTCUTS: [(&str, &str); 6] = [
    ("Ctrl+Enter", "Ejecutar"),
    ("Ctrl+Espacio", "Sugerencias"),
    ("Ctrl+K", "Buscar"),
    ("Ctrl+T", "Nueva consola"),
    ("Ctrl+B", "Explorador"),
    ("F5", "Refrescar"),
];

enum Action {
    New(EngineKind),
    Connect(Box<ConnectionConfig>),
    OpenTable(ObjectPath),
    ShowDiagram,
}

/// What to do next while there are no results: connect, or start exploring what is connected.
pub fn render_welcome(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let mut action = None;
    egui::ScrollArea::vertical()
        .id_salt("welcome_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // In a narrow window the toolbar of the console makes the panel wider than what is seen.
            let seen = ui.clip_rect().right() - ui.max_rect().left();
            ui.set_max_width(seen.min(ui.available_width()));
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.add_space(22.0);
            ui.vertical_centered(|ui| {
                theme::paint_brand_logo(ui, 48.0);
                ui.add_space(6.0);
                if app.active_connection.is_some() {
                    connected(app, ui, p, &mut action);
                } else {
                    disconnected(app, ui, p, &mut action);
                }
                ui.add_space(18.0);
                shortcuts(ui, p);
            });
        });

    match action {
        Some(Action::New(engine)) => app.conn_form.open_new(engine),
        Some(Action::Connect(cfg)) => app.connect_to_saved(*cfg),
        Some(Action::OpenTable(path)) => app.open_table_preview(path),
        Some(Action::ShowDiagram) => app.request_diagram(ui.ctx(), Some(DiagramView::All)),
        None => {}
    }
}

/// All of them, in as many rows as they need.
fn shortcuts(ui: &mut egui::Ui, p: &Palette) {
    let shortcuts = SHORTCUTS.map(|(key, label)| (theme::keys(ui.ctx(), key), label));
    let widths = shortcuts
        .each_ref()
        .map(|(key, label)| shortcut_width(ui, key, label));
    let available = ui.available_width();
    let mut start = 0;
    while start < shortcuts.len() {
        let mut left = available;
        let fits = |width: &&f32| {
            left -= **width;
            left >= 0.0
        };
        let count = widths[start..].iter().take_while(fits).count().max(1);
        let row = &shortcuts[start..start + count];
        centered_row(ui, &format!("welcome_shortcuts_{start}"), |ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            for (key, label) in row {
                theme::compact_tag(ui, key, p.text_secondary, p.bg_elevated);
                ui.label(RichText::new(*label).color(p.text_muted).small());
                ui.add_space(8.0);
            }
        });
        start += count;
    }
}

fn shortcut_width(ui: &egui::Ui, key: &str, label: &str) -> f32 {
    // The margins of the tag, the gaps around both texts and the space after them.
    const AROUND: f32 = 10.0 + 3.0 * 5.0 + 8.0;
    let width = |text: &str, font: FontId| {
        let galley = ui
            .painter()
            .layout_no_wrap(text.to_string(), font, Color32::PLACEHOLDER);
        galley.size().x
    };
    let small = TextStyle::Small.resolve(ui.style());
    width(key, FontId::monospace(10.5)) + width(label, small) + AROUND
}

fn heading(ui: &mut egui::Ui, p: &Palette, title: &str, subtitle: &str) {
    ui.label(
        RichText::new(title)
            .color(p.text_primary)
            .size(16.0)
            .strong(),
    );
    ui.label(RichText::new(subtitle).color(p.text_secondary).small());
    ui.add_space(12.0);
}

fn connected(app: &DbCraftApp, ui: &mut egui::Ui, p: &Palette, action: &mut Option<Action>) {
    let name = app
        .active_connection
        .as_ref()
        .map_or("", |c| c.config.name.as_str());
    heading(
        ui,
        p,
        &format!("Conectado a {name}"),
        &theme::keys(
            ui.ctx(),
            "Escribe SQL y pulsa Ctrl+Enter, abre una tabla o mira el diagrama",
        ),
    );

    let mut tables: Vec<&ObjectPath> = app
        .children_cache
        .values()
        .flatten()
        .filter(|n| n.path.kind == ObjectKind::Table)
        .map(|n| &n.path)
        .collect();
    tables.sort_by_key(|path| path.name());
    if tables.is_empty() {
        return;
    }
    let fitting = MAX_TABLE_SHORTCUTS.min((ui.available_width() / 120.0) as usize);
    centered_row(ui, "welcome_tables", |ui| {
        let icon = Some((Icon::Diagram, p.accent_fg));
        if theme::ghost_button(ui, p, "Diagrama", icon, true)
            .on_hover_text("Ver diagrama de la base de datos")
            .clicked()
        {
            *action = Some(Action::ShowDiagram);
        }
        for path in tables.into_iter().take(fitting.saturating_sub(1)) {
            let icon = Some((Icon::Table, p.pg_fg));
            let name = path.name();
            if theme::ghost_button(ui, p, name, icon, true).clicked() {
                *action = Some(Action::OpenTable(path.clone()));
            }
        }
    });
}

fn disconnected(app: &DbCraftApp, ui: &mut egui::Ui, p: &Palette, action: &mut Option<Action>) {
    heading(
        ui,
        p,
        "Bienvenido a DB Craft",
        "Elige una conexión en el explorador o crea una nueva",
    );
    let demo = app.saved_connections.iter().find(|c| c.is_in_memory());

    let size = Vec2::new(620.0_f32.min(ui.available_width() - 24.0), 74.0);
    ui.allocate_ui(size, |ui| {
        ui.columns(3, |cols| {
            if card(
                &mut cols[0],
                p,
                (Icon::Database, p.pg_fg),
                "PostgreSQL",
                "Conectar a un servidor",
            ) {
                *action = Some(Action::New(EngineKind::Postgres));
            }
            if card(
                &mut cols[1],
                p,
                (Icon::Schema, p.sqlite_fg),
                "SQLite",
                "Abrir o crear un archivo local",
            ) {
                *action = Some(Action::New(EngineKind::Sqlite));
            }
            if card(
                &mut cols[2],
                p,
                (Icon::Play, p.success),
                "Base de pruebas",
                "En memoria, no guarda nada",
            ) {
                let demo = demo
                    .cloned()
                    .unwrap_or_else(|| ConnectionConfig::sqlite_memory("SQLite Demo (:memory:)"));
                *action = Some(Action::Connect(Box::new(demo)));
            }
        });
    });
}

fn card(
    ui: &mut egui::Ui,
    p: &Palette,
    icon: (Icon, Color32),
    title: &str,
    subtitle: &str,
) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 74.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let (fill, border) = if resp.hovered() {
            (p.bg_elevated, p.accent)
        } else {
            (p.bg_panel, p.border)
        };
        ui.painter().rect(
            rect,
            CornerRadius::same(8),
            fill,
            Stroke::new(1.0_f32, border),
            egui::StrokeKind::Inside,
        );
        let icon_center = Pos2::new(rect.left() + 22.0, rect.top() + 26.0);
        let icon_rect = Rect::from_center_size(icon_center, Vec2::splat(16.0));
        icons::paint_icon(ui.painter(), icon_rect, icon.0, icon.1);

        let width = rect.width() - 28.0;
        let title = theme::elided(
            ui,
            title,
            FontId::proportional(13.0),
            p.text_primary,
            width - 24.0,
        );
        let title_pos = Pos2::new(rect.left() + 38.0, icon_center.y - title.size().y * 0.5);
        ui.painter().galley(title_pos, title, p.text_primary);
        let font = FontId::proportional(11.5);
        let subtitle = theme::elided(ui, subtitle, font, p.text_secondary, width);
        let subtitle_pos = Pos2::new(rect.left() + 14.0, rect.top() + 44.0);
        ui.painter()
            .galley(subtitle_pos, subtitle, p.text_secondary);
    }
    theme::as_button(ui, p, &resp, true, title);
    resp.clicked()
}

/// Centers a row whose width is only known after laying it out, using the previous frame's.
fn centered_row(ui: &mut egui::Ui, id: &str, content: impl FnOnce(&mut egui::Ui)) {
    let id = egui::Id::unique(id);
    let known: Option<f32> = ui.data(|d| d.get_temp(id));
    let available = ui.available_width();
    ui.horizontal(|ui| {
        if let Some(width) = known {
            ui.add_space(((available - width) * 0.5).max(0.0));
        } else {
            ui.set_invisible();
            ui.ctx().request_repaint();
        }
        let width = ui.scope(content).response.rect.width();
        ui.data_mut(|d| d.insert_temp(id, width));
    });
}
