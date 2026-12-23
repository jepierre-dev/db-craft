use uuid::Uuid;

use crate::app::editing::forget_editor;
use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::state::{Confirmation, ConfirmedAction, QueryTab};

/// Closed consoles that can be reopened, in memory only.
const MAX_CLOSED_TABS: usize = 20;

impl DbCraftApp {
    pub(crate) fn active_tab(&self) -> Option<&QueryTab> {
        self.tabs.get(self.active_tab_idx)
    }

    pub(crate) fn activate_tab(&mut self, idx: usize) {
        self.active_tab_idx = idx.min(self.tabs.len().saturating_sub(1));
        self.reveal_active_tab = true;
        self.show_consoles();
    }

    pub(crate) fn diagram_in_front(&self) -> bool {
        self.diagram.as_ref().is_some_and(|d| d.visible)
    }

    /// Puts the consoles in front of the diagram, which stays open.
    pub(crate) fn show_consoles(&mut self) {
        if let Some(diagram) = &mut self.diagram {
            diagram.visible = false;
        }
    }

    pub(crate) fn open_new_tab(&mut self) {
        let title = format!("Consola {}", self.next_tab_number);
        self.next_tab_number += 1;
        self.push_tab(QueryTab::new(title, ""));
        self.focus_editor = true;
    }

    /// Shows `sql` in a console without touching what the user has written in the others.
    pub(crate) fn open_sql(&mut self, title: Option<String>, sql: &str) -> Uuid {
        let reusable = self.active_tab().is_some_and(QueryTab::is_pristine);
        if reusable {
            let previous = &self.tabs[self.active_tab_idx];
            let mut tab = QueryTab::new(title.unwrap_or_else(|| previous.title.clone()), sql);
            tab.id = previous.id;
            forget_editor(&self.ctx, tab.id);
            self.tabs[self.active_tab_idx] = tab;
            self.show_consoles();
        } else {
            let title = title.unwrap_or_else(|| {
                let number = self.next_tab_number;
                self.next_tab_number += 1;
                format!("Consola {number}")
            });
            self.push_tab(QueryTab::new(title, sql));
        }
        self.tabs[self.active_tab_idx].id
    }

    /// Closes a tab, asking first when that loses something.
    pub(crate) fn request_close_tab(&mut self, idx: usize) {
        if self.tabs.len() <= 1 {
            return;
        }
        let Some(tab) = self.tabs.get(idx) else {
            return;
        };
        let mut reasons = tab.unsaved_work();
        if tab.modified {
            reasons.push(format!(
                "«{}» tiene cambios sin guardar en su archivo.",
                tab.title
            ));
        }
        if reasons.is_empty() {
            self.close_tab(tab.id);
            return;
        }
        self.confirmation = Some(Confirmation {
            title: format!("¿Cerrar «{}»?", tab.title),
            reasons,
            sql: None,
            accept_label: "Cerrar pestaña",
            action: ConfirmedAction::CloseTab(tab.id),
        });
    }

    pub(super) fn close_tab(&mut self, id: Uuid) {
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        if self.tabs.len() <= 1 {
            return;
        }
        let closed = self.tabs.remove(idx);
        if closed.has_content() {
            if self.closed_tabs.len() == MAX_CLOSED_TABS {
                self.closed_tabs.remove(0);
            }
            self.closed_tabs.push(closed.to_saved());
        }
        forget_editor(&self.ctx, id);
        if let Some(watch) = &mut self.schema_watch {
            watch.set_tab_path(id, None);
        }
        self.worker.send(UiCommand::CloseTab { tab_id: id });
        // Closing a tab on the left must not change which one the user is looking at,
        // nor bring the consoles in front of the diagram.
        let active = if idx < self.active_tab_idx {
            self.active_tab_idx - 1
        } else {
            self.active_tab_idx
        };
        let in_front = self.diagram_in_front();
        self.activate_tab(active);
        if let Some(diagram) = &mut self.diagram {
            diagram.visible = in_front;
        }
    }

    /// Brings back the last closed console with its text, without its results nor its session.
    pub(crate) fn reopen_closed_tab(&mut self) {
        if let Some(saved) = self.closed_tabs.pop() {
            let mut tab = QueryTab::restored(saved);
            // The worker opens no lasting session for a closed console: a late command could
            // leave it open forever. Coming back as another one, this gets its own.
            tab.id = Uuid::new_v4();
            self.push_tab(tab);
            self.focus_active_editor();
        }
    }

    pub(super) fn push_tab(&mut self, tab: QueryTab) {
        self.tabs.push(tab);
        self.activate_tab(self.tabs.len() - 1);
    }
}
