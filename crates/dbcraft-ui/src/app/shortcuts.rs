use egui::{Key, Modifiers, ViewportCommand};

use crate::app::DbCraftApp;
use crate::runtime::agents::AgentRequest;
use crate::state::{Confirmation, ConfirmedAction, QueryTab};

impl DbCraftApp {
    /// Global IDE shortcuts.
    ///
    /// Keys are consumed, not just read: `TextEdit` has its own meaning for `Ctrl+K` (delete to
    /// the end of the line) and `Ctrl+W` (delete a word), and would silently edit the SQL too.
    pub(super) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |key| ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, key));

        // Always asked first: the plain pattern of a key also accepts it with Shift.
        let pressed_with_shift =
            |key| ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, key));

        let search = pressed(Key::K);
        let open_file = pressed(Key::O);
        let reopen_tab = pressed_with_shift(Key::T);
        let save_as = pressed_with_shift(Key::S);
        let save = pressed(Key::S);
        let new_tab = pressed(Key::T);
        let close_tab = pressed(Key::W);
        let toggle_explorer = pressed(Key::B);
        // Ctrl on a Mac too: macOS changes application with Cmd+Tab.
        let with_ctrl = |held| ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | held, Key::Tab));
        let previous_tab = with_ctrl(Modifiers::SHIFT);
        let next_tab = with_ctrl(Modifiers::NONE);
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
        if reopen_tab {
            self.reopen_closed_tab();
        }
        if open_file {
            self.open_sql_file();
        }
        // With the diagram in front it would write a console that is not in sight.
        if (save || save_as) && !self.diagram_in_front() {
            self.save_active_tab(save_as);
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
            self.focus_active_editor();
        }
        if refresh {
            self.refresh_schema();
        }
    }

    /// What would be lost by ending now, ready to show to the user.
    pub(super) fn lost_on_exit(&self) -> Vec<String> {
        let mut reasons: Vec<String> = self.tabs.iter().flat_map(QueryTab::unsaved_work).collect();
        reasons.extend(self.design_lost_on_exit());
        reasons.extend(self.text_lost_on_exit());
        reasons.extend(self.vault_lost_on_exit());
        reasons.extend(self.write_lost_on_exit());
        reasons.extend(self.permission_lost_on_exit());
        reasons
    }

    /// Asks before closing the window when there is work that would be lost.
    pub(super) fn guard_window_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        if self.holds_restart() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            return;
        }
        if self.close_confirmed {
            return;
        }
        if !self.knows_what_is_saved() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            // Nobody is answering it any more.
            self.cancel_confirmation();
            return;
        }
        // What is being typed in the diagram is a change too.
        if let Some(diagram) = &mut self.diagram {
            diagram.finish_draft();
        }
        let reasons = self.lost_on_exit();
        if reasons.is_empty() {
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        // This question replaces the one on screen, which stays without an answer.
        self.cancel_confirmation();
        let (title, accept_label) = if self.is_restarting() {
            ("¿Reiniciar DB Craft?", "Reiniciar de todos modos")
        } else {
            ("¿Cerrar DB Craft?", "Cerrar de todos modos")
        };
        self.confirmation = Some(Confirmation {
            title: title.to_string(),
            reasons,
            sql: None,
            accept_label,
            action: ConfirmedAction::CloseApp,
        });
    }

    pub(crate) fn run_confirmed(&mut self, action: ConfirmedAction, ctx: &egui::Context) {
        match action {
            ConfirmedAction::RunStatements { tab_id, statements } => {
                self.start_statements(tab_id, statements, None);
            }
            ConfirmedAction::RunTableQuery { tab_id, listing } => {
                self.run_table_query(tab_id, *listing);
            }
            ConfirmedAction::CloseTab(id) => self.close_tab(id),
            ConfirmedAction::OverwriteFile(id) => self.save_tab(id, true),
            ConfirmedAction::Connect(config) => self.connect_now(*config),
            ConfirmedAction::Disconnect => self.disconnect_now(),
            ConfirmedAction::DeleteConnection(id) => self.delete_connection_now(id),
            ConfirmedAction::ForgetSshHost { host, port } => self.forget_ssh_host_now(host, port),
            ConfirmedAction::ClearHistory => self.clear_history_now(),
            ConfirmedAction::AllowAgentRead {
                shown, level_shown, ..
            } => {
                self.ask_agents(AgentRequest::AllowProductionRead { shown, level_shown });
            }
            ConfirmedAction::AllowAgentWrite {
                shown, level_shown, ..
            } => {
                self.ask_agents(AgentRequest::AllowWrites { shown, level_shown });
            }
            ConfirmedAction::ClearAgentActivity => {
                self.ask_agents(AgentRequest::ClearActivity);
            }
            ConfirmedAction::ChangeAgentApp { .. } => {
                self.ask_agents(AgentRequest::ApplyProposal);
            }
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
