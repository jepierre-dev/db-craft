use dbcraft_core::{ConnectionConfig, EngineKind, MetadataNode, ObjectKind, ObjectPath};
use egui::{CornerRadius, Margin, RichText, Stroke, TextEdit};
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::theme::{self, Palette};

pub fn render_explorer_panel(app: &mut DbCraftApp, ctx: &egui::Context) {
    let p = app.palette();
    let frame = egui::Frame::new()
        .fill(p.bg_panel)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .inner_margin(Margin::symmetric(10, 10));

    egui::SidePanel::left("explorer_panel")
        .resizable(true)
        .default_width(275.0)
        .min_width(210.0)
        .frame(frame)
        .show(ctx, |ui| {
            // Section 1: Saved Connections
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("CONEXIONES")
                        .color(p.text_muted)
                        .size(11.0)
                        .strong(),
                );
                theme::compact_tag(
                    ui,
                    &app.saved_connections.len().to_string(),
                    p.text_secondary,
                    p.bg_elevated,
                );
            });
            ui.add_space(6.0);

            let mut connect_target: Option<ConnectionConfig> = None;
            let mut delete_target: Option<Uuid> = None;

            for cfg in &app.saved_connections {
                let is_active = app
                    .active_connection
                    .as_ref()
                    .map(|(c, _)| c.id == cfg.id)
                    .unwrap_or(false);

                let row_bg = if is_active {
                    p.bg_selected
                } else {
                    egui::Color32::TRANSPARENT
                };
                let row_stroke = if is_active {
                    Stroke::new(1.0_f32, p.accent)
                } else {
                    Stroke::NONE
                };

                egui::Frame::new()
                    .fill(row_bg)
                    .stroke(row_stroke)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(6, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;

                            let (tag, fg, bg) = match cfg.engine {
                                EngineKind::Postgres => ("PG", p.pg_fg, p.pg_bg),
                                EngineKind::Sqlite => ("SQLite", p.sqlite_fg, p.sqlite_bg),
                            };
                            theme::compact_tag(ui, tag, fg, bg);

                            let name_text = if is_active {
                                RichText::new(&cfg.name).color(p.text_primary).strong()
                            } else {
                                RichText::new(&cfg.name).color(p.text_primary)
                            };
                            let resp = ui.selectable_label(false, name_text);
                            if resp.clicked() && !is_active && !app.connecting {
                                connect_target = Some(cfg.clone());
                            }

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let del_btn = egui::Button::new(
                                        RichText::new("×").color(p.text_muted).size(13.0),
                                    )
                                    .frame(false);
                                    if ui
                                        .add(del_btn)
                                        .on_hover_text("Eliminar conexión guardada")
                                        .clicked()
                                    {
                                        delete_target = Some(cfg.id);
                                    }
                                    if is_active {
                                        ui.label(RichText::new("●").color(p.success).size(9.0));
                                    }
                                },
                            );
                        });
                    });
            }

            if let Some(id) = delete_target {
                if app
                    .active_connection
                    .as_ref()
                    .map(|(c, _)| c.id == id)
                    .unwrap_or(false)
                {
                    app.worker.send(UiCommand::Disconnect);
                }
                app.saved_connections.retain(|c| c.id != id);
                if let Some(store) = &app.store {
                    if let Err(err) = store.delete_connection(id) {
                        app.messages
                            .push(format!("Error eliminando conexión: {err}"));
                    }
                }
            }

            if let Some(cfg) = connect_target {
                let resolved = match &app.store {
                    Some(store) => match store.resolve_with_secret(&cfg) {
                        Ok(hydrated) => hydrated,
                        Err(err) => {
                            app.messages.push(format!(
                                "Aviso: no se pudo leer contraseña del llavero ({err})"
                            ));
                            cfg
                        }
                    },
                    None => cfg,
                };
                app.connecting = true;
                app.worker.send(UiCommand::Connect { config: resolved });
            }

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(8.0);

            // Section 2: Lazy Schema Explorer
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("EXPLORADOR")
                        .color(p.text_muted)
                        .size(11.0)
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let refresh_btn = egui::Button::new(RichText::new("↻").size(13.0))
                        .fill(p.bg_elevated)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(CornerRadius::same(5));
                    if ui
                        .add_enabled(app.active_connection.is_some(), refresh_btn)
                        .on_hover_text("Refrescar esquema")
                        .clicked()
                    {
                        app.children_cache.clear();
                        app.loading_nodes.clear();
                        app.worker.send(UiCommand::LoadChildren { parent: None });
                    }
                });
            });
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                let width = if app.explorer_filter.is_empty() {
                    ui.available_width()
                } else {
                    (ui.available_width() - 24.0).max(80.0)
                };
                ui.add(
                    TextEdit::singleline(&mut app.explorer_filter)
                        .hint_text("Filtrar tablas / columnas...")
                        .desired_width(width),
                );
                if !app.explorer_filter.is_empty()
                    && ui
                        .add(
                            egui::Button::new(RichText::new("×").color(p.text_secondary))
                                .frame(false),
                        )
                        .on_hover_text("Limpiar filtro")
                        .clicked()
                {
                    app.explorer_filter.clear();
                }
            });
            ui.add_space(6.0);

            let mut pending_loads = Vec::new();
            let mut quick_select_path: Option<ObjectPath> = None;
            let mut inspect_path: Option<ObjectPath> = None;
            let roots = app.root_nodes.clone();
            let filter = app.explorer_filter.trim().to_ascii_lowercase();

            egui::ScrollArea::vertical()
                .id_salt("explorer_tree_scroll")
                .show(ui, |ui| {
                    if app.active_connection.is_none() {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Selecciona una conexión arriba para explorar el esquema.",
                            )
                            .color(p.text_muted)
                            .small(),
                        );
                        return;
                    }
                    if roots.is_empty() {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("(Sin objetos cargados)")
                                .color(p.text_muted)
                                .small(),
                        );
                        return;
                    }
                    for node in &roots {
                        render_metadata_node(
                            app,
                            &p,
                            ui,
                            node,
                            &filter,
                            &mut pending_loads,
                            &mut quick_select_path,
                            &mut inspect_path,
                        );
                    }
                });

            for path in pending_loads {
                app.loading_nodes.insert(path.clone());
                app.worker
                    .send(UiCommand::LoadChildren { parent: Some(path) });
            }

            if let Some(path) = quick_select_path {
                let quote = app.active_identifier_quote();
                let sql = format!("SELECT * FROM {} LIMIT 100;", path.quoted(quote));
                if let Some(tab) = app.tabs.get_mut(app.active_tab_idx) {
                    tab.sql = sql.clone();
                    tab.source_table = (path.kind == ObjectKind::Table).then_some(path);
                    tab.changes.clear();
                }
                app.execute_active_tab(Some(sql));
            }

            if let Some(path) = inspect_path {
                app.inspect_table(path);
            }
        });
}

fn node_glyph(kind: ObjectKind, p: &Palette) -> (&'static str, egui::Color32) {
    match kind {
        ObjectKind::Database => ("◈", p.accent),
        ObjectKind::Schema => ("◫", p.text_secondary),
        ObjectKind::Table => ("⊞", p.pg_fg),
        ObjectKind::View | ObjectKind::MaterializedView => ("◎", p.sqlite_fg),
        ObjectKind::Column => ("·", p.text_muted),
        ObjectKind::Index => ("≡", p.warning),
        ObjectKind::ForeignKey => ("↗", p.sql_identifier),
        ObjectKind::Function => ("ƒ", p.sql_operator),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_metadata_node(
    app: &DbCraftApp,
    p: &Palette,
    ui: &mut egui::Ui,
    node: &MetadataNode,
    filter: &str,
    pending_loads: &mut Vec<ObjectPath>,
    quick_select_path: &mut Option<ObjectPath>,
    inspect_path: &mut Option<ObjectPath>,
) {
    let (glyph, glyph_color) = node_glyph(node.path.kind, p);

    if !node.has_children {
        if !filter.is_empty() && !node.label.to_ascii_lowercase().contains(filter) {
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.label(RichText::new(glyph).color(glyph_color).monospace().small());
            ui.label(RichText::new(&node.label).color(p.text_primary).small());
            if let Some(detail) = &node.detail {
                ui.label(
                    RichText::new(detail)
                        .color(p.text_muted)
                        .monospace()
                        .size(10.5),
                );
            }
        });
        return;
    }

    let mut header_text = egui::text::LayoutJob::default();
    header_text.append(
        glyph,
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::monospace(12.5),
            color: glyph_color,
            ..Default::default()
        },
    );
    header_text.append(
        &format!(" {}", node.label),
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::proportional(13.0),
            color: p.text_primary,
            ..Default::default()
        },
    );
    if let Some(detail) = &node.detail {
        header_text.append(
            &format!("  {detail}"),
            0.0,
            egui::TextFormat {
                font_id: egui::FontId::monospace(10.5),
                color: p.text_muted,
                ..Default::default()
            },
        );
    }

    let id = ui.make_persistent_id(&node.path);
    let header = egui::CollapsingHeader::new(header_text)
        .id_salt(id)
        .show(ui, |ui| {
            if let Some(children) = app.children_cache.get(&node.path) {
                if children.is_empty() {
                    ui.label(RichText::new("(vacío)").color(p.text_muted).small());
                } else {
                    for child in children {
                        render_metadata_node(
                            app,
                            p,
                            ui,
                            child,
                            filter,
                            pending_loads,
                            quick_select_path,
                            inspect_path,
                        );
                    }
                }
            } else if app.loading_nodes.contains(&node.path) {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Cargando...").color(p.text_muted).small());
                });
            } else {
                pending_loads.push(node.path.clone());
            }
        });

    if matches!(
        node.path.kind,
        ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView
    ) {
        if header.header_response.double_clicked() {
            *quick_select_path = Some(node.path.clone());
        }
        header.header_response.context_menu(|ui| {
            if ui.button("Consultar (SELECT * LIMIT 100)").clicked() {
                *quick_select_path = Some(node.path.clone());
                ui.close_menu();
            }
            if ui.button("Ver estructura / DDL").clicked() {
                *inspect_path = Some(node.path.clone());
                ui.close_menu();
            }
        });
    }
}
