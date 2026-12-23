//! Entity-relationship diagram. It only shows: nothing here writes to a database.

mod canvas;
mod cards;
mod export;
mod input;
mod links;
mod look;
mod minimap;
mod toolbar;

use dbcraft_diagram::DiagramGraph;
use egui::{Align2, FontId};

use crate::app::DbCraftApp;
use crate::state::DiagramState;
use crate::theme::{self, Palette};

/// What the user asked for and the diagram cannot do on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    SaveSvg,
    SaveMermaid,
    CopyMermaid,
}

/// Opens a diagram in front of the consoles, in place of the previous one.
pub fn open_diagram(
    app: &mut DbCraftApp,
    ctx: &egui::Context,
    title: impl Into<String>,
    graph: DiagramGraph,
) {
    app.diagram = Some(DiagramState::open(title, graph, wake(ctx)));
}

/// `None` if there is no diagram or a console is in front of it.
pub fn visible_diagram(app: &mut DbCraftApp) -> Option<&mut DiagramState> {
    app.diagram.as_mut().filter(|d| d.visible)
}

/// `Ctrl+W` and `Ctrl+Tab` act on what is in front, so they must be taken before the consoles.
pub fn handle_shortcuts(app: &mut DbCraftApp, ctx: &egui::Context) {
    if app.dialog_open() {
        return;
    }
    let Some(diagram) = visible_diagram(app) else {
        return;
    };
    let pressed = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, key));
    if pressed(egui::Key::W) {
        app.diagram = None;
    } else if pressed(egui::Key::Tab) {
        diagram.visible = false;
        app.focus_editor = true;
    }
}

pub fn render_diagram_view(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let Some(diagram) = visible_diagram(app) else {
        return;
    };
    if let Some(request) = render(diagram, ui, p) {
        export::run(app, ui.ctx(), p, request);
    }
}

/// The whole view. It does not need the rest of the app, so it can be tested and measured alone.
fn render(diagram: &mut DiagramState, ui: &mut egui::Ui, p: &Palette) -> Option<Request> {
    diagram.poll();
    let request = toolbar::render(diagram, ui, p);
    theme::hairline(ui, p.border_subtle);

    let rect = ui.available_rect_before_wrap();
    let notice = match &diagram.scene {
        Some(scene) if scene.graph().tables.is_empty() => Some("No hay tablas que mostrar."),
        Some(_) => None,
        None if diagram.failed => {
            Some("No se pudo ordenar el diagrama. Ciérralo y vuelve a abrirlo.")
        }
        None => Some("Ordenando las tablas..."),
    };
    if let Some(text) = notice {
        let font = FontId::proportional(13.0);
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            text,
            font,
            p.text_muted,
        );
        ui.allocate_rect(rect, egui::Sense::hover());
    } else {
        canvas::render(diagram, ui, p, rect);
    }
    request
}

fn wake(ctx: &egui::Context) -> impl FnOnce() + Send + 'static {
    let ctx = ctx.clone();
    move || ctx.request_repaint()
}

#[cfg(test)]
mod tests;
