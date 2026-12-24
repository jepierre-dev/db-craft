use std::sync::Arc;
use std::time::Instant;

use dbcraft_diagram::{Place, Point, Rect};
use dbcraft_storage::{DiagramPosition, StorageError};

use crate::app::DbCraftApp;
use crate::runtime::{Epoch, UiCommand};
use crate::state::{
    DiagramRead, DiagramSource, DiagramState, DiagramView, KeptPlace, Level, RefreshPrompt,
    TableKey,
};
use crate::views::database_label;

const MINIMAP: &str = "diagram_minimap";
const PANEL: &str = "diagram_panel_width";

impl DbCraftApp {
    /// Reads the active connection and shows part of it, in place of the previous diagram. If
    /// it is already open, or its read is on the way, it only goes there.
    pub(crate) fn show_diagram(&mut self, ctx: &egui::Context, view: DiagramView) {
        let Some(active) = &self.active_connection else {
            return;
        };
        let (name, config) = (database_label(active).to_string(), active.config.clone());
        let is_open = self.has_open_diagram(&view);
        if let Some(diagram) = self.diagram.as_mut().filter(|_| is_open) {
            diagram.visible = true;
            if diagram.view != view {
                self.set_diagram_view(view);
            }
            return;
        }
        let mut diagram = self.new_diagram(ctx, name, view);
        diagram.connection = Some(config);
        self.close_diagram();
        self.diagram = Some(diagram);
        self.refresh_diagram();
    }

    /// Whether showing that part of the active connection is only going to what is already open.
    pub(crate) fn has_open_diagram(&self, view: &DiagramView) -> bool {
        let same = self.can_refresh_diagram();
        self.diagram.as_ref().is_some_and(|diagram| {
            // A read brings the whole database, whatever the view.
            let has_view = diagram.view == *view || diagram.reading.is_some();
            let has_failed = diagram.error.is_some() && diagram.source.is_none();
            same && !has_failed && has_view
        })
    }

    pub(crate) fn show_sample_diagram(&mut self, ctx: &egui::Context) {
        let mut diagram = self.new_diagram(ctx, "ejemplo".to_string(), DiagramView::All);
        let graph = dbcraft_diagram::sample::workshop();
        diagram.receive(DiagramSource::from_graph(graph));
        diagram.draw(Vec::new(), true);
        self.close_diagram();
        self.diagram = Some(diagram);
    }

    fn new_diagram(&self, ctx: &egui::Context, name: String, view: DiagramView) -> DiagramState {
        let ctx = ctx.clone();
        let mut diagram = DiagramState::new(name, view, Arc::new(move || ctx.request_repaint()));
        let remembered = self.store.as_ref().map(|s| s.get_setting(MINIMAP));
        let hidden = matches!(remembered, Some(Ok(Some(value))) if value == "false");
        diagram.minimap = !hidden;
        let width = self.store.as_ref().map(|s| s.get_setting(PANEL));
        if let Some(Ok(Some(width))) = width {
            let width = width.parse().ok().filter(|w: &f32| w.is_finite());
            diagram.panel_width = width.unwrap_or(diagram.panel_width);
        }
        diagram
    }

    pub(crate) fn close_diagram(&mut self) {
        self.stop_diagram_read();
        self.interrupt_design();
        self.diagram = None;
        self.follow_review();
    }

    /// Whether the diagram can be read again: its connection is the active one and still leads
    /// to the same database.
    pub(crate) fn can_refresh_diagram(&self) -> bool {
        self.is_diagram_connected() && !self.diagram_has_another_destination()
    }

    fn is_diagram_connected(&self) -> bool {
        let connection = self.diagram.as_ref().and_then(|d| d.connection.as_ref());
        connection.is_some_and(|c| self.is_active(c.id))
    }

    /// The user is connected to what this connection leads to now, which is not what the diagram
    /// was read from.
    pub(crate) fn diagram_has_another_destination(&self) -> bool {
        let connection = self.diagram.as_ref().and_then(|d| d.connection.as_ref());
        let (Some(old), Some(active)) = (connection, &self.active_connection) else {
            return false;
        };
        old.id == active.config.id && !old.same_destination(&active.config)
    }

    pub(crate) fn refresh_diagram(&mut self) {
        if !self.can_refresh_diagram() {
            return;
        }
        if let Some(diagram) = self.diagram.as_mut().filter(|d| d.has_unapplied_changes()) {
            if diagram.is_applying() {
                return;
            }
            if !diagram.keeps_changes {
                diagram.finish_draft();
                diagram.refresh_prompt = Some(RefreshPrompt::default());
                return;
            }
        }
        self.stop_diagram_read();
        let (Some(active), Some(diagram)) = (&self.active_connection, &mut self.diagram) else {
            return;
        };
        let read_id = self.next_run_id;
        self.next_run_id += 1;
        diagram.reading = Some(read_id);
        if diagram.source.is_none() {
            diagram.error = None;
        }
        self.worker.send(UiCommand::ReadDiagram {
            epoch: active.epoch,
            read_id,
            known: diagram.known.clone(),
        });
    }

    fn stop_diagram_read(&mut self) {
        let diagram = self.diagram.as_mut();
        if let Some(read_id) = diagram.and_then(|d| d.reading.take()) {
            self.worker.send(UiCommand::CancelDiagramRead { read_id });
        }
    }

    /// The user does not want to wait, or the connection is gone. What was already drawn stays.
    pub(crate) fn abandon_diagram_read(&mut self) {
        self.stop_diagram_read();
        self.diagram.take_if(|d| d.source.is_none());
    }

    pub(super) fn finish_diagram_read(
        &mut self,
        epoch: Epoch,
        read_id: u64,
        result: Result<DiagramRead, String>,
    ) {
        let is_current = self
            .active_connection
            .as_ref()
            .is_some_and(|c| c.epoch == epoch);
        let expected = self
            .diagram
            .as_ref()
            .is_some_and(|d| d.reading == Some(read_id));
        let (true, true, Some(diagram)) = (is_current, expected, &mut self.diagram) else {
            return;
        };
        if let Ok(DiagramRead::Kept { source, age }) = result {
            if diagram.source.is_none() {
                self.show_read(source, Instant::now().checked_sub(age));
            }
            return;
        }
        diagram.reading = None;
        match result {
            Ok(DiagramRead::Changed(source)) => {
                diagram.error = None;
                self.show_read(source, Some(Instant::now()));
                // It is already in memory: the suggestions only have to know.
                self.refresh_completion_schema();
            }
            Ok(DiagramRead::Unchanged | DiagramRead::Kept { .. }) => {
                diagram.error = None;
                diagram.keeps_changes = false;
                diagram.read_at = Some(Instant::now());
            }
            Err(err) => {
                diagram.keeps_changes = false;
                let text = format!("No se pudo leer la base de datos para el diagrama: {err}");
                diagram.error = Some(text.clone());
                if diagram.source.is_none() {
                    self.messages.log(Level::Error, text);
                } else {
                    self.messages.notify(Level::Error, text);
                }
            }
        }
    }

    fn show_read(&mut self, source: DiagramSource, read_at: Option<Instant>) {
        let read_at = read_at.unwrap_or_else(Instant::now);
        if let Some(diagram) = &mut self.diagram {
            let had_changes = diagram.has_unapplied_changes();
            let source = diagram.take_read(Some((source, read_at)));
            if had_changes && !diagram.has_unapplied_changes() {
                let text = "La base ya tiene los cambios de tu diseño.";
                self.messages.notify(Level::Success, text);
            }
            self.show_source(source);
        }
    }

    /// Shows a newer version of the database that was waiting for the user.
    pub(crate) fn show_late_read(&mut self) {
        let late = self.diagram.as_mut().filter(|d| d.has_late_read());
        let source = late.and_then(|d| d.take_read(None));
        self.show_source(source);
    }

    fn show_source(&mut self, source: Option<DiagramSource>) {
        let (Some(source), Some(diagram)) = (source, &mut self.diagram) else {
            return;
        };
        // The user already said yes to drawing it all.
        let any_size = diagram.is_arranging();
        let view = diagram.view.clone();
        let is_refresh = diagram.scene.is_some();
        if !diagram.receive(source) {
            if let DiagramView::Around { table, .. } = &view {
                let text = format!(
                    "«{}» ya no existe o todavía no se puede dibujar. Se muestra su esquema.",
                    table.name
                );
                self.messages.notify(Level::Warning, text);
            }
            self.draw_diagram(any_size);
        } else if is_refresh {
            diagram.draw_in_place();
        } else {
            self.draw_diagram(any_size);
        }
    }

    pub(crate) fn set_diagram_view(&mut self, view: DiagramView) {
        if let Some(diagram) = &mut self.diagram {
            diagram.view = view;
            self.draw_diagram(false);
        }
    }

    /// Draws the current view, with the tables where the user left them.
    pub(crate) fn draw_diagram(&mut self, any_size: bool) {
        let saved = self
            .with_positions(|store, id, view| store.diagram_positions(id, view))
            .unwrap_or_default();
        let saved = saved.into_iter().map(|p| {
            let place = Place {
                corner: Point::new(p.x, p.y),
                size: p.size,
                gives_way: p.gives_way,
            };
            (saved_key(&p), place)
        });
        let saved = saved.collect();
        if let Some(diagram) = &mut self.diagram {
            diagram.draw(saved, any_size);
        }
    }

    /// Back to the automatic layout, forgetting what was moved by hand in this view.
    pub(crate) fn rearrange_diagram(&mut self) {
        self.with_positions(|store, id, view| store.clear_diagram_positions(id, view));
        if let Some(diagram) = &mut self.diagram {
            diagram.draw(Vec::new(), true);
        }
    }

    pub(crate) fn save_diagram_position(&mut self, table: usize) {
        let Some(diagram) = &mut self.diagram else {
            return;
        };
        diagram.placed_by_hand(table);
        let (Some(key), Some(scene)) = (diagram.key(table), &diagram.scene) else {
            return;
        };
        let rect = scene.table_rects()[table];
        // A table that does not exist yet has its place saved when it does.
        if !key.is_new() {
            let key = key.clone();
            self.save_place(key, rect);
        }
    }

    fn save_place(&mut self, key: TableKey, rect: Rect) {
        self.settle_saved(&key, rect);
        let position = DiagramPosition {
            object_id: key.id,
            schema: key.schema,
            table: key.name,
            x: rect.min.x,
            y: rect.min.y,
            size: Some((rect.width(), rect.height())),
            gives_way: false,
        };
        self.with_positions(|store, id, view| store.save_diagram_position(id, view, &position));
    }

    /// After applying a design: what has just been created has a place to remember, and what has
    /// another identity keeps the place that the user gave it, even if it has made room since.
    pub(super) fn keep_places(&mut self, kept: Vec<KeptPlace>) {
        let saved = self.with_positions(|store, id, view| store.diagram_positions(id, view));
        let saved = saved.unwrap_or_default();
        let find = |key: &TableKey| saved.iter().find(|p| saved_key(p).is_same(key)).cloned();
        let kept: Vec<_> = kept.into_iter().map(|k| (find(&k.was), k)).collect();
        // All of them first: they may have exchanged their names.
        for (old, _) in &kept {
            if let Some(old) = old {
                self.with_positions(|store, id, view| store.forget_diagram_position(id, view, old));
            }
        }
        for (old, KeptPlace { key, rect, .. }) in kept {
            let Some(old) = old else {
                self.save_place(key, rect);
                continue;
            };
            let position = DiagramPosition {
                object_id: key.id,
                schema: key.schema,
                table: key.name,
                ..old
            };
            self.with_positions(|store, id, view| store.save_diagram_position(id, view, &position));
        }
    }

    /// Makes what is saved around a table agree with what the user sees when leaving it there.
    /// Otherwise a table that is not drawn now, or that is somewhere else, would come back on top
    /// of this one. No place chosen by the user changes.
    fn settle_saved(&mut self, moved: &TableKey, rect: Rect) {
        let saved = self.with_positions(|store, id, view| store.diagram_positions(id, view));
        for position in saved.unwrap_or_default() {
            let key = saved_key(&position);
            let Some(scene) = self.diagram.as_ref().and_then(|d| d.scene.as_ref()) else {
                return;
            };
            let drawn = self.diagram.as_ref().and_then(|d| d.table_known_as(&key));
            let drawn = drawn.map(|table| scene.table_rects()[table]);
            let corner = Point::new(position.x, position.y);
            let is_there = drawn.filter(|r| r.min == corner);
            let size = is_there.map(|r| (r.width(), r.height())).or(position.size);
            // The size of an old one that is not drawn is unknown: at least its corner counts.
            let (width, height) = size.unwrap_or_default();
            let area = Rect::new(corner.x, corner.y, width, height);
            let is_over = area.overlaps(&rect) || rect.contains(corner);
            if key.is_same(moved) || !is_over {
                continue;
            }
            let settled = DiagramPosition {
                size,
                gives_way: is_there.is_none(),
                ..position.clone()
            };
            if settled != position {
                self.with_positions(|store, id, view| {
                    store.save_diagram_position(id, view, &settled)
                });
            }
        }
    }

    pub(crate) fn toggle_minimap(&mut self) {
        if let Some(diagram) = &mut self.diagram {
            diagram.minimap = !diagram.minimap;
            let shown = diagram.minimap.to_string();
            self.remember(MINIMAP, &shown);
        }
    }

    pub(crate) fn remember_diagram_panel(&mut self) {
        if let Some(diagram) = &self.diagram {
            self.remember(PANEL, &diagram.panel_width.round().to_string());
        }
    }

    /// Runs `action` over the saved positions of the current view. `None` if there is nowhere to
    /// keep them: the example, or an app without local storage.
    fn with_positions<T>(
        &mut self,
        action: impl FnOnce(&dbcraft_storage::AppStore, uuid::Uuid, &str) -> Result<T, StorageError>,
    ) -> Option<T> {
        let (store, diagram) = (self.store.as_ref()?, self.diagram.as_ref()?);
        let view = diagram.view.storage_key(diagram.source.as_ref()?);
        match action(store, diagram.connection.as_ref()?.id, &view) {
            Ok(value) => Some(value),
            Err(err) => {
                let text = format!("No se pudieron guardar o leer las posiciones: {err}");
                self.messages.notify(Level::Warning, text);
                None
            }
        }
    }
}

fn saved_key(position: &DiagramPosition) -> TableKey {
    TableKey {
        id: position.object_id.clone(),
        schema: position.schema.clone(),
        name: position.table.clone(),
    }
}

#[cfg(test)]
#[path = "diagrams_tests.rs"]
pub mod tests;
