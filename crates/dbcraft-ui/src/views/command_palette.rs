use dbcraft_core::{ConnectionConfig, EngineKind, ObjectKind, ObjectPath};
use egui::{Color32, CornerRadius, FontId, Key, Modifiers, Pos2, RichText, Sense, TextEdit, Vec2};

use crate::app::DbCraftApp;
use crate::state::{BottomTab, DiagramView};
use crate::theme::{self, exact_text, icons, Icon, Palette};
use crate::views::engine_tag;

const MAX_TABLES: usize = 30;

#[derive(Clone)]
enum PaletteAction {
    Connect(Box<ConnectionConfig>),
    OpenTable(ObjectPath),
    NewConnection,
    NewTab,
    Explain,
    Refresh,
    History,
    Diagram(DiagramView),
    SampleDiagram,
    ToggleTheme,
    Updates,
    About,
    Support,
}

struct Entry {
    section: &'static str,
    tag: (&'static str, Color32, Color32),
    title: String,
    hint: &'static str,
    action: PaletteAction,
}

/// JetBrains-style "Search Everywhere" floating command palette (`Ctrl+K`).
pub fn render_command_palette(app: &mut DbCraftApp, ctx: &egui::Context) {
    if !app.command_palette_open {
        return;
    }
    let p = app.palette();
    let mut close = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    let mut chosen = None;

    // Taken before the text field, which would use them to move its own cursor.
    let (up, down, enter) = ctx.input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
            i.consume_key(Modifiers::NONE, Key::Enter),
        )
    });

    let modal = egui::Modal::new(egui::Id::unique("command_palette"))
        .area(
            egui::Modal::default_area(egui::Id::unique("command_palette"))
                .anchor(egui::Align2::CENTER_TOP, [0.0, 72.0]),
        )
        .frame(theme::modal_frame(&p, app.theme_mode))
        .show(ctx, |ui| {
            ui.set_width(540.0);
            ui.horizontal(|ui| {
                icons::draw_inline_icon(ui, 15.0, Icon::Search, p.accent_fg);
                let hint = "Buscar conexiones, tablas, vistas o acciones...";
                let input = ui.add(
                    TextEdit::singleline(&mut app.command_palette_query)
                        .layouter(&mut exact_text::line())
                        .frame(theme::bare_field())
                        .hint_text(theme::placeholder(hint, &p))
                        .desired_width(ui.available_width()),
                );
                input.request_focus();
                if input.changed() {
                    app.command_palette_selected = 0;
                }
            });
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);

            let entries = matching_entries(app, &p);
            if entries.is_empty() {
                let text = if app.active_connection.is_some() {
                    "Nada coincide con la búsqueda."
                } else {
                    "Nada coincide. Conéctate a una base de datos para buscar también sus tablas."
                };
                ui.label(RichText::new(text).color(p.text_muted));
                return;
            }

            let last = entries.len() - 1;
            let mut selected = app.command_palette_selected.min(last);
            if down {
                selected = if selected == last { 0 } else { selected + 1 };
            }
            if up {
                selected = if selected == 0 { last } else { selected - 1 };
            }
            app.command_palette_selected = selected;
            if enter {
                chosen = Some(entries[selected].action.clone());
            }

            egui::ScrollArea::vertical()
                .id_salt("command_palette_scroll")
                .max_height(340.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    let mut section = "";
                    for (idx, entry) in entries.iter().enumerate() {
                        if entry.section != section {
                            section = entry.section;
                            ui.add_space(6.0);
                            ui.label(RichText::new(section).color(p.text_muted).size(11.0));
                        }
                        let resp = palette_row(ui, &p, entry, idx == selected);
                        if idx == selected && (up || down) {
                            resp.scroll_to_me(None);
                        }
                        if resp.clicked() {
                            chosen = Some(entry.action.clone());
                        }
                    }
                });
            ui.add_space(6.0);
            ui.label(
                RichText::new("Flechas para moverte · Enter para abrir · Esc para cerrar")
                    .color(p.text_muted)
                    .size(11.0),
            );
        });

    close |= modal.backdrop_response.clicked();
    if close || chosen.is_some() {
        app.command_palette_open = false;
    }
    match chosen {
        Some(PaletteAction::Connect(cfg)) => app.connect_to_saved(*cfg),
        Some(PaletteAction::OpenTable(path)) => app.open_table_preview(path),
        Some(PaletteAction::NewConnection) => app.conn_form.open_new(EngineKind::Postgres),
        Some(PaletteAction::NewTab) => app.open_new_tab(),
        Some(PaletteAction::Explain) => app.explain_active_tab(),
        Some(PaletteAction::Refresh) => app.refresh_schema(),
        Some(PaletteAction::History) => {
            app.bottom_tab = BottomTab::History;
            app.show_consoles();
        }
        Some(PaletteAction::Diagram(view)) => app.request_diagram(ctx, Some(view)),
        Some(PaletteAction::SampleDiagram) => app.request_diagram(ctx, None),
        Some(PaletteAction::ToggleTheme) => app.toggle_theme(ctx),
        Some(PaletteAction::Updates) => app.open_updates(),
        Some(PaletteAction::About) => app.open_about(),
        Some(PaletteAction::Support) => app.open_support(),
        None => {}
    }
}

fn matching_entries(app: &DbCraftApp, p: &Palette) -> Vec<Entry> {
    let query = app.command_palette_query.trim().to_lowercase();
    let matches = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);
    let mut entries = Vec::new();

    let mut tables: Vec<(String, &ObjectPath)> = app
        .root_nodes
        .iter()
        .chain(app.children_cache.values().flatten())
        .filter(|n| {
            matches!(
                n.path.kind,
                ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView
            )
        })
        .map(|n| (n.path.segments.join("."), &n.path))
        .filter(|(name, _)| matches(name))
        .collect();
    // Names that start with the query first: typing "cli" should offer "clientes".
    tables.sort_by_key(|(name, path)| {
        (
            !path.name().to_lowercase().starts_with(&query),
            name.clone(),
        )
    });
    let tables = tables.into_iter().take(MAX_TABLES).map(|(name, path)| {
        let is_table = path.kind == ObjectKind::Table;
        Entry {
            section: "Tablas y vistas",
            tag: if is_table {
                ("TABLA", p.pg_fg, p.pg_bg)
            } else {
                ("VISTA", p.sqlite_fg, p.sqlite_bg)
            },
            title: name,
            hint: "Ver datos",
            action: PaletteAction::OpenTable(path.clone()),
        }
    });

    let connections = app
        .saved_connections
        .iter()
        .filter(|c| matches(&c.name) && !app.is_active(c.id))
        .map(|c| Entry {
            section: "Conexiones",
            tag: engine_tag(c.engine, p),
            title: c.name.clone(),
            hint: "Conectar",
            action: PaletteAction::Connect(Box::new(c.clone())),
        });

    let command = ("CMD", p.accent_fg, p.accent_bg);
    let connected = app.active_connection.is_some();
    let actions = [
        ("Nueva consola SQL", "Ctrl+T", PaletteAction::NewTab, true),
        ("Nueva conexión", "", PaletteAction::NewConnection, true),
        (
            "Ver plan de ejecución (EXPLAIN)",
            "",
            PaletteAction::Explain,
            connected,
        ),
        ("Refrescar esquema", "F5", PaletteAction::Refresh, connected),
        (
            "Ver diagrama de la base de datos",
            "",
            PaletteAction::Diagram(DiagramView::All),
            connected,
        ),
        ("Ver historial", "", PaletteAction::History, true),
        (
            "Abrir diagrama de ejemplo",
            "",
            PaletteAction::SampleDiagram,
            true,
        ),
        (
            "Cambiar entre tema claro y oscuro",
            "",
            PaletteAction::ToggleTheme,
            true,
        ),
        ("Buscar actualizaciones", "", PaletteAction::Updates, true),
        ("Acerca de DB Craft", "", PaletteAction::About, true),
        ("Apoyar el proyecto", "", PaletteAction::Support, true),
    ]
    .into_iter()
    .filter(|(title, _, _, available)| *available && matches(title))
    .map(|(title, hint, action, _)| Entry {
        section: "Acciones",
        tag: command,
        title: title.to_string(),
        hint,
        action,
    });

    // Only when searching: with nothing typed they would bury the other actions.
    let roots = app.root_nodes.iter().filter(|_| !query.is_empty());
    let schemas = roots.filter(|n| n.path.kind == ObjectKind::Schema);
    let diagrams = schemas.filter_map(|n| {
        let title = format!("Ver diagrama de {}", n.label);
        matches(&title).then(|| Entry {
            section: "Acciones",
            tag: command,
            title,
            hint: "Esquema",
            action: PaletteAction::Diagram(DiagramView::Schema(n.label.clone())),
        })
    });

    // Connected, the user is most likely after a table, and a reflex Enter must not switch to
    // another database.
    if !connected {
        entries.extend(connections);
        entries.extend(tables);
    } else {
        entries.extend(tables);
        entries.extend(connections);
    }
    entries.extend(actions);
    entries.extend(diagrams);
    entries
}

fn palette_row(ui: &mut egui::Ui, p: &Palette, entry: &Entry, selected: bool) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = match (selected, resp.hovered()) {
            (true, _) => p.bg_selected,
            (false, true) => p.bg_hover,
            _ => Color32::TRANSPARENT,
        };
        ui.painter().rect_filled(rect, CornerRadius::same(5), fill);

        let (tag, fg, bg) = entry.tag;
        let tag = theme::elided(ui, tag, FontId::monospace(10.5), fg, 60.0);
        let tag_rect = egui::Rect::from_center_size(
            Pos2::new(rect.left() + 32.0, rect.center().y),
            Vec2::new(48.0, 16.0),
        );
        ui.painter()
            .rect_filled(tag_rect, CornerRadius::same(4), bg);
        ui.painter()
            .galley(tag_rect.center() - tag.size() * 0.5, tag, fg);

        let hint = theme::elided(
            ui,
            &theme::keys(ui.ctx(), entry.hint),
            FontId::proportional(11.5),
            p.text_secondary,
            120.0,
        );
        let hint_pos = Pos2::new(
            rect.right() - 10.0 - hint.size().x,
            rect.center().y - hint.size().y * 0.5,
        );
        let title_left = rect.left() + 66.0;
        let title = theme::elided(
            ui,
            &entry.title,
            FontId::proportional(13.0),
            p.text_primary,
            hint_pos.x - title_left - 10.0,
        );
        let title_pos = Pos2::new(title_left, rect.center().y - title.size().y * 0.5);
        ui.painter().galley(title_pos, title, p.text_primary);
        ui.painter().galley(hint_pos, hint, p.text_secondary);
    }
    theme::as_button(ui, p, &resp, true, &entry.title);
    resp
}
