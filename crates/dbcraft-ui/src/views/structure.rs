use egui::{CornerRadius, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};

use crate::app::DbCraftApp;
use crate::theme;

pub fn render_structure_panel(app: &mut DbCraftApp, ui: &mut egui::Ui) {
    let p = app.palette();

    if app.loading_structure {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Cargando estructura de la tabla...").color(p.text_secondary));
        });
        return;
    }

    if let Some(err) = &app.structure_error {
        theme::status_banner(ui, err, p.danger, p.danger_bg, p.danger_border);
        return;
    }

    let Some(details) = &app.inspected_table else {
        ui.add_space(10.0);
        ui.label(
            RichText::new(
                "Para ver columnas, índices y DDL, haz clic derecho en una tabla del explorador y \
                 elige «Ver estructura / DDL».",
            )
            .color(p.text_muted),
        );
        return;
    };

    let quote = app.active_identifier_quote();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(details.path.quoted(quote))
                .color(p.text_primary)
                .size(15.0)
                .strong(),
        );
        if let Some(est) = details.estimated_rows {
            theme::pill_badge(
                ui,
                format!("~{est} filas"),
                p.text_secondary,
                p.bg_elevated,
                Some(p.border),
            );
        }
    });
    ui.add_space(8.0);

    egui::ScrollArea::vertical()
        .id_salt("table_structure_scroll")
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!("COLUMNAS ({})", details.columns.len()))
                    .color(p.text_muted)
                    .size(11.0)
                    .strong(),
            );
            ui.add_space(4.0);

            egui::Frame::new()
                .fill(p.bg_panel)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(4))
                .show(ui, |ui| {
                    TableBuilder::new(ui)
                        .id_salt("structure_columns_table")
                        .striped(true)
                        .resizable(true)
                        .column(Column::initial(170.0).at_least(90.0))
                        .column(Column::initial(150.0).at_least(80.0))
                        .column(Column::initial(52.0))
                        .column(Column::initial(96.0))
                        .column(Column::remainder())
                        .header(30.0, |mut header| {
                            header.col(|ui| {
                                ui.label(
                                    RichText::new("Columna")
                                        .color(p.text_secondary)
                                        .size(13.0)
                                        .strong(),
                                );
                            });
                            header.col(|ui| {
                                ui.label(
                                    RichText::new("Tipo")
                                        .color(p.text_secondary)
                                        .size(13.0)
                                        .strong(),
                                );
                            });
                            header.col(|ui| {
                                ui.label(
                                    RichText::new("PK")
                                        .color(p.text_secondary)
                                        .size(13.0)
                                        .strong(),
                                );
                            });
                            header.col(|ui| {
                                ui.label(
                                    RichText::new("Admite NULL")
                                        .color(p.text_secondary)
                                        .size(13.0)
                                        .strong(),
                                );
                            });
                            header.col(|ui| {
                                ui.label(
                                    RichText::new("Valor por defecto")
                                        .color(p.text_secondary)
                                        .size(13.0)
                                        .strong(),
                                );
                            });
                        })
                        .body(|mut body| {
                            for col in &details.columns {
                                body.row(28.0, |mut row| {
                                    row.col(|ui| {
                                        ui.label(
                                            RichText::new(&col.name)
                                                .color(p.text_primary)
                                                .size(13.0),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.label(
                                            RichText::new(&col.data_type)
                                                .color(p.sql_keyword)
                                                .monospace()
                                                .size(13.0),
                                        );
                                    });
                                    row.col(|ui| {
                                        if col.is_primary_key {
                                            theme::compact_tag(ui, "PK", p.warning, p.warning_bg);
                                        }
                                    });
                                    row.col(|ui| {
                                        if col.nullable {
                                            ui.label(
                                                RichText::new("Sí").color(p.text_muted).size(13.0),
                                            );
                                        } else {
                                            ui.label(
                                                RichText::new("No")
                                                    .color(p.text_secondary)
                                                    .size(13.0),
                                            );
                                        }
                                    });
                                    row.col(|ui| {
                                        if let Some(def) = &col.default_value {
                                            ui.label(
                                                RichText::new(def)
                                                    .color(p.text_secondary)
                                                    .monospace()
                                                    .size(13.0),
                                            );
                                        } else {
                                            ui.label(
                                                RichText::new("—").color(p.text_muted).size(13.0),
                                            );
                                        }
                                    });
                                });
                            }
                        });
                });

            ui.add_space(12.0);
            ui.label(
                RichText::new(format!("ÍNDICES ({})", details.indexes.len()))
                    .color(p.text_muted)
                    .size(11.0)
                    .strong(),
            );
            ui.add_space(4.0);
            if details.indexes.is_empty() {
                ui.label(RichText::new("Sin índices.").color(p.text_muted).size(13.0));
            } else {
                for idx in &details.indexes {
                    ui.horizontal(|ui| {
                        if idx.unique {
                            theme::compact_tag(ui, "UNIQUE", p.accent_fg, p.accent_bg);
                        }
                        ui.label(
                            RichText::new(format!("{} ({})", idx.name, idx.columns.join(", ")))
                                .color(p.text_primary)
                                .monospace()
                                .size(13.0),
                        );
                    });
                }
            }

            ui.add_space(12.0);
            ui.label(
                RichText::new(format!("CLAVES FORÁNEAS ({})", details.foreign_keys.len()))
                    .color(p.text_muted)
                    .size(11.5)
                    .strong(),
            );
            ui.add_space(4.0);
            if details.foreign_keys.is_empty() {
                ui.label(
                    RichText::new("Sin claves foráneas.")
                        .color(p.text_muted)
                        .size(13.0),
                );
            } else {
                for fk in &details.foreign_keys {
                    let prefix = fk
                        .name
                        .as_deref()
                        .map(|n| format!("{n}: "))
                        .unwrap_or_default();
                    ui.label(
                        RichText::new(format!(
                            "{prefix}({}) → {}({})",
                            fk.columns.join(", "),
                            fk.referenced_table,
                            fk.referenced_columns.join(", ")
                        ))
                        .color(p.text_primary)
                        .monospace()
                        .size(13.0),
                    );
                }
            }

            if let Some(ddl) = &details.ddl {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("DDL").color(p.text_muted).size(11.5).strong());
                    if ui.add(theme::secondary_button(&p, "Copiar DDL")).clicked() {
                        ui.ctx().copy_text(ddl.clone());
                    }
                });
                ui.add_space(4.0);
                egui::Frame::new()
                    .fill(p.bg_input)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let text = RichText::new(ddl)
                            .color(p.text_primary)
                            .monospace()
                            .size(13.0);
                        ui.add(egui::Label::new(text).selectable(true));
                    });
            }
        });
}
