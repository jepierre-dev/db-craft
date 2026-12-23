use dbcraft_core::{ConnectionConfig, EngineKind, ObjectKind, ObjectPath};
use egui::{CornerRadius, Margin, RichText, Stroke, TextEdit};

use crate::app::DbCraftApp;
use crate::theme::{self, icons, Icon, Palette};

struct QuickAction {
    name: &'static str,
    desc: &'static str,
    build: fn() -> PaletteAction,
}

enum PaletteAction {
    Connect(ConnectionConfig),
    OpenTable(ObjectPath),
    NewConnection,
    NewTab,
    Explain,
    ToggleTheme,
}

/// JetBrains-style "Search Everywhere" floating command palette (`Ctrl+K`).
pub fn render_command_palette(app: &mut DbCraftApp, ctx: &egui::Context) {
    if !app.command_palette_open {
        return;
    }

    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.command_palette_open = false;
        return;
    }

    let p = app.palette();
    let mut chosen: Option<PaletteAction> = None;
    let mut should_close = false;

    egui::Window::new("search_everywhere")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .default_width(540.0)
        .min_width(540.0)
        .max_width(540.0)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 72.0])
        .frame(theme::modal_frame(&p, app.theme_mode))
        .show(ctx, |ui| {
            // Search input header
            ui.horizontal(|ui| {
                icons::draw_inline_icon(ui, 15.0, Icon::Search, p.accent);
                let input = ui.add(
                    TextEdit::singleline(&mut app.command_palette_query)
                        .frame(false)
                        .hint_text("Buscar conexiones, tablas, vistas o acciones...")
                        .desired_width(ui.available_width() - 48.0),
                );
                input.request_focus();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("ESC").color(p.text_muted).size(10.0))
                                .fill(p.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, p.border_subtle))
                                .corner_radius(CornerRadius::same(4)),
                        )
                        .clicked()
                    {
                        should_close = true;
                    }
                });
            });

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            let query = app.command_palette_query.trim().to_ascii_lowercase();
            let mut total_matches = 0usize;

            egui::ScrollArea::vertical()
                .id_salt("command_palette_scroll")
                .max_height(340.0)
                .show(ui, |ui| {
                    // 1. Saved connections
                    let matching_conns: Vec<ConnectionConfig> = app
                        .saved_connections
                        .iter()
                        .filter(|c| {
                            query.is_empty() || c.name.to_ascii_lowercase().contains(&query)
                        })
                        .cloned()
                        .collect();

                    if !matching_conns.is_empty() {
                        section_header(ui, "CONEXIONES", &p);
                        for cfg in matching_conns {
                            total_matches += 1;
                            let (badge, fg, bg) = match cfg.engine {
                                EngineKind::Postgres => ("PG", p.pg_fg, p.pg_bg),
                                EngineKind::Sqlite => ("SQLite", p.sqlite_fg, p.sqlite_bg),
                            };
                            if palette_row(ui, badge, fg, bg, &cfg.name, "Conectar", &p) {
                                chosen = Some(PaletteAction::Connect(cfg));
                            }
                        }
                        ui.add_space(6.0);
                    }

                    // 2. Loaded tables & views from explorer cache
                    let mut tables: Vec<(ObjectPath, String)> = Vec::new();
                    for node in app
                        .root_nodes
                        .iter()
                        .chain(app.children_cache.values().flatten())
                    {
                        if matches!(
                            node.path.kind,
                            ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView
                        ) {
                            let full = node.path.segments.join(".");
                            if query.is_empty()
                                || node.label.to_ascii_lowercase().contains(&query)
                                || full.to_ascii_lowercase().contains(&query)
                            {
                                tables.push((node.path.clone(), full));
                            }
                        }
                    }
                    tables.sort_by(|a, b| a.1.cmp(&b.1));
                    tables.dedup_by(|a, b| a.0 == b.0);

                    if !tables.is_empty() {
                        section_header(ui, "TABLAS Y VISTAS", &p);
                        for (path, display) in tables.into_iter().take(20) {
                            total_matches += 1;
                            let (tag, fg, bg) = if path.kind == ObjectKind::Table {
                                ("TBL", p.pg_fg, p.pg_bg)
                            } else {
                                ("VIEW", p.sqlite_fg, p.sqlite_bg)
                            };
                            if palette_row(ui, tag, fg, bg, &display, "SELECT * LIMIT 100", &p) {
                                chosen = Some(PaletteAction::OpenTable(path));
                            }
                        }
                        ui.add_space(6.0);
                    }

                    // 3. Quick IDE actions
                    const ACTIONS: &[QuickAction] = &[
                        QuickAction {
                            name: "Nueva conexión",
                            desc: "Abrir modal de conexión",
                            build: || PaletteAction::NewConnection,
                        },
                        QuickAction {
                            name: "Nueva consola SQL",
                            desc: "Abrir pestaña SQL",
                            build: || PaletteAction::NewTab,
                        },
                        QuickAction {
                            name: "Ejecutar EXPLAIN",
                            desc: "Mostrar plan de ejecución",
                            build: || PaletteAction::Explain,
                        },
                        QuickAction {
                            name: "Cambiar tema Dark / Light",
                            desc: "Alternar apariencia",
                            build: || PaletteAction::ToggleTheme,
                        },
                    ];

                    let matching_actions: Vec<&QuickAction> = ACTIONS
                        .iter()
                        .filter(|a| {
                            query.is_empty()
                                || a.name.to_ascii_lowercase().contains(&query)
                                || a.desc.to_ascii_lowercase().contains(&query)
                        })
                        .collect();

                    if !matching_actions.is_empty() {
                        section_header(ui, "ACCIONES", &p);
                        for action in matching_actions {
                            total_matches += 1;
                            if palette_row(
                                ui,
                                "CMD",
                                p.accent,
                                p.accent_bg,
                                action.name,
                                action.desc,
                                &p,
                            ) {
                                chosen = Some((action.build)());
                            }
                        }
                    }

                    if total_matches == 0 {
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new("Sin coincidencias para tu búsqueda.")
                                .color(p.text_muted)
                                .small(),
                        );
                    }
                });
        });

    if should_close || chosen.is_some() {
        app.command_palette_open = false;
    }

    if let Some(action) = chosen {
        match action {
            PaletteAction::Connect(cfg) => app.connect_to_saved(cfg),
            PaletteAction::OpenTable(path) => app.open_table_preview(path),
            PaletteAction::NewConnection => {
                app.conn_form.open_new(EngineKind::Postgres);
            }
            PaletteAction::NewTab => app.open_new_tab(),
            PaletteAction::Explain => app.explain_active_tab(),
            PaletteAction::ToggleTheme => app.toggle_theme(ctx),
        }
    }
}

fn section_header(ui: &mut egui::Ui, title: &str, p: &Palette) {
    ui.label(RichText::new(title).color(p.text_muted).size(10.5).strong());
    ui.add_space(3.0);
}

fn palette_row(
    ui: &mut egui::Ui,
    tag: &str,
    tag_fg: egui::Color32,
    tag_bg: egui::Color32,
    title: &str,
    hint: &str,
    p: &Palette,
) -> bool {
    let mut clicked = false;
    let resp = egui::Frame::new()
        .fill(egui::Color32::TRANSPARENT)
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(6, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                theme::compact_tag(ui, tag, tag_fg, tag_bg);
                let btn = ui.add(
                    egui::Button::new(RichText::new(title).color(p.text_primary)).frame(false),
                );
                if btn.clicked() {
                    clicked = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(hint).color(p.text_muted).small());
                });
            });
        })
        .response;

    if resp.hovered() {
        ui.painter().rect_stroke(
            resp.rect,
            CornerRadius::same(5),
            Stroke::new(1.0_f32, p.border),
            egui::StrokeKind::Inside,
        );
    }

    clicked
}
