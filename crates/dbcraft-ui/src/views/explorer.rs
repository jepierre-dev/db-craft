use std::collections::BTreeMap;

use dbcraft_core::{ConnectionConfig, EngineKind, MetadataNode, ObjectKind, ObjectPath};
use egui::{CornerRadius, Margin, Pos2, Rect, RichText, Sense, Stroke, TextEdit, Vec2};
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::theme::{self, icons, Icon, Palette};

const MOVE_GROUPS: &[(&str, Option<&str>)] = &[
    ("Producción", Some("Producción")),
    ("Staging", Some("Staging")),
    ("Desarrollo", Some("Desarrollo")),
    ("Local", Some("Local")),
    ("Sin grupo", None),
];

enum ExplorerAction {
    Connect(ConnectionConfig),
    Disconnect,
    NewConnection(EngineKind),
    EditConnection(ConnectionConfig),
    DuplicateConnection(ConnectionConfig),
    MoveToGroup(Uuid, Option<String>),
    DeleteConnection(Uuid),
    NewConsole,
    RefreshSchema,
    OpenTable(ObjectPath),
    CountRows(ObjectPath),
    InspectTable(ObjectPath),
    InsertColumn(String),
}

pub fn render_explorer_panel(app: &mut DbCraftApp, ctx: &egui::Context) {
    let p = app.palette();
    let frame = egui::Frame::new()
        .fill(p.bg_panel)
        .inner_margin(Margin::symmetric(8, 8));

    let mut action: Option<ExplorerAction> = None;

    egui::SidePanel::left("explorer_panel")
        .resizable(true)
        .default_width(270.0)
        .min_width(205.0)
        .frame(frame)
        .show(ctx, |ui| {
            // Crisp 1px right divider
            let panel_rect = ui.max_rect();
            ui.painter().line_segment(
                [
                    Pos2::new(panel_rect.right() + 8.0, panel_rect.top() - 8.0),
                    Pos2::new(panel_rect.right() + 8.0, panel_rect.bottom() + 8.0),
                ],
                Stroke::new(1.0_f32, p.border),
            );

            // Tool Window Header + Ghost Vector Mini-Toolbar
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Database Explorer")
                        .color(p.text_primary)
                        .size(12.5)
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if theme::icon_button(
                        ui,
                        &p,
                        Icon::Refresh,
                        p.text_secondary,
                        "Refrescar esquema (F5)",
                        app.active_connection.is_some(),
                    )
                    .clicked()
                    {
                        action = Some(ExplorerAction::RefreshSchema);
                    }

                    if theme::icon_button(
                        ui,
                        &p,
                        Icon::Plus,
                        p.text_secondary,
                        "Nueva conexión",
                        true,
                    )
                    .clicked()
                    {
                        action = Some(ExplorerAction::NewConnection(EngineKind::Postgres));
                    }
                });
            });

            ui.add_space(6.0);

            // Clean search box with vector Search & Close icons
            egui::Frame::new()
                .fill(p.bg_input)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(7, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        icons::draw_inline_icon(ui, 13.0, Icon::Search, p.text_muted);
                        let width = if app.explorer_filter.is_empty() {
                            ui.available_width()
                        } else {
                            (ui.available_width() - 20.0).max(60.0)
                        };
                        ui.add(
                            TextEdit::singleline(&mut app.explorer_filter)
                                .frame(false)
                                .hint_text("Filtrar objetos...")
                                .desired_width(width),
                        );
                        if !app.explorer_filter.is_empty() {
                            let (x_rect, x_resp) =
                                ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
                            if ui.is_rect_visible(x_rect) {
                                let ic_rect =
                                    Rect::from_center_size(x_rect.center(), Vec2::splat(10.0));
                                icons::paint_icon(
                                    ui.painter(),
                                    ic_rect,
                                    Icon::Close,
                                    if x_resp.hovered() {
                                        p.text_primary
                                    } else {
                                        p.text_muted
                                    },
                                );
                            }
                            if x_resp.on_hover_text("Limpiar filtro").clicked() {
                                app.explorer_filter.clear();
                            }
                        }
                    });
                });

            ui.add_space(8.0);

            // Section 1: Collapsible Connection Folders/Groups
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("FUENTES DE DATOS")
                        .color(p.text_muted)
                        .size(10.5)
                        .strong(),
                );
                theme::compact_tag(
                    ui,
                    &app.saved_connections.len().to_string(),
                    p.text_secondary,
                    p.bg_elevated,
                );
            });
            ui.add_space(4.0);

            let mut grouped: BTreeMap<String, Vec<ConnectionConfig>> = BTreeMap::new();
            for cfg in &app.saved_connections {
                let key = cfg
                    .group
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Sin grupo")
                    .to_string();
                grouped.entry(key).or_default().push(cfg.clone());
            }

            // Order folders in natural DataGrip priority
            let mut folder_names: Vec<String> = grouped.keys().cloned().collect();
            folder_names.sort_by_key(|name| match name.as_str() {
                "Producción" => (0, name.clone()),
                "Staging" => (1, name.clone()),
                "Desarrollo" => (2, name.clone()),
                "Local" => (3, name.clone()),
                "Sin grupo" => (9, name.clone()),
                _ => (5, name.clone()),
            });

            for folder in folder_names {
                let Some(conns) = grouped.get(&folder) else {
                    continue;
                };
                let folder_id = ui.make_persistent_id(format!("conn_group_{folder}"));
                let state = egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    folder_id,
                    true,
                );

                state
                    .show_header(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            icons::draw_inline_icon(ui, 13.0, Icon::Schema, p.text_secondary);
                            ui.label(
                                RichText::new(&folder)
                                    .color(p.text_secondary)
                                    .size(12.0)
                                    .strong(),
                            );
                            theme::compact_tag(
                                ui,
                                &conns.len().to_string(),
                                p.text_muted,
                                p.bg_elevated,
                            );
                        });
                    })
                    .body(|ui| {
                        for cfg in conns {
                            render_connection_row(app, &p, ui, cfg, &mut action);
                        }
                    });
            }

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            // Section 2: Lazy Schema Tree (with full context menus & empty-area context menu)
            let mut pending_loads = Vec::new();
            let roots = app.root_nodes.clone();
            let filter = app.explorer_filter.trim().to_ascii_lowercase();
            let quote = app.active_identifier_quote();

            egui::ScrollArea::vertical()
                .id_salt("explorer_tree_scroll")
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if app.active_connection.is_none() {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Selecciona una fuente de datos arriba para explorar.")
                                .color(p.text_muted)
                                .small(),
                        );
                    } else if roots.is_empty() {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("(Sin objetos cargados)")
                                .color(p.text_muted)
                                .small(),
                        );
                    } else {
                        for node in &roots {
                            render_metadata_node(
                                app,
                                &p,
                                ui,
                                node,
                                &filter,
                                quote,
                                &mut pending_loads,
                                &mut action,
                            );
                        }
                    }

                    // Fill remaining space so right-click on empty explorer area works
                    let rem = ui.available_size();
                    if rem.y > 16.0 {
                        let (_, empty_resp) = ui.allocate_exact_size(rem, Sense::click());
                        empty_resp.context_menu(|ui| {
                            if ui.button("+ Nueva fuente de datos").clicked() {
                                action = Some(ExplorerAction::NewConnection(EngineKind::Postgres));
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    app.active_connection.is_some(),
                                    egui::Button::new("Refrescar esquema"),
                                )
                                .clicked()
                            {
                                action = Some(ExplorerAction::RefreshSchema);
                                ui.close_menu();
                            }
                        });
                    }
                });

            for path in pending_loads {
                app.loading_nodes.insert(path.clone());
                app.worker
                    .send(UiCommand::LoadChildren { parent: Some(path) });
            }
        });

    // Execute deferred explorer action cleanly outside panel borrow
    if let Some(act) = action {
        match act {
            ExplorerAction::Connect(cfg) => app.connect_to_saved(cfg),
            ExplorerAction::Disconnect => app.worker.send(UiCommand::Disconnect),
            ExplorerAction::NewConnection(engine) => app.conn_form.open_new(engine),
            ExplorerAction::EditConnection(cfg) => app.conn_form.open_edit(&cfg),
            ExplorerAction::DuplicateConnection(cfg) => app.duplicate_connection(&cfg),
            ExplorerAction::MoveToGroup(id, group) => app.move_connection_to_group(id, group),
            ExplorerAction::DeleteConnection(id) => app.delete_connection(id),
            ExplorerAction::NewConsole => app.open_new_tab(),
            ExplorerAction::RefreshSchema => app.refresh_schema(),
            ExplorerAction::OpenTable(path) => app.open_table_preview(path),
            ExplorerAction::CountRows(path) => app.count_table_rows(path),
            ExplorerAction::InspectTable(path) => app.inspect_table(path),
            ExplorerAction::InsertColumn(name) => app.insert_text_into_editor(&name),
        }
    }
}

fn render_connection_row(
    app: &DbCraftApp,
    p: &Palette,
    ui: &mut egui::Ui,
    cfg: &ConnectionConfig,
    action: &mut Option<ExplorerAction>,
) {
    let is_active = app
        .active_connection
        .as_ref()
        .map(|(c, _)| c.id == cfg.id)
        .unwrap_or(false);
    let env_color = Palette::env_tag_color(cfg.color_tag.as_deref());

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

    let row_outer = egui::Frame::new()
        .fill(row_bg)
        .stroke(row_stroke)
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(6, 4))
        .show(ui, |ui| {
            let row_hovered = ui.rect_contains_pointer(ui.max_rect());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                // Environment color bar or active/inactive status dot
                let (dot_r, _) = ui.allocate_exact_size(Vec2::new(8.0, 14.0), Sense::hover());
                if is_active {
                    ui.painter().circle_filled(dot_r.center(), 3.6, p.success);
                } else if let Some(ec) = env_color {
                    let bar = Rect::from_center_size(dot_r.center(), Vec2::new(3.0, 12.0));
                    ui.painter().rect_filled(bar, CornerRadius::same(2), ec);
                } else {
                    ui.painter().circle_stroke(
                        dot_r.center(),
                        3.0,
                        Stroke::new(1.2_f32, p.text_muted),
                    );
                }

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
                let label_resp = ui.add(egui::Label::new(name_text).sense(Sense::click()));
                if (label_resp.clicked() || label_resp.double_clicked())
                    && !is_active
                    && !app.connecting
                {
                    *action = Some(ExplorerAction::Connect(cfg.clone()));
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if is_active {
                        theme::compact_tag(ui, "ACTIVA", p.success, p.success_bg);
                    } else if row_hovered && !app.connecting {
                        let btn = egui::Button::new(
                            RichText::new("Conectar").color(p.accent_hover).size(10.5),
                        )
                        .fill(p.bg_elevated)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(CornerRadius::same(4));
                        if ui.add(btn).clicked() {
                            *action = Some(ExplorerAction::Connect(cfg.clone()));
                        }
                    }
                });

                label_resp
            })
            .inner
        });
    let row_resp = row_outer.inner;

    row_resp.context_menu(|ui| {
        if is_active {
            if ui.button("Desconectar").clicked() {
                *action = Some(ExplorerAction::Disconnect);
                ui.close_menu();
            }
        } else if ui
            .add_enabled(!app.connecting, egui::Button::new("Conectar"))
            .clicked()
        {
            *action = Some(ExplorerAction::Connect(cfg.clone()));
            ui.close_menu();
        }
        if ui.button("Nueva consola SQL").clicked() {
            *action = Some(ExplorerAction::NewConsole);
            ui.close_menu();
        }
        ui.separator();
        if ui.button("Editar conexión...").clicked() {
            *action = Some(ExplorerAction::EditConnection(cfg.clone()));
            ui.close_menu();
        }
        if ui.button("Duplicar conexión").clicked() {
            *action = Some(ExplorerAction::DuplicateConnection(cfg.clone()));
            ui.close_menu();
        }
        ui.menu_button("Mover a grupo", |ui| {
            for (label, target_group) in MOVE_GROUPS {
                if ui.button(*label).clicked() {
                    *action = Some(ExplorerAction::MoveToGroup(
                        cfg.id,
                        target_group.map(String::from),
                    ));
                    ui.close_menu();
                }
            }
        });
        ui.separator();
        if ui
            .button(RichText::new("Eliminar conexión").color(p.danger))
            .clicked()
        {
            *action = Some(ExplorerAction::DeleteConnection(cfg.id));
            ui.close_menu();
        }
    });
}

fn node_icon(kind: ObjectKind, p: &Palette) -> (Icon, egui::Color32) {
    match kind {
        ObjectKind::Database => (Icon::Database, p.accent_hover),
        ObjectKind::Schema => (Icon::Schema, p.text_secondary),
        ObjectKind::Table => (Icon::Table, p.pg_fg),
        ObjectKind::View | ObjectKind::MaterializedView => (Icon::View, p.sqlite_fg),
        ObjectKind::Column => (Icon::Column, p.text_muted),
        ObjectKind::Index => (Icon::Lightning, p.warning),
        ObjectKind::ForeignKey => (Icon::Key, p.warning),
        ObjectKind::Function => (Icon::Lightning, p.sql_keyword),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_metadata_node(
    app: &DbCraftApp,
    p: &Palette,
    ui: &mut egui::Ui,
    node: &MetadataNode,
    filter: &str,
    quote: char,
    pending_loads: &mut Vec<ObjectPath>,
    action: &mut Option<ExplorerAction>,
) {
    let (icon, icon_color) = node_icon(node.path.kind, p);

    if !node.has_children {
        if !filter.is_empty() && !node.label.to_ascii_lowercase().contains(filter) {
            return;
        }
        let leaf_resp = ui
            .allocate_ui_with_layout(
                Vec2::new(ui.available_width(), 22.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    icons::draw_inline_icon(ui, 13.0, icon, icon_color);
                    let resp = ui.add(
                        egui::Label::new(RichText::new(&node.label).color(p.text_primary).small())
                            .sense(Sense::click()),
                    );
                    if let Some(detail) = &node.detail {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(detail)
                                    .color(p.text_muted)
                                    .monospace()
                                    .size(10.5),
                            );
                        });
                    }
                    resp
                },
            )
            .inner;

        if node.path.kind == ObjectKind::Column {
            if leaf_resp.double_clicked() {
                *action = Some(ExplorerAction::InsertColumn(node.label.clone()));
            }
            leaf_resp.context_menu(|ui| {
                if ui.button("Insertar en editor").clicked() {
                    *action = Some(ExplorerAction::InsertColumn(node.label.clone()));
                    ui.close_menu();
                }
                if ui.button("Copiar nombre").clicked() {
                    ui.ctx().copy_text(node.label.clone());
                    ui.close_menu();
                }
            });
        }
        return;
    }

    let id = ui.make_persistent_id(&node.path);
    let state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);

    let header_res = state
        .show_header(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                icons::draw_inline_icon(ui, 14.0, icon, icon_color);
                let resp = ui.add(
                    egui::Label::new(RichText::new(&node.label).color(p.text_primary).size(12.5))
                        .sense(Sense::click()),
                );
                if let Some(detail) = &node.detail {
                    ui.label(
                        RichText::new(detail)
                            .color(p.text_muted)
                            .monospace()
                            .size(10.5),
                    );
                }
                resp
            })
            .inner
        })
        .body(|ui| {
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
                            quote,
                            pending_loads,
                            action,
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

    let label_resp = header_res.1.inner;
    match node.path.kind {
        ObjectKind::Database | ObjectKind::Schema => {
            label_resp.context_menu(|ui| {
                if ui.button("Refrescar").clicked() {
                    *action = Some(ExplorerAction::RefreshSchema);
                    ui.close_menu();
                }
                if ui.button("Nueva consola SQL").clicked() {
                    *action = Some(ExplorerAction::NewConsole);
                    ui.close_menu();
                }
                if ui.button("Copiar nombre").clicked() {
                    ui.ctx().copy_text(node.label.clone());
                    ui.close_menu();
                }
            });
        }
        ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView => {
            if label_resp.double_clicked() {
                *action = Some(ExplorerAction::OpenTable(node.path.clone()));
            }
            label_resp.context_menu(|ui| {
                if ui.button("Abrir datos (SELECT * LIMIT 100)").clicked() {
                    *action = Some(ExplorerAction::OpenTable(node.path.clone()));
                    ui.close_menu();
                }
                if ui.button("Contar filas (SELECT COUNT(*))").clicked() {
                    *action = Some(ExplorerAction::CountRows(node.path.clone()));
                    ui.close_menu();
                }
                if ui.button("Ver estructura / DDL").clicked() {
                    *action = Some(ExplorerAction::InspectTable(node.path.clone()));
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("Copiar nombre SQL").clicked() {
                    ui.ctx().copy_text(node.path.quoted(quote));
                    ui.close_menu();
                }
            });
        }
        _ => {}
    }
}
