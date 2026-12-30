//! Entity-relationship diagram. It shows a database, and prepares changes to it.

mod canvas;
mod cards;
mod edit_bar;
mod export;
mod input;
mod keyboard;
mod linking;
mod links;
mod look;
mod marks;
mod minimap;
mod notice;
mod panel;
mod refresh_dialog;
mod review;
mod toolbar;
mod view_bar;

pub use export::save_design_script;
pub use refresh_dialog::render_refresh_dialog;
pub use review::Target;

use crate::app::DbCraftApp;
use crate::state::{DiagramState, DiagramView, Level};
use crate::theme::{self, Palette};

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
    /// The panel has the width that the user wants.
    PanelResized,
    /// A table was dropped in another place.
    Moved(usize),
    StartEditing,
    StopEditing,
    CloseReview,
    SaveScript,
    ApplyDesign,
    InterruptDesign,
    /// Read the database again with the changes over it.
    RefreshKeeping,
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
    let pressed = |held, key| ctx.input_mut(|i| i.consume_key(held, key));
    if pressed(egui::Modifiers::COMMAND, egui::Key::W) {
        app.request_close_diagram(ctx);
    } else if pressed(egui::Modifiers::CTRL, egui::Key::Tab) {
        diagram.visible = false;
        app.focus_editor = true;
    } else {
        keyboard::handle_page(diagram, ctx);
    }
}

pub fn render_diagram_view(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    app.show_late_read();
    let can_refresh = app.can_refresh_diagram();
    let target = app.migration_target();
    let Some(diagram) = visible_diagram(app) else {
        return;
    };
    let request = render(diagram, ui, p, can_refresh, &target);
    if let Some(warning) = diagram.warning.take() {
        app.messages.notify(Level::Warning, warning);
    }
    match request {
        Some(Request::SetView(view)) => app.set_diagram_view(view),
        Some(Request::DrawAll) => app.draw_diagram(true),
        Some(Request::Rearrange) => app.rearrange_diagram(),
        Some(Request::Refresh) => app.refresh_diagram(),
        Some(Request::CancelRead) => app.abandon_diagram_read(),
        Some(Request::PanelResized) => app.remember_diagram_panel(),
        Some(Request::ToggleMinimap) => app.toggle_minimap(),
        Some(Request::Moved(table)) => app.save_diagram_position(table),
        Some(Request::SaveSvg) => export::save_svg(app, p),
        Some(Request::SaveMermaid) => export::save_mermaid(app),
        Some(Request::CopyMermaid) => export::copy_mermaid(app, ui.ctx()),
        Some(Request::StartEditing) => app.start_design(),
        Some(Request::StopEditing) => app.request_stop_design(ui.ctx()),
        Some(Request::CloseReview) => app.close_review(),
        Some(Request::SaveScript) => export::save_script(app),
        Some(Request::ApplyDesign) => app.apply_design(),
        Some(Request::InterruptDesign) => app.interrupt_design(),
        Some(Request::RefreshKeeping) => app.refresh_keeping_changes(),
        None => {}
    }
    app.follow_review();
}

/// The whole view. It does not need the rest of the app, so it can be tested and measured alone.
fn render(
    diagram: &mut DiagramState,
    ui: &mut egui::Ui,
    p: &Palette,
    can_refresh: bool,
    target: &Target,
) -> Option<Request> {
    diagram.poll();
    let mut request = toolbar::render(diagram, ui, p);
    request = view_bar::render(diagram, ui, p, can_refresh).or(request);
    request = edit_bar::render(diagram, ui, p).or(request);
    theme::hairline(ui, p.border_subtle);

    let mut rect = ui.available_rect_before_wrap();
    if let Some(editing) = diagram.editing.as_mut().filter(|e| e.shows_page()) {
        return review::render(editing, ui, p, rect, target).or(request);
    }
    if diagram.editing.is_some() && diagram.scene.is_some() {
        let (whole, mut side) = (rect, rect);
        let width = panel::width(diagram, rect);
        side.min.x = (rect.right() - width).max(rect.left());
        rect.max.x = side.left();
        panel::render(diagram, ui, p, side);
        if panel::resize(diagram, ui, p, whole) {
            request = Some(Request::PanelResized);
        }
        ui.set_max_width(rect.width());
    }
    diagram.canvas = dbcraft_diagram::Point::new(rect.width(), rect.height());
    if !notice::render(diagram, ui, p, rect, can_refresh, &mut request) {
        request = canvas::render(diagram, ui, p, rect).or(request);
    }
    request
}

#[cfg(test)]
mod editing_measure;
#[cfg(test)]
mod editing_tests;
#[cfg(test)]
mod key_tests;
#[cfg(test)]
mod tests;
