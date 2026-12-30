use std::ops::Range;

use egui::text::{CCursor, LayoutJob};
use egui::{FontId, Galley, Margin, Pos2, Rect, Sense, Stroke, TextEdit, Vec2};

use crate::app::editing::{editor_id, EditorCommand};
use crate::app::undo_memory::limit_undo;
use crate::app::DbCraftApp;
use crate::state::completion::Typed;
use crate::state::text_edit::{byte_offset, char_range, line_and_column};
use crate::state::{CompletedField, RunScope};
use crate::theme::{self, exact_text, sql_highlight, Palette};
use crate::views::completion_field::{self, Written};
use crate::views::editor_input::{self, EditorAction};
use crate::views::find_bar;

/// SQL editor with line numbers and a mark over the statement `Ctrl+Enter` would run. A large text
/// goes without colors nor mark, which would be worked out again on every frame.
pub fn render_sql_editor(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette, height: f32) {
    let can_run =
        app.active_connection.is_some() && app.active_tab().is_some_and(|t| !t.is_running());
    let (mut action, typed) = take_input(app, ui);
    let completes = !app.dialog_open();
    let engine = app.active_engine();
    if let Some(EditorAction::Edit(command)) = action {
        // Before drawing, so the change is already in this frame.
        app.run_editor_command(command);
        action = None;
    }
    if let Some(EditorAction::Find { replace }) = action {
        open_find(app, replace);
        action = None;
    }
    let height = height - find_bar::height(app);
    if app.find.open {
        find_bar::render_find_bar(app, ui, p);
    }

    let focus_editor = std::mem::take(&mut app.focus_editor);
    let reveal_cursor = std::mem::take(&mut app.reveal_cursor);
    let (find, completion) = (&app.find, &mut app.completion);
    let Some(tab) = app.tabs.get_mut(app.active_tab_idx) else {
        return;
    };
    let editor_id = editor_id(tab.id);
    limit_undo(ui.ctx(), tab.id, &tab.sql);
    let large = tab.large;

    egui::Frame::new()
        .fill(p.bg_canvas)
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            let inner_height = (height - 16.0).max(80.0);
            egui::ScrollArea::vertical()
                .id_salt(("sql_editor_scroll", tab.id))
                .auto_shrink([false, false])
                .max_height(inner_height)
                // Each letter asks to see the cursor, and egui adds up the movements that are not
                // over: the cursor ended out of sight.
                .animated(false)
                .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        let font_id = FontId::monospace(14.0);
                        let lines = tab.sql.split('\n').count();
                        let digits = lines.to_string().len().max(2) as f32;
                        let gutter_size = Vec2::new(digits * 8.6 + 16.0, inner_height - 4.0);
                        let (gutter, _) = ui.allocate_exact_size(gutter_size, Sense::hover());

                        let mut layouter =
                            |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
                                let font = font_id.clone();
                                let job = if large {
                                    LayoutJob::simple(
                                        text.as_str().to_owned(),
                                        font,
                                        p.text_primary,
                                        wrap_width,
                                    )
                                } else {
                                    sql_highlight::highlight_sql(text.as_str(), font, p, wrap_width)
                                };
                                exact_text::layout(ui, job)
                            };
                        let width = ui.available_width();
                        let output = TextEdit::multiline(&mut tab.sql)
                            .id(editor_id)
                            .frame(theme::bare_text())
                            .font(font_id.clone())
                            .lock_focus(true)
                            .desired_width(width)
                            .min_size(Vec2::new(width, inner_height - 4.0))
                            .hint_text(theme::placeholder("SELECT * FROM ...", p))
                            .layouter(&mut layouter)
                            .show(ui);

                        if output.response.changed() {
                            tab.touch();
                        }
                        if focus_editor {
                            output.response.request_focus();
                        }
                        if let Some(range) = output.cursor_range {
                            let [from, to] = range.sorted_cursors();
                            tab.selection = byte_offset(&tab.sql, from.index.0)
                                ..byte_offset(&tab.sql, to.index.0);
                            tab.cursor = byte_offset(&tab.sql, range.primary.index.0);
                        }
                        tab.cursor_is_sure = exact_text::is_exact(&output.galley);
                        (tab.cursor_line, tab.cursor_col) = line_and_column(&tab.sql, tab.cursor);

                        if completes {
                            let written = Written {
                                field: CompletedField::Editor(tab.id),
                                text: &tab.sql,
                                version: tab.revision,
                                selection: if tab.selection.is_empty() {
                                    tab.cursor..tab.cursor
                                } else {
                                    tab.selection.clone()
                                },
                            };
                            let word = (&*output.galley, output.galley_pos);
                            let response = &output.response;
                            completion_field::after(
                                ui, completion, response, &written, typed, word,
                            );
                        }

                        if reveal_cursor {
                            let cursor = CCursor::new(char_range(&tab.sql, 0..tab.cursor).end);
                            let rect = output.galley.pos_from_cursor(cursor);
                            ui.scroll_to_rect(
                                rect.translate(output.galley_pos.to_vec2()).expand(4.0),
                                None,
                            );
                        }
                        if find.open {
                            find_bar::paint_matches(
                                ui,
                                p,
                                &output.galley,
                                output.galley_pos,
                                find.matches(),
                                find.current(&tab.selection),
                            );
                        }

                        paint_gutter(
                            ui,
                            p,
                            gutter,
                            &output.galley,
                            output.galley_pos,
                            tab.cursor_line,
                            (!large && tab.cursor_is_sure)
                                .then(|| tab.current_statement(engine))
                                .flatten()
                                .filter(|r| r.len() < tab.sql.trim().len())
                                .map(|r| char_range(&tab.sql, r)),
                        );

                        output.response.context_menu(|ui| {
                            let ctx = ui.ctx().clone();
                            let keys = |text| theme::keys(&ctx, text);
                            ui.add_enabled_ui(can_run, |ui| {
                                if ui.button(keys("Ejecutar sentencia (Ctrl+Enter)")).clicked() {
                                    action = Some(EditorAction::Run(RunScope::Current));
                                    ui.close();
                                }
                                if ui
                                    .button(keys("Ejecutar todo (Ctrl+Mayús+Enter)"))
                                    .clicked()
                                {
                                    action = Some(EditorAction::Run(RunScope::All));
                                    ui.close();
                                }
                                if ui.button("Ver plan (EXPLAIN)").clicked() {
                                    action = Some(EditorAction::Explain);
                                    ui.close();
                                }
                            });
                            ui.separator();
                            for (label, command) in [
                                ("Formatear (Ctrl+Alt+L)", EditorCommand::Format),
                                ("Comentar línea (Ctrl+/)", EditorCommand::ToggleComment),
                                ("Duplicar línea (Ctrl+D)", EditorCommand::Duplicate),
                            ] {
                                if ui.button(keys(label)).clicked() {
                                    action = Some(EditorAction::Edit(command));
                                    ui.close();
                                }
                            }
                            if ui.button(keys("Buscar (Ctrl+F)")).clicked() {
                                action = Some(EditorAction::Find { replace: false });
                                ui.close();
                            }
                            ui.separator();
                            if ui.button("Copiar todo el SQL").clicked() {
                                ui.ctx().copy_text(tab.sql.clone());
                                ui.close();
                            }
                        });
                    });
                });
        });

    match action {
        Some(EditorAction::Run(scope)) => app.run_active_tab(scope),
        Some(EditorAction::Explain) => app.explain_active_tab(),
        Some(EditorAction::Edit(command)) => app.run_editor_command(command),
        Some(EditorAction::Find { replace }) => open_find(app, replace),
        None => {}
    }
}

/// Handles what is typed before the text box does, and tells what will reach it.
fn take_input(app: &mut DbCraftApp, ui: &egui::Ui) -> (Option<EditorAction>, Typed) {
    if app.dialog_open() {
        return (None, Typed::Nothing);
    }
    let Some(tab) = app.tabs.get_mut(app.active_tab_idx) else {
        return (None, Typed::Nothing);
    };
    let focused = ui.memory(|m| m.focused());
    let in_editor = focused == Some(editor_id(tab.id));
    if in_editor || focused.is_none() || find_bar::has_focus(ui.ctx()) {
        if let Some(action) = editor_input::take_find_shortcut(ui) {
            return (Some(action), Typed::Nothing);
        }
    }
    if !in_editor {
        return (None, Typed::Nothing);
    }
    if let Some(action) = editor_input::take_shortcut(ui) {
        app.completion.close();
        return (Some(action), Typed::Nothing);
    }
    let field = CompletedField::Editor(tab.id);
    let (accepted, typed) = completion_field::before(ui, &mut app.completion, app.find.open);
    if let Some(accepted) = accepted {
        app.accept_completion(field, accepted);
    }
    if let Some(tab) = app.tabs.get_mut(app.active_tab_idx) {
        editor_input::pair_as_typed(ui, tab);
    }
    (None, typed)
}

fn open_find(app: &mut DbCraftApp, replace: bool) {
    if let Some(tab) = app.tabs.get(app.active_tab_idx) {
        let selected = tab.sql.get(tab.selection.clone()).unwrap_or_default();
        app.find.show(replace, selected);
    }
}

/// Numbers follow the laid out rows, so they stay aligned when a long line wraps.
fn paint_gutter(
    ui: &egui::Ui,
    p: &Palette,
    gutter: Rect,
    galley: &Galley,
    galley_pos: Pos2,
    cursor_line: usize,
    statement: Option<Range<usize>>,
) {
    let painter = ui.painter();
    let right = gutter.right() - 10.0;
    let mut line = 1;
    let mut starts_line = true;
    let clip = ui.clip_rect();
    for row in &galley.rows {
        let top = galley_pos.y + row.rect().top();
        if top > clip.bottom() {
            break;
        }
        // Only what is on screen is painted: a long script has thousands of numbers.
        let visible = galley_pos.y + row.rect().bottom() >= clip.top();
        if starts_line && visible {
            let color = if line == cursor_line {
                p.text_primary
            } else {
                p.text_muted
            };
            painter.text(
                Pos2::new(right, top),
                egui::Align2::RIGHT_TOP,
                line.to_string(),
                FontId::monospace(14.0),
                color,
            );
        }
        line += usize::from(starts_line);
        starts_line = row.ends_with_newline;
    }

    let x = gutter.right() - 3.0;
    let y_range = match statement {
        Some(range) => {
            let first = galley.pos_from_cursor(CCursor::new(range.start));
            let last = galley.pos_from_cursor(CCursor::new(range.end));
            Some((first.top(), last.bottom()))
        }
        None => None,
    };
    painter.vline(
        x,
        gutter.top()..=gutter.bottom().max(galley_pos.y + galley.rect.bottom()),
        Stroke::new(1.0_f32, p.border),
    );
    if let Some((top, bottom)) = y_range {
        painter.vline(
            x,
            (galley_pos.y + top)..=(galley_pos.y + bottom),
            Stroke::new(3.0_f32, p.accent),
        );
    }
}
