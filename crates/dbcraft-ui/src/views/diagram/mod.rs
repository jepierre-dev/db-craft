//! Entity-relationship diagram. It only shows: nothing here writes to a database.

mod canvas;
mod cards;
mod export;
mod input;
mod links;
mod look;
mod minimap;
mod notice;
mod toolbar;
mod view_bar;

use crate::app::DbCraftApp;
use crate::state::{DiagramState, DiagramView, Level};
use crate::theme::{self, Palette};

/// Height of the two bars over the canvas.
const BARS_HEIGHT: f32 = 34.0 + 30.0 + 1.0;

/// What the user asked for and the diagram cannot do on its own.
#[derive(Clone, Debug, PartialEq)]
enum Request {
    SaveSvg,
    SaveMermaid,
    CopyMermaid,
    SetView(DiagramView),
    DrawAll,
    Rearrange,
    Refresh,
    CancelRead,
    ToggleMinimap,
    /// A table was dropped in another place.
    Moved(usize),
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
        app.close_diagram();
    } else if pressed(egui::Key::Tab) {
        diagram.visible = false;
        app.focus_editor = true;
    }
}

pub fn render_diagram_view(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let can_refresh = app.can_refresh_diagram();
    let Some(diagram) = visible_diagram(app) else {
        return;
    };
    let request = render(diagram, ui, p, can_refresh);
    if let Some(warning) = diagram.warning.take() {
        app.messages.notify(Level::Warning, warning);
    }
    match request {
        Some(Request::SetView(view)) => app.set_diagram_view(view),
        Some(Request::DrawAll) => app.draw_diagram(true),
        Some(Request::Rearrange) => app.rearrange_diagram(),
        Some(Request::Refresh) => app.refresh_diagram(),
        Some(Request::CancelRead) => app.abandon_diagram_read(),
        Some(Request::ToggleMinimap) => app.toggle_minimap(),
        Some(Request::Moved(table)) => app.save_diagram_position(table),
        Some(Request::SaveSvg) => export::save_svg(app, p),
        Some(Request::SaveMermaid) => export::save_mermaid(app),
        Some(Request::CopyMermaid) => export::copy_mermaid(app, ui.ctx()),
        None => {}
    }
}

/// The whole view. It does not need the rest of the app, so it can be tested and measured alone.
fn render(
    diagram: &mut DiagramState,
    ui: &mut egui::Ui,
    p: &Palette,
    can_refresh: bool,
) -> Option<Request> {
    diagram.poll();
    let mut request = toolbar::render(diagram, ui, p);
    request = view_bar::render(diagram, ui, p, can_refresh).or(request);
    theme::hairline(ui, p.border_subtle);

    let rect = ui.available_rect_before_wrap();
    if !notice::render(diagram, ui, p, rect, can_refresh, &mut request) {
        request = canvas::render(diagram, ui, p, rect).or(request);
    }
    request
}

#[cfg(test)]
mod tests;
