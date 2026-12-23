use egui::{Key, Modifiers, ViewportCommand};

use crate::app::DbCraftApp;
use crate::state::{Confirmation, ConfirmedAction, QueryTab};

impl DbCraftApp {
    /// Global IDE shortcuts.
    ///
    /// Keys are consumed, not just read: `TextEdit` has its own meaning for `Ctrl+K` (delete to
    /// the end of the line) and `Ctrl+W` (delete a word), and would silently edit the SQL too.
    pub(super) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |key| ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, key));

        let search = pressed(Key::K);
        let new_tab = pressed(Key::T);
        let close_tab = pressed(Key::W);
        let toggle_explorer = pressed(Key::B);
        // Shift first: a plain Ctrl+Tab pattern also accepts Ctrl+Shift+Tab.
        let previous_tab =
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab));
        let next_tab = pressed(Key::Tab);
        let refresh = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5));

        if self.command_palette_open && search {
            self.command_palette_open = false;
            return;
        }
        if self.dialog_open() {
            return;
        }
        if search {
            self.open_command_palette();
        }
        if new_tab {
            self.open_new_tab();
        }
        if close_tab {
            self.request_close_tab(self.active_tab_idx);
        }
        if toggle_explorer {
            self.toggle_explorer();
        }
        if next_tab || previous_tab {
            let count = self.tabs.len();
            let step = if next_tab { 1 } else { count - 1 };
            self.activate_tab((self.active_tab_idx + step) % count);
            // egui also reads Tab as "focus the next widget"; this has the last word.
            self.focus_editor = true;
        }
        if refresh {
            self.refresh_schema();
        }
    }

    /// Asks before closing the window when there is work that would be lost.
    pub(super) fn guard_window_close(&mut self, ctx: &egui::Context) {
        if self.close_confirmed || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let mut reasons: Vec<String> = self.tabs.iter().flat_map(QueryTab::unsaved_work).collect();
        reasons.extend(self.design_lost_on_exit());
        if reasons.is_empty() {
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        self.confirmation = Some(Confirmation {
            title: "¿Cerrar DB Craft?".to_string(),
            reasons,
            sql: None,
            accept_label: "Cerrar de todos modos",
            action: ConfirmedAction::CloseApp,
        });
    }

    pub(crate) fn run_confirmed(&mut self, action: ConfirmedAction, ctx: &egui::Context) {
        match action {
            ConfirmedAction::RunStatements { tab_id, statements } => {
                self.start_statements(tab_id, statements, None);
            }
            ConfirmedAction::CloseTab(id) => self.close_tab(id),
            ConfirmedAction::Connect(config) => self.connect_now(*config),
            ConfirmedAction::Disconnect => self.disconnect_now(),
            ConfirmedAction::DeleteConnection(id) => self.delete_connection_now(id),
            ConfirmedAction::ClearHistory => self.clear_history_now(),
            ConfirmedAction::ReplaceDiagram(Some(view)) => self.show_diagram(ctx, view),
            ConfirmedAction::ReplaceDiagram(None) => self.show_sample_diagram(ctx),
            ConfirmedAction::CloseDiagram => self.close_diagram(),
            ConfirmedAction::DiscardDesign => self.stop_design(),
            ConfirmedAction::CloseApp => {
                self.close_confirmed = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }
}
