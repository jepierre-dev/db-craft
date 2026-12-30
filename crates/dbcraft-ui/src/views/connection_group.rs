//! A folder of connections: its header, which folds it, and what is inside.
use egui::collapsing_header::{paint_default_icon, CollapsingState};
use egui::{pos2, vec2, Color32, CornerRadius, FontId, Id, Rect, Sense, Ui};

use crate::theme::{self, Palette};

const HEIGHT: f32 = 22.0;

pub struct Header<'a> {
    /// Folding is remembered under it while the application is open.
    pub id: Id,
    pub title: &'a str,
    /// At the right, always whole: what has to be seen also when it is folded.
    pub detail: Option<(&'a str, Color32)>,
    pub starts_open: bool,
}

pub fn show(ui: &mut Ui, p: &Palette, header: Header, body: impl FnOnce(&mut Ui)) {
    let Header {
        id,
        title,
        detail,
        starts_open,
    } = header;
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, starts_open);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), HEIGHT));
    let response = ui.interact(rect, id, Sense::click());
    if theme::clicked_once(&response) {
        state.toggle(ui);
    }
    if response.hovered() {
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(4), p.bg_hover);
    }
    let icon = Rect::from_center_size(pos2(rect.left() + 9.0, rect.center().y), vec2(10.0, 10.0));
    let openness = state.openness(ui.ctx());
    paint_default_icon(ui, openness, &response.clone().with_new_rect(icon));

    let mut right = rect.right() - 4.0;
    let mut name = title.to_string();
    if let Some((text, color)) = detail {
        let font = FontId::proportional(11.5);
        let galley = ui.painter().layout_no_wrap(text.to_string(), font, color);
        right -= galley.size().x;
        let at = pos2(right, rect.center().y - galley.size().y * 0.5);
        ui.painter().galley(at, galley, color);
        right -= 8.0;
        name = format!("{title}, {text}");
    }
    let left = rect.left() + 18.0;
    let font = FontId::proportional(12.0);
    let galley = theme::elided(ui, title, font, p.text_secondary, right - left);
    let is_cut = galley.elided;
    let at = pos2(left, rect.center().y - galley.size().y * 0.5);
    ui.painter().galley(at, galley, p.text_secondary);

    theme::as_button(ui, p, &response, true, &name);
    let is_open = state.is_open();
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_expanded(is_open));
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if is_cut {
        response.on_hover_text(title);
    }
    state.show_body_unindented(ui, body);
}
