use std::ops::Range;

use egui::{Color32, Galley, Key, Margin, Modifiers, Pos2, Rect, RichText, TextEdit};

use crate::app::DbCraftApp;
use crate::state::find::Match;
use crate::theme::{self, exact_text, Icon, Palette};

pub const ROW_HEIGHT: f32 = 32.0;
const FIELD_WIDTH: f32 = 220.0;

enum FindAction {
    Next,
    Previous,
    Replace,
    ReplaceAll,
    Close,
}

pub fn has_focus(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.has_focus(query_id()) || m.has_focus(replacement_id()))
}

pub fn query_id() -> egui::Id {
    egui::Id::unique("find_query")
}

fn replacement_id() -> egui::Id {
    egui::Id::unique("find_replacement")
}

/// Height the bar takes from the editor.
pub fn height(app: &DbCraftApp) -> f32 {
    match (app.find.open, app.find.replacing) {
        (false, _) => 0.0,
        (true, false) => ROW_HEIGHT,
        (true, true) => ROW_HEIGHT * 2.0,
    }
}

/// Search and replace over the active console.
pub fn render_find_bar(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let Some(tab) = app.tabs.get(app.active_tab_idx) else {
        return;
    };
    let selection = tab.valid_selection();
    let mut action = None;
    if has_focus(ui.ctx()) {
        action = take_keys(ui);
    }
    // egui takes the focus away on Escape before anything is drawn, so it cannot be asked for.
    if !app.dialog_open() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        action = Some(FindAction::Close);
    }
    let previous_query = (app.find.query.clone(), app.find.match_case);
    let focus = std::mem::take(&mut app.find.focus);
    let (id, revision) = (tab.id, tab.revision);
    app.find.refresh(id, revision, &tab.sql);

    row(ui, p, |ui| {
        let mut exact = exact_text::line();
        let query = TextEdit::singleline(&mut app.find.query)
            .layouter(&mut exact)
            .id(query_id())
            .hint_text(theme::placeholder("Buscar", p))
            .margin(theme::FIELD_MARGIN)
            .desired_width(FIELD_WIDTH + 8.0);
        let response = ui.add(query);
        if focus {
            response.request_focus();
        }
        ui.toggle_value(&mut app.find.match_case, "Aa")
            .on_hover_text("Distinguir mayúsculas y minúsculas");

        let total = app.find.matches().len();
        let some = total > 0;
        let status = match app.find.current(&selection) {
            _ if app.find.query.is_empty() => String::new(),
            _ if !some => "Sin resultados".to_string(),
            Some(i) => format!("{} de {total}", i + 1),
            None => format!("{total} en total"),
        };
        if theme::ghost_button(ui, p, "Anterior", None, some)
            .on_hover_text("Mayús+Enter")
            .clicked()
        {
            action = Some(FindAction::Previous);
        }
        if theme::ghost_button(ui, p, "Siguiente", None, some)
            .on_hover_text("Enter")
            .clicked()
        {
            action = Some(FindAction::Next);
        }
        ui.label(RichText::new(status).color(p.text_secondary).size(12.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let close =
                theme::icon_button(ui, p, Icon::Close, p.text_secondary, "Cerrar (Esc)", true);
            if close.clicked() {
                action = Some(FindAction::Close);
            }
        });
    });

    if app.find.replacing {
        row(ui, p, |ui| {
            ui.add(
                TextEdit::singleline(&mut app.find.replacement)
                    .layouter(&mut exact_text::line())
                    .id(replacement_id())
                    .hint_text(theme::placeholder("Reemplazar por", p))
                    .margin(theme::FIELD_MARGIN)
                    .desired_width(FIELD_WIDTH + 8.0),
            );
            let some = !app.find.matches().is_empty();
            if theme::ghost_button(ui, p, "Reemplazar", None, some).clicked() {
                action = Some(FindAction::Replace);
            }
            if theme::ghost_button(ui, p, "Reemplazar todo", None, some).clicked() {
                action = Some(FindAction::ReplaceAll);
            }
        });
    }

    if (&app.find.query, app.find.match_case) != (&previous_query.0, previous_query.1) {
        // Goes to the first match from where the search started, as it is being typed.
        if let Some(tab) = app.tabs.get(app.active_tab_idx) {
            app.find.refresh(id, revision, &tab.sql);
        }
        let from = selection.start..selection.start;
        if let Some(found) = app.find.next(&from, false) {
            app.select_in_active_tab(found);
        }
    }
    if let Some(action) = action {
        apply(app, action, &selection);
    }
}

fn row(ui: &mut egui::Ui, p: &Palette, content: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(p.bg_panel)
        .inner_margin(Margin::symmetric(10, 2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ROW_HEIGHT - 4.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                content(ui);
            });
        });
}

fn take_keys(ui: &egui::Ui) -> Option<FindAction> {
    let replacing = ui.memory(|m| m.has_focus(replacement_id()));
    ui.input_mut(|i| {
        if i.consume_key(Modifiers::SHIFT, Key::Enter) {
            Some(FindAction::Previous)
        } else if i.consume_key(Modifiers::NONE, Key::Enter) {
            Some(if replacing {
                FindAction::Replace
            } else {
                FindAction::Next
            })
        } else {
            None
        }
    })
}

fn apply(app: &mut DbCraftApp, action: FindAction, selection: &Range<usize>) {
    match action {
        FindAction::Next | FindAction::Previous => {
            let backwards = matches!(action, FindAction::Previous);
            if let Some(found) = app.find.next(selection, backwards) {
                app.select_in_active_tab(found);
            }
        }
        FindAction::Replace => {
            let Some(tab) = app.tabs.get(app.active_tab_idx) else {
                return;
            };
            let edited = app.find.replace_current(&tab.sql, selection);
            app.edit_active_tab(edited);
            if let Some(tab) = app.tabs.get(app.active_tab_idx) {
                app.find.refresh(tab.id, tab.revision, &tab.sql);
                if let Some(found) = app.find.next(&tab.selection.clone(), false) {
                    app.select_in_active_tab(found);
                }
            }
        }
        FindAction::ReplaceAll => {
            let Some(tab) = app.tabs.get(app.active_tab_idx) else {
                return;
            };
            let edited = app.find.replace_all(&tab.sql);
            app.edit_active_tab(edited);
        }
        FindAction::Close => {
            app.find.open = false;
            app.focus_active_editor();
        }
    }
}

/// Marks the matches on the rows that are on screen.
pub fn paint_matches(
    ui: &egui::Ui,
    p: &Palette,
    galley: &Galley,
    origin: Pos2,
    matches: &[Match],
    current: Option<usize>,
) {
    let clip = ui.clip_rect();
    let mut row_start = 0;
    for row in &galley.rows {
        let row_end = row_start + row.char_count_excluding_newline().0;
        let rect = row.rect().translate(origin.to_vec2());
        if rect.top() > clip.bottom() {
            break;
        }
        if rect.bottom() >= clip.top() {
            let first = matches.partition_point(|m| m.chars.end <= row_start);
            for (i, found) in matches.iter().enumerate().skip(first) {
                if found.chars.start >= row_end {
                    break;
                }
                let from = found.chars.start.max(row_start) - row_start;
                let to = found.chars.end.min(row_end) - row_start;
                let mark = Rect::from_x_y_ranges(
                    origin.x + row.x_offset(from.into())..=origin.x + row.x_offset(to.into()),
                    rect.y_range(),
                );
                let color = if current == Some(i) {
                    p.accent
                } else {
                    p.warning
                };
                ui.painter().rect_filled(mark, 2.0, translucent(color));
            }
        }
        row_start = row_end + usize::from(row.ends_with_newline);
    }
}

/// Drawn over the text, which has to stay readable.
fn translucent(color: Color32) -> Color32 {
    color.gamma_multiply(0.35)
}
