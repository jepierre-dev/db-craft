use std::sync::Arc;
use std::time::Instant;

use dbcraft_complete::Completions;
use dbcraft_core::{ConnectionConfig, EngineKind};
use uuid::Uuid;

use crate::app::editing::{apply_edit, edit_text, filter_id};
use crate::app::DbCraftApp;
use crate::runtime::{CompletionJob, UiCommand};
use crate::state::completion::Accepted;
use crate::state::text_edit::Edited;
use crate::state::{CompletedField, Level, QueryTab, SchemaNews, SchemaWatch};
use crate::views::completion_popup::{self, PopupAction};

/// Setting that says whether the list opens by itself.
pub const AUTOMATIC: &str = "completion_auto";

impl DbCraftApp {
    pub(crate) fn toggle_automatic_completion(&mut self) {
        self.completion.automatic = !self.completion.automatic;
        self.remember(AUTOMATIC, &self.completion.automatic.to_string());
    }

    /// Asks for what is due and shows what there is, once the text boxes have been drawn.
    pub(super) fn run_completion(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.completion.end_frame();
        let asked = self.completion.asked_by_the_user();
        if let Some((id, place)) = self.completion.take_due(now) {
            self.send_completion(id, place.field, place.cursor, asked);
        }
        if let Some(due) = self.completion.next_due() {
            ctx.request_repaint_after(due.saturating_duration_since(now));
        }
        let p = self.palette();
        let notice = self.schema_watch.as_ref().and_then(|w| w.notice(now));
        let connected = self.active_connection.is_some();
        match completion_popup::render(ctx, &p, &mut self.completion, notice, connected) {
            Some(PopupAction::Accept(row)) => {
                let field = self.completion.place().map(|place| place.field);
                if let (Some(field), Some(accepted)) = (field, self.completion.click(row)) {
                    self.accept_completion(field, accepted);
                }
            }
            Some(PopupAction::Refresh) => self.read_completion_schema(),
            None => {}
        }
    }

    fn send_completion(&mut self, id: u64, field: CompletedField, cursor: usize, asked: bool) {
        let quote = self.active_identifier_quote();
        let Some(watch) = &self.schema_watch else {
            self.completion.close();
            if asked {
                let text = "Conéctate a una base de datos para tener sugerencias.";
                self.messages.notify(Level::Info, text);
            }
            return;
        };
        let Some(tab) = self.tabs.iter().find(|t| t.id == field.tab()) else {
            return;
        };
        let (sql, ahead) = match field {
            CompletedField::Editor(_) => (tab.sql.clone(), 0),
            CompletedField::Filter(_) => {
                let before = before_filter(tab, quote);
                (format!("{before}{})", tab.view.filter_draft), before.len())
            }
        };
        self.worker.complete(CompletionJob {
            id,
            sql,
            cursor: ahead + cursor,
            search_path: watch.search_path(tab.id).to_vec(),
            index: Arc::clone(&watch.index),
        });
    }

    pub(super) fn receive_completion(&mut self, id: u64, mut found: Completions) {
        let quote = self.active_identifier_quote();
        let Some(place) = self.completion.place() else {
            return;
        };
        let Some(tab) = self.tabs.iter().find(|t| t.id == place.field.tab()) else {
            return;
        };
        let text = match place.field {
            CompletedField::Editor(_) => &tab.sql,
            CompletedField::Filter(_) => {
                let ahead = before_filter(tab, quote).len();
                if found.replace.start < ahead {
                    found = Completions::default();
                } else {
                    found.replace = found.replace.start - ahead..found.replace.end - ahead;
                }
                &tab.view.filter_draft
            }
        };
        if self.completion.receive(id, found, text) {
            self.check_completion_schema();
        }
    }

    pub(crate) fn accept_completion(&mut self, field: CompletedField, accepted: Accepted) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == field.tab()) {
            insert(&self.ctx, tab, field, accepted);
            self.reveal_cursor |= matches!(field, CompletedField::Editor(_));
        }
    }

    /// Starts from nothing for a new connection.
    pub(super) fn watch_schema(&mut self, connection: Uuid, engine: EngineKind) {
        let watch = SchemaWatch::new(connection, engine);
        self.drop_schema_watch();
        self.schema_watch = Some(watch);
        self.completion.close();
    }

    pub(super) fn forget_schema_of(&mut self, connection: Uuid) {
        let watch = self.schema_watch.as_ref();
        if watch.is_some_and(|w| w.connection == connection) {
            self.drop_schema_watch();
        }
    }

    /// Forgets the schema kept to go on writing without a connection if `now`, as saved, leads
    /// somewhere else than `before`.
    pub(super) fn forget_schema_if_moved(
        &mut self,
        before: &ConnectionConfig,
        now: &ConnectionConfig,
    ) {
        if before.id == now.id && !before.same_destination(now) {
            self.forget_schema_of(now.id);
        }
    }

    fn drop_schema_watch(&mut self) {
        if let Some(watch) = self.schema_watch.take() {
            self.worker.send(UiCommand::DropIndex(watch.index));
        }
    }

    /// Reads the schema if it has been a while.
    pub(super) fn check_completion_schema(&mut self) {
        let watch = self.schema_watch.as_ref();
        if watch.is_some_and(|w| w.is_due(Instant::now())) {
            self.read_completion_schema();
        }
    }

    /// Something may have changed. One that does not fit is not worth reading every time.
    pub(super) fn refresh_completion_schema(&mut self) {
        if self
            .schema_watch
            .as_ref()
            .is_some_and(|w| !w.is_too_large())
        {
            self.read_completion_schema();
        }
    }

    fn read_completion_schema(&mut self) {
        let (Some(active), Some(watch)) = (&self.active_connection, &mut self.schema_watch) else {
            return;
        };
        let read_id = self.next_run_id;
        if watch.start(read_id) {
            self.next_run_id += 1;
            self.worker.send(UiCommand::RefreshSchema {
                epoch: active.epoch,
                read_id,
                index: Arc::clone(&watch.index),
            });
        }
    }

    pub(super) fn finish_schema_refresh(
        &mut self,
        read_id: u64,
        news: SchemaNews,
        search_path: Option<Vec<String>>,
    ) {
        let Some(watch) = &mut self.schema_watch else {
            return;
        };
        if let SchemaNews::Failed(reason) = &news {
            let text = format!("No se pudo leer el esquema para las sugerencias: {reason}");
            self.messages.log(Level::Warning, text);
        }
        if let Some(path) = search_path {
            watch.set_default_path(path);
        }
        let updated = matches!(news, SchemaNews::Confirmed { updated: true, .. });
        if watch.finish(read_id, news, Instant::now()) {
            self.read_completion_schema();
        }
        if updated {
            self.completion.ask_again(Instant::now());
        }
    }
}

/// What the server reads before the condition, so that its columns are proposed.
fn before_filter(tab: &QueryTab, quote: char) -> String {
    let table = tab.preview.as_ref().map(|(path, _)| path.quoted(quote));
    format!("SELECT * FROM {} WHERE (", table.unwrap_or_default())
}

/// Puts a proposal in its place, as one undo step.
pub fn insert(ctx: &egui::Context, tab: &mut QueryTab, field: CompletedField, accepted: Accepted) {
    let Accepted { replace, proposal } = accepted;
    let cursor = replace.start + proposal.caret;
    let edited = |text: &str| {
        let mut edited = Edited::splice(text, replace.clone(), &proposal.insert);
        edited.selection = cursor..cursor;
        edited
    };
    match field {
        CompletedField::Editor(_) => {
            let edited = edited(&tab.sql);
            apply_edit(ctx, tab, edited);
        }
        CompletedField::Filter(id) => {
            let edited = edited(&tab.view.filter_draft);
            let before = tab.view.filter_cursor..tab.view.filter_cursor;
            edit_text(
                ctx,
                filter_id(id),
                &mut tab.view.filter_draft,
                before,
                edited,
            );
            tab.view.filter_cursor = cursor;
        }
    }
}
