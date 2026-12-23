use dbcraft_design::Edit;
use dbcraft_diagram::{metrics, DiagramScene, Point};
use egui::{Color32, Mesh, Rect, Sense, Shape, Ui, Vec2};

use super::look::{Detail, Look};
use super::{cards, input, linking, links, minimap, Request};
use crate::state::{Camera, DiagramState, DiagramView, Field};
use crate::theme::Palette;
use crate::views::count;

/// What stands out because of the selected table.
#[derive(Default)]
pub struct Highlight {
    pub selected: Option<usize>,
    /// Whether what has nothing to do with it is dimmed.
    pub dims: bool,
    /// Table that the view is about.
    pub focus: Option<usize>,
    /// Relations of the selected table, ascending.
    pub relations: Vec<usize>,
    /// The selected table and the ones related to it.
    pub tables: Vec<usize>,
    /// Columns that take part in those relations.
    pub columns: Vec<(usize, usize)>,
}

impl Highlight {
    fn of(scene: &DiagramScene, selected: Option<usize>) -> Self {
        let mut this = Self {
            selected,
            ..Self::default()
        };
        let Some(table) = selected else {
            return this;
        };
        this.tables.push(table);
        for (i, relation) in scene.relations_of(table) {
            this.relations.push(i);
            this.tables.extend([relation.source, relation.target]);
            let source = relation
                .source_columns
                .iter()
                .map(|&c| (relation.source, c));
            let target = relation
                .target_columns
                .iter()
                .map(|&c| (relation.target, c));
            this.columns.extend(source.chain(target));
        }
        this
    }

    pub fn fades_table(&self, table: usize) -> bool {
        self.dims && self.selected.is_some() && !self.tables.contains(&table)
    }

    pub fn fades_relation(&self, relation: usize) -> bool {
        self.dims && self.selected.is_some() && self.relations.binary_search(&relation).is_err()
    }
}

pub fn render(diagram: &mut DiagramState, ui: &mut Ui, p: &Palette, rect: Rect) -> Option<Request> {
    let size = Point::new(rect.width(), rect.height());
    let response = ui.allocate_rect(rect, Sense::click_and_drag());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Other, true, description(diagram))
    });

    if std::mem::take(&mut diagram.fit_pending) {
        if let Some(scene) = &diagram.scene {
            diagram.camera = Camera::fitting(scene.bounds(), size);
            diagram.stop_flight();
        }
    }
    let moved = input::handle(diagram, ui, &response, rect).map(Request::Moved);
    let now = ui.input(|i| i.time);
    if diagram.advance_flight(now, size) {
        ui.ctx().request_repaint();
    }

    let scene = diagram.scene.as_ref()?;
    let look = Look::new(p, diagram.camera, rect.min);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, p.bg_canvas);
    paint_dots(&painter, &look, rect);

    let highlight = Highlight {
        focus: diagram.focus,
        // While editing, any other table may be the next one to change or to link to.
        dims: diagram.editing.is_none(),
        ..Highlight::of(scene, diagram.selected)
    };
    let visible = diagram.camera.visible(size);
    // The end marks stick out of their line.
    let relations = scene.relations_in(visible.expanded(8.0));
    // What has to do with the selection goes last, over everything it may run across.
    let (faded_relations, relations): (Vec<usize>, Vec<usize>) = relations
        .into_iter()
        .partition(|&r| highlight.fades_relation(r));
    let (faded_tables, tables): (Vec<usize>, Vec<usize>) = scene
        .tables_in(visible)
        .into_iter()
        .partition(|&t| highlight.fades_table(t));
    for (relations, tables, faded) in [
        (faded_relations, faded_tables, true),
        (relations, tables, false),
    ] {
        links::paint(&painter, &look, scene, &highlight, &relations, faded);
        cards::paint_all(ui, &painter, &look, scene, &highlight, &tables);
    }
    if diagram.editing.is_some() {
        let pointer = response.hover_pos().or(response.interact_pointer_pos());
        linking::paint(&painter, &look, diagram, pointer);
    }

    if diagram.minimap {
        minimap::render(diagram, ui, p, rect);
    }
    let request = context_menu(diagram, &response).or(moved);
    if diagram.drag.is_none() && !response.context_menu_opened() {
        show_tooltip(diagram, response, rect);
    }
    request
}

/// What a screen reader says about the canvas.
fn description(diagram: &DiagramState) -> String {
    let scene = diagram.scene.as_ref();
    let table = scene.and_then(|s| s.graph().tables.get(diagram.selected?));
    match table {
        Some(table) => format!(
            "Diagrama de tablas. Seleccionada: {}, con {}",
            table.name,
            count(table.columns.len(), "columna")
        ),
        None => "Diagrama de tablas. Las flechas eligen una tabla".to_string(),
    }
}

fn context_menu(diagram: &mut DiagramState, response: &egui::Response) -> Option<Request> {
    if diagram.editing.is_some() {
        editing_menu(diagram, response);
        return None;
    }
    let mut request = None;
    let key = diagram.menu_table.and_then(|table| diagram.key(table))?;
    response.context_menu(|ui| {
        if ui.button("Ver esta tabla y sus vecinas").clicked() {
            request = Some(Request::SetView(DiagramView::Around {
                table: key.clone(),
                levels: 1,
            }));
            ui.close_menu();
        }
        if ui.button("Copiar nombre").clicked() {
            ui.ctx().copy_text(key.name.clone());
            ui.close_menu();
        }
    });
    request
}

fn editing_menu(diagram: &mut DiagramState, response: &egui::Response) {
    let at = diagram.menu_at;
    let menu = diagram.menu_table.filter(|&t| !diagram.is_removed(t));
    let table = menu.and_then(|t| diagram.drawn_table(t)).cloned();
    let row = menu.and(diagram.menu_row);
    let column = row
        .and_then(|(t, row)| diagram.drawn_column(t, row))
        .cloned();
    response.context_menu(|ui| {
        let item = |ui: &mut Ui, text: String| {
            let clicked = ui.button(text).clicked();
            if clicked {
                ui.close_menu();
            }
            clicked
        };
        if let Some(column) = &column {
            if item(ui, format!("Editar la columna «{}»", column.name)) {
                diagram.focus_field(Field::ColumnName(column.id.clone()));
            }
            if item(ui, format!("Eliminar la columna «{}»", column.name)) {
                diagram.edit(&Edit::DropColumn(column.id.clone()));
            }
            ui.separator();
        }
        if let Some(table) = &table {
            if item(ui, "Añadir columna".to_string()) {
                diagram.add_column(&table.id);
            }
            if item(ui, format!("Renombrar «{}»", table.name.name)) {
                diagram.focus_field(Field::TableName(table.id.clone()));
            }
            if item(ui, format!("Eliminar «{}»", table.name.name)) {
                diagram.edit(&Edit::DropTable(table.id.clone()));
            }
            ui.separator();
        }
        if item(ui, "Nueva tabla aquí".to_string()) {
            diagram.create_table(at);
        }
    });
}

/// Faint grid of dots that moves with the diagram, so panning over an empty area is noticeable.
fn paint_dots(painter: &egui::Painter, look: &Look<'_>, rect: Rect) {
    let mut step = look.size(32.0);
    while step < 26.0 {
        step *= 2.0;
    }
    let color = look.p.text_muted.lerp_to_gamma(look.p.bg_canvas, 0.78);
    let start = |corner: f32, origin: f32| corner - look.size(origin).rem_euclid(step);
    let mut mesh = Mesh::default();
    let mut y = start(rect.top(), look.camera.origin.y);
    while y < rect.bottom() {
        let mut x = start(rect.left(), look.camera.origin.x);
        while x < rect.right() {
            let dot = Rect::from_center_size(egui::pos2(x, y), Vec2::splat(1.2));
            mesh.add_colored_rect(dot, color);
            x += step;
        }
        y += step;
    }
    painter.add(Shape::mesh(mesh));
}

/// Full names and types, which on the canvas may be cut or not shown at all.
fn show_tooltip(diagram: &DiagramState, response: egui::Response, rect: Rect) {
    let (Some(scene), Some(pointer)) = (&diagram.scene, response.hover_pos()) else {
        return;
    };
    let local = pointer - rect.min;
    let point = diagram.camera.to_world(Point::new(local.x, local.y));
    let Some(index) = scene.table_at(point) else {
        return;
    };
    let table = &scene.graph().tables[index];
    let zoomed_out = Look::new(&Palette::dark(), diagram.camera, rect.min).detail == Detail::Names;
    let row =
        (point.y - scene.table_rects()[index].min.y - metrics::HEADER_HEIGHT) / metrics::ROW_HEIGHT;
    let column = table
        .columns
        .get(row.max(0.0) as usize)
        .filter(|_| row >= 0.0 && !zoomed_out);
    let text = match column {
        Some(column) => {
            let marks = [
                (column.primary_key, "clave primaria"),
                (column.foreign_key, "clave foránea"),
                (column.unique, "único"),
                (column.nullable, "admite NULL"),
            ];
            let marks = marks.iter().filter(|m| m.0).map(|m| format!(" · {}", m.1));
            let marks: String = marks.collect();
            format!("{}  {}{marks}", column.name, column.data_type)
        }
        None => table.qualified_name(),
    };
    response.on_hover_text_at_pointer(egui::RichText::new(text).color(Color32::PLACEHOLDER));
}
