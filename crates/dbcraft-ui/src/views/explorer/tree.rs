use std::collections::HashMap;

use dbcraft_core::{MetadataNode, ObjectKind, ObjectPath};
use egui::collapsing_header::CollapsingState;
use egui::{Color32, RichText};

use super::ExplorerAction;
use crate::app::DbCraftApp;
use crate::state::DiagramView;
use crate::theme::{self, Icon, Palette};
use crate::views::file_name;

type Children = HashMap<ObjectPath, Vec<MetadataNode>>;

/// Lazily loaded schema tree of the active connection.
pub fn render_tree(
    app: &DbCraftApp,
    ui: &mut egui::Ui,
    p: &Palette,
    actions: &mut Vec<ExplorerAction>,
) {
    let hint = |ui: &mut egui::Ui, text: &str| {
        ui.label(RichText::new(text).color(p.text_muted).small());
    };
    if app.active_connection.is_none() {
        hint(ui, "Conéctate para ver sus tablas, vistas y columnas.");
        return;
    }
    if app.root_nodes.is_empty() {
        if app.loading_roots {
            loading(ui, p);
        } else {
            hint(ui, "Esta base de datos no tiene objetos visibles.");
        }
        return;
    }

    let filter = app.explorer_filter.trim().to_lowercase();
    // The schema people work in opens by itself.
    let main_root = app
        .root_nodes
        .iter()
        .find(|n| n.label == "public")
        .or(app.root_nodes.first())
        .map(|n| &n.path);

    egui::ScrollArea::vertical()
        .id_salt("explorer_tree_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.spacing_mut().indent = 12.0;
            let mut tree = Tree {
                app,
                p,
                main_root,
                quote: app.active_identifier_quote(),
                actions,
            };
            let mut any = false;
            for node in &app.root_nodes {
                any |= tree.render_node(ui, node, &filter);
            }
            if !any {
                if app.loading_nodes.is_empty() {
                    hint(
                        ui,
                        "Nada coincide. Si buscas una columna, despliega antes su tabla.",
                    );
                } else {
                    loading(ui, p);
                }
            }
        });
}

struct Tree<'a> {
    app: &'a DbCraftApp,
    p: &'a Palette,
    main_root: Option<&'a ObjectPath>,
    quote: char,
    actions: &'a mut Vec<ExplorerAction>,
}

impl Tree<'_> {
    /// Returns whether the node was shown.
    fn render_node(&mut self, ui: &mut egui::Ui, node: &MetadataNode, filter: &str) -> bool {
        let own_match = node.label.to_lowercase().contains(filter);
        if !own_match && !has_match_below(node, filter, &self.app.children_cache) {
            return false;
        }
        let icon = node_icon(node.path.kind, self.p);
        let detail = match node.path.kind {
            // SQLite reports the full path of the file, which is far wider than the panel.
            ObjectKind::Database => node.detail.as_deref().map(file_name),
            // The icon already says whether it is a schema, a table or a view.
            ObjectKind::Schema | ObjectKind::Table | ObjectKind::View => None,
            _ => node.detail.as_deref(),
        };

        if !node.has_children {
            let resp = theme::list_row(ui, self.p, icon, &node.label, detail);
            if node.path.kind == ObjectKind::Column {
                self.column_actions(node, &resp);
            }
            return true;
        }

        // A filtered tree keeps its own open state, so clearing the filter restores the user's.
        // It also depends on why the node is shown, which changes as the user types.
        let filtering = !filter.is_empty();
        let id = ui.make_persistent_id((&node.path, filtering, filtering && own_match));
        let open_by_default = if filtering {
            !own_match
        } else {
            self.main_root == Some(&node.path)
        };
        let state = CollapsingState::load_with_default_open(ui.ctx(), id, open_by_default);
        // Everything inside a matching node is relevant.
        let inner_filter = if own_match { "" } else { filter };

        let (_, header, _) = state
            .show_header(ui, |ui| {
                theme::list_row(ui, self.p, icon, &node.label, detail)
            })
            .body(|ui| self.render_children(ui, node, inner_filter));

        let row = header.inner;
        if row.clicked() && !row.double_clicked() {
            let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, open_by_default);
            state.toggle(ui);
            state.store(ui.ctx());
        }
        self.container_actions(node, &row);
        if let Some(detail) = &node.detail {
            row.on_hover_text(format!("{}\n{detail}", node.label));
        }
        true
    }

    fn render_children(&mut self, ui: &mut egui::Ui, node: &MetadataNode, filter: &str) {
        let app = self.app;
        match app.children_cache.get(&node.path) {
            Some(children) if children.is_empty() => {
                ui.label(RichText::new("Vacío").color(self.p.text_muted).small());
            }
            Some(children) => {
                for child in children {
                    self.render_node(ui, child, filter);
                }
            }
            None => {
                loading(ui, self.p);
                if !app.loading_nodes.contains(&node.path) {
                    self.actions
                        .push(ExplorerAction::LoadChildren(node.path.clone()));
                }
            }
        }
    }

    fn column_actions(&mut self, node: &MetadataNode, resp: &egui::Response) {
        let snippet = identifier_for_sql(&node.label, self.quote);
        if resp.double_clicked() {
            self.actions
                .push(ExplorerAction::InsertText(snippet.clone()));
        }
        resp.context_menu(|ui| {
            if ui.button("Insertar en el editor (doble clic)").clicked() {
                self.actions.push(ExplorerAction::InsertText(snippet));
                ui.close_menu();
            }
            if ui.button("Copiar nombre").clicked() {
                ui.ctx().copy_text(node.label.clone());
                ui.close_menu();
            }
        });
    }

    fn container_actions(&mut self, node: &MetadataNode, resp: &egui::Response) {
        let is_relation = matches!(
            node.path.kind,
            ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView
        );
        if is_relation && resp.double_clicked() {
            self.actions
                .push(ExplorerAction::OpenTable(node.path.clone()));
        }
        resp.context_menu(|ui| {
            let mut item = |ui: &mut egui::Ui, label: &str, action: ExplorerAction| {
                if ui.button(label).clicked() {
                    self.actions.push(action);
                    ui.close_menu();
                }
            };
            let path = || node.path.clone();
            if is_relation {
                item(
                    ui,
                    "Ver datos (doble clic)",
                    ExplorerAction::OpenTable(path()),
                );
                item(ui, "Contar filas", ExplorerAction::CountRows(path()));
                item(
                    ui,
                    "Ver estructura / DDL",
                    ExplorerAction::InspectTable(path()),
                );
                if let Some(view) = diagram_of(&node.path) {
                    item(ui, "Ver diagrama", ExplorerAction::ShowDiagram(view));
                }
                ui.separator();
                let name = node.path.quoted(self.quote);
                item(
                    ui,
                    "Insertar en el editor",
                    ExplorerAction::InsertText(name),
                );
            } else {
                item(ui, "Refrescar", ExplorerAction::RefreshSchema);
                item(ui, "Nueva consola SQL", ExplorerAction::NewConsole);
                if let Some(view) = diagram_of(&node.path) {
                    item(ui, "Ver diagrama", ExplorerAction::ShowDiagram(view));
                }
            }
            if ui.button("Copiar nombre").clicked() {
                ui.ctx().copy_text(node.path.quoted(self.quote));
                ui.close_menu();
            }
        });
    }
}

/// What to draw for a node: everything, a schema, or a table with its neighbours.
fn diagram_of(path: &ObjectPath) -> Option<DiagramView> {
    match (path.kind, path.segments.as_slice()) {
        (ObjectKind::Database, _) => Some(DiagramView::All),
        (ObjectKind::Schema, [schema]) => Some(DiagramView::Schema(schema.clone())),
        (ObjectKind::Table, [schema, table]) => Some(DiagramView::around(schema, table)),
        _ => None,
    }
}

fn loading(ui: &mut egui::Ui, p: &Palette) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(RichText::new("Cargando...").color(p.text_muted).small());
    });
}

fn node_icon(kind: ObjectKind, p: &Palette) -> (Icon, Color32) {
    match kind {
        ObjectKind::Database => (Icon::Database, p.accent_fg),
        ObjectKind::Schema => (Icon::Schema, p.text_secondary),
        ObjectKind::Table => (Icon::Table, p.pg_fg),
        ObjectKind::View | ObjectKind::MaterializedView => (Icon::View, p.sqlite_fg),
        ObjectKind::Column => (Icon::Column, p.text_muted),
        ObjectKind::Index => (Icon::Lightning, p.warning),
        ObjectKind::ForeignKey => (Icon::Key, p.warning),
        ObjectKind::Function => (Icon::Lightning, p.sql_keyword),
    }
}

/// Looks for the filter among the descendants already loaded.
fn has_match_below(node: &MetadataNode, filter: &str, children: &Children) -> bool {
    children.get(&node.path).is_some_and(|nodes| {
        nodes.iter().any(|n| {
            n.label.to_lowercase().contains(filter) || has_match_below(n, filter, children)
        })
    })
}

/// Quotes a name only when the engine would not read it as is.
fn identifier_for_sql(name: &str, quote: char) -> String {
    let is_plain = name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if is_plain {
        name.to_string()
    } else {
        ObjectPath::new(ObjectKind::Column, vec![name.to_string()]).quoted(quote)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(kind: ObjectKind, segments: &[&str]) -> MetadataNode {
        MetadataNode {
            path: ObjectPath::new(kind, segments.iter().map(|s| s.to_string()).collect()),
            label: segments.last().unwrap().to_string(),
            detail: None,
            has_children: kind != ObjectKind::Column,
        }
    }

    #[test]
    fn filter_finds_tables_and_columns_inside_a_schema() {
        let schema = node(ObjectKind::Schema, &["public"]);
        let table = node(ObjectKind::Table, &["public", "clientes"]);
        let column = node(ObjectKind::Column, &["public", "clientes", "Email"]);
        let children = Children::from([
            (schema.path.clone(), vec![table.clone()]),
            (table.path.clone(), vec![column]),
        ]);
        assert!(has_match_below(&schema, "client", &children));
        assert!(has_match_below(&schema, "email", &children));
        assert!(!has_match_below(&schema, "pedido", &children));
    }

    #[test]
    fn tables_and_what_contains_them_have_a_diagram() {
        let view = |kind, segments: &[&str]| diagram_of(&node(kind, segments).path);
        assert_eq!(
            view(ObjectKind::Database, &["main"]),
            Some(DiagramView::All)
        );
        let schema = DiagramView::Schema("ventas".into());
        assert_eq!(view(ObjectKind::Schema, &["ventas"]), Some(schema));
        let table = DiagramView::around("ventas", "pedidos");
        assert_eq!(view(ObjectKind::Table, &["ventas", "pedidos"]), Some(table));
        assert_eq!(view(ObjectKind::View, &["ventas", "resumen"]), None);
    }

    #[test]
    fn only_unusual_names_are_quoted() {
        assert_eq!(identifier_for_sql("total_2", '"'), "total_2");
        for name in ["Total", "fecha alta", "2x", "año"] {
            assert_eq!(identifier_for_sql(name, '"'), format!("\"{name}\""));
        }
    }
}
