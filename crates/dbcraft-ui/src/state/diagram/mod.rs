mod applying;
mod arrange;
mod camera;
mod design;
mod draft;
mod editing;
mod read;
mod review;
mod search;
mod view;

use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Instant;

use dbcraft_core::domain::schema::{MigrationOptions, ObjectId, SchemaModel};
use dbcraft_core::ConnectionConfig;
use dbcraft_diagram::{DiagramScene, Mark, Place, Point};
use dbcraft_schema_diagram::match_tables;

use arrange::{Arranged, Start};
use camera::Flight;

pub use applying::{Applying, Failure, Hold, KeptPlace, Outcome, RefreshPrompt, ScriptCopy};
pub use arrange::Wake;
pub use camera::Camera;
pub use dbcraft_schema_diagram::{DiagramSource, TableKey};
pub use draft::{Draft, Field};
pub use editing::{key_targets, Editing, NewKey};
pub use read::DiagramRead;
pub use review::Review;
pub use view::{DiagramView, LeftOut, MAX_LEVELS};

/// With more tables than this, a part of the database is offered before drawing it all.
pub const MANY_TABLES: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drag {
    Canvas,
    /// `grab` goes from the corner of the table to the pointer.
    Table {
        table: usize,
        grab: Point,
    },
    /// A foreign key from this column to wherever it is dropped.
    Link {
        table: usize,
        column: usize,
    },
}

/// Diagram open in the workspace. It goes from reading the database (`reading`) to arranging it
/// on another thread (`is_arranging`) to a drawing (`scene`), and back when it is refreshed,
/// always with the previous drawing in view.
pub struct DiagramState {
    /// Name of the database, or of the example.
    pub name: String,
    /// Connection it was read from, as it was then: later it may lead to another database.
    /// `None` for the example.
    pub connection: Option<ConnectionConfig>,
    /// False while a console is in front. The diagram keeps its arrangement.
    pub visible: bool,
    pub view: DiagramView,
    /// The read of the database being waited for. An answer to any other is late.
    pub reading: Option<u64>,
    /// Why the last read failed. The drawing, if there is one, is of the one before.
    pub error: Option<String>,
    /// Why what was read could not be arranged.
    pub layout_error: Option<String>,
    pub source: Option<Arc<DiagramSource>>,
    /// The database of the drawing, without any change of the user, and when it was like that.
    pub known: Option<Arc<SchemaModel>>,
    pub read_at: Option<Instant>,
    /// For the plans of its changes.
    pub plan_options: MigrationOptions,
    /// A newer version, which waits until the user ends what they are doing.
    late: Option<(DiagramSource, Instant)>,
    /// Tables of the view, when they are so many that the user has to decide.
    pub too_many: Option<usize>,
    pub left_out: LeftOut,

    pub scene: Option<DiagramScene>,
    /// One per table of the scene.
    keys: Vec<TableKey>,
    /// Tables that the user has placed in this view.
    by_hand: Vec<TableKey>,
    /// Something about the last drawing that the user should know.
    pub warning: Option<String>,
    pending: Option<Receiver<Arranged>>,
    wake: Wake,

    pub camera: Camera,
    flight: Option<Flight>,
    /// Fits the diagram to the window as soon as its size is known.
    pub fit_pending: bool,
    pub selected: Option<usize>,
    /// A table that is not in the drawing yet, to select it as soon as it is.
    select_when_drawn: Option<ObjectId>,
    /// Table that the view is about.
    pub focus: Option<usize>,
    /// Table under the context menu.
    pub menu_table: Option<usize>,
    /// Column under it, by its row, and the point of the diagram where it was opened.
    pub menu_row: Option<(usize, usize)>,
    pub menu_at: Point,
    pub drag: Option<Drag>,
    /// The changes to the database that the user is preparing, if any.
    pub editing: Option<Box<Editing>>,
    /// The question before reading again a database with changes that are not in it.
    pub refresh_prompt: Option<RefreshPrompt>,
    /// The next read is to go on with the changes over it.
    pub keeps_changes: bool,
    /// The script being saved before doing something that loses the changes.
    pub script: ScriptCopy,
    /// The count of losses in progress, to stop it if nobody needs it any more.
    pub counting: Option<u64>,
    /// Size of the canvas in the last frame.
    pub canvas: Point,
    /// Table moved by the current drag.
    pub moved: Option<usize>,
    pub minimap: bool,
    /// Whether there is anything for it to show, as of the last frame.
    pub minimap_use: MinimapUse,
    /// Width of the panel to edit.
    pub panel_width: f32,
    pub search: String,
    pub search_open: bool,
    pub search_index: usize,
}

/// What a map of the whole diagram would be good for now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MinimapUse {
    Useful,
    /// Everything is already in view.
    #[default]
    AllInView,
    /// It would cover too much of a canvas this small.
    NoRoom,
}

impl DiagramState {
    pub fn new(name: impl Into<String>, view: DiagramView, wake: Wake) -> Self {
        Self {
            name: name.into(),
            connection: None,
            visible: true,
            view,
            reading: None,
            error: None,
            layout_error: None,
            source: None,
            known: None,
            read_at: None,
            plan_options: MigrationOptions::default(),
            late: None,
            too_many: None,
            left_out: LeftOut::default(),
            scene: None,
            keys: Vec::new(),
            by_hand: Vec::new(),
            warning: None,
            pending: None,
            wake,
            camera: Camera {
                origin: Point::default(),
                zoom: 1.0,
            },
            flight: None,
            fit_pending: true,
            selected: None,
            select_when_drawn: None,
            focus: None,
            menu_table: None,
            menu_row: None,
            menu_at: Point::default(),
            drag: None,
            editing: None,
            refresh_prompt: None,
            keeps_changes: false,
            script: ScriptCopy::default(),
            counting: None,
            canvas: Point::default(),
            moved: None,
            minimap: true,
            minimap_use: MinimapUse::default(),
            panel_width: PANEL_WIDTH,
            search: String::new(),
            search_open: false,
            search_index: 0,
        }
    }

    pub fn title(&self) -> String {
        match &self.view {
            DiagramView::All => format!("Diagrama de {}", self.name),
            DiagramView::Schema(schema) => format!("Diagrama de {schema}"),
            DiagramView::Around { table, .. } => format!("Diagrama de {}", table.name),
        }
    }

    pub fn is_arranging(&self) -> bool {
        self.pending.is_some()
    }

    /// Identity of a table of the scene.
    pub fn key(&self, table: usize) -> Option<&TableKey> {
        self.keys.get(table)
    }

    /// Whether another version of the database would take away what the user is typing, or the
    /// plan that they are looking at.
    fn is_busy(&self) -> bool {
        let editing = self.editing.as_ref();
        editing.is_some_and(|e| {
            e.draft.is_some() || e.new_key.is_some() || e.applying.is_some() || e.shows_page()
        })
    }

    pub fn has_late_read(&self) -> bool {
        self.late.is_some()
    }

    /// The version that has arrived, if this is a good moment for it.
    pub fn take_read(&mut self, new: Option<(DiagramSource, Instant)>) -> Option<DiagramSource> {
        self.late = new.or(self.late.take());
        if self.is_busy() {
            return None;
        }
        let (source, read_at) = self.late.take()?;
        let model = source.model.clone();
        let source = self.rebase(source)?;
        self.known = model;
        self.read_at = Some(read_at);
        Some(source)
    }

    /// The drawn table that a saved one is, by identity or by name.
    pub fn table_known_as(&self, known: &TableKey) -> Option<usize> {
        let found = match_tables(std::slice::from_ref(known), &self.keys);
        found.iter().position(Option::is_some)
    }

    /// Takes a new version of the database. Returns false if the table that the view is about
    /// is not drawn, in which case the view has become its whole schema.
    pub fn receive(&mut self, source: DiagramSource) -> bool {
        self.error = None;
        let view = std::mem::replace(&mut self.view, DiagramView::All).refreshed(&source);
        let found = view.tables(&source).is_some();
        self.view = match view {
            DiagramView::Around { table, .. } if !found => DiagramView::Schema(table.schema),
            view => view,
        };
        self.source = Some(Arc::new(source));
        found
    }

    /// Draws the view with the automatic layout, except for the tables in `saved`. With too many
    /// tables it asks first, unless `any_size`.
    pub fn draw(&mut self, saved: Vec<(TableKey, Place)>, any_size: bool) {
        self.by_hand = saved.iter().map(|(key, _)| key.clone()).collect();
        let count = self.view_tables().len();
        self.too_many = (count > MANY_TABLES && !any_size).then_some(count);
        if self.too_many.is_some() {
            self.scene = None;
            self.pending = None;
            self.keys.clear();
            self.selected = None;
            return;
        }
        self.arrange(Start::Fresh(saved));
    }

    /// The user has put this table where it is.
    pub fn placed_by_hand(&mut self, table: usize) {
        if let Some(key) = self.keys.get(table) {
            if !self.by_hand.iter().any(|k| k.is_same(key)) {
                self.by_hand.push(key.clone());
            }
        }
    }

    /// Brings the drawing up to date. What was already there only moves if something has grown
    /// over it.
    pub fn draw_in_place(&mut self) {
        self.draw_with_new(Vec::new());
    }

    /// The same, with places for some of the new tables.
    fn draw_with_new(&mut self, wanted: Vec<(TableKey, Point)>) {
        if let Some(scene) = &self.scene {
            let start = Start::InPlace {
                scene: Box::new(scene.clone()),
                keys: self.keys.clone(),
                by_hand: self.by_hand.clone(),
                wanted,
            };
            self.arrange(start);
        }
    }

    fn view_tables(&self) -> Vec<usize> {
        let source = self.source.as_ref();
        let mut tables = source.and_then(|s| self.view.tables(s)).unwrap_or_default();
        // What has just been created would be lost in a view that is about something else.
        let created = source.map_or(&[][..], |s| &s.graph.tables);
        let created = (0..created.len()).filter(|&i| created[i].mark == Mark::New);
        tables.extend(created);
        tables.sort_unstable();
        tables.dedup();
        tables
    }

    fn arrange(&mut self, start: Start) {
        let Some(source) = self.source.clone() else {
            return;
        };
        let tables = self.view_tables();
        self.left_out = LeftOut::of(&source, &self.view, &tables);
        self.layout_error = None;
        self.drag = None;
        self.moved = None;
        match arrange::spawn(source, tables, start, self.wake.clone()) {
            Ok(receiver) => self.pending = Some(receiver),
            Err(err) => self.layout_error = Some(format!("No se pudo ordenar el diagrama: {err}")),
        }
    }

    /// Collects the arrangement if it is ready.
    pub fn poll(&mut self) {
        let Some(receiver) = &self.pending else {
            return;
        };
        match receiver.try_recv() {
            Ok(arranged) => self.show(arranged),
            Err(TryRecvError::Disconnected) => {
                self.scene = None;
                self.layout_error = Some("No se pudo ordenar el diagrama.".to_string());
            }
            Err(TryRecvError::Empty) => return,
        }
        self.pending = None;
    }

    fn show(&mut self, arranged: Arranged) {
        let find = |key: TableKey| {
            let found = match_tables(&[key], &arranged.keys);
            found.iter().position(Option::is_some)
        };
        let selected = self.selected.and_then(|i| self.keys.get(i)).cloned();
        let created = self.select_when_drawn.take().map(|id| TableKey {
            id: id.as_str().to_string(),
            ..TableKey::default()
        });
        self.selected = created.or(selected).and_then(find);
        self.focus = match &self.view {
            DiagramView::Around { table, .. } => find(table.clone()),
            _ => None,
        };
        self.menu_table = None;
        self.menu_row = None;
        self.warning = pushed_text(&arranged);
        self.keys = arranged.keys;
        self.scene = Some(arranged.scene);
        self.fit_pending |= !arranged.in_place;
    }

    pub fn fly_to(&mut self, to: Camera, now: f64) {
        self.flight = Some(Flight {
            from: self.camera,
            to,
            start: now,
        });
    }

    /// The user takes control: the trip ends where it is.
    pub fn stop_flight(&mut self) {
        self.flight = None;
    }

    /// Moves the camera along its trip. Returns whether there is more to go.
    pub fn advance_flight(&mut self, now: f64, size: Point) -> bool {
        let Some(flight) = self.flight else {
            return false;
        };
        match flight.at(now, size) {
            Some(camera) => self.camera = camera,
            None => {
                self.camera = flight.to;
                self.flight = None;
            }
        }
        self.flight.is_some()
    }

    /// Selects the table next to the selected one towards a side, or the one in the middle.
    pub fn select_next(&mut self, side: (f32, f32), size: Point, now: f64) {
        let Some(scene) = &self.scene else {
            return;
        };
        let rects = scene.table_rects();
        let next = match self.selected {
            Some(table) => scene.next_table(table, side),
            None => {
                let middle = self.camera.visible(size).center();
                let far = |r: &dbcraft_diagram::Rect| {
                    let center = r.center();
                    (center.x - middle.x).hypot(center.y - middle.y)
                };
                let closest = |a: &usize, b: &usize| far(&rects[*a]).total_cmp(&far(&rects[*b]));
                (0..rects.len()).min_by(closest)
            }
        };
        let Some(next) = next else {
            return;
        };
        self.selected = Some(next);
        // Only as much as needed, or every step would be a jump.
        let (rect, view) = (rects[next], self.camera.visible(size));
        let is_in_view = view.contains(rect.min) && view.contains(rect.max);
        if !is_in_view {
            let half = (size.y * 0.5 - camera::FIT_MARGIN).max(0.0) / self.camera.zoom;
            let center = Point::new(rect.center().x, rect.center().y.min(rect.min.y + half));
            self.fly_to(Camera::centered(center, self.camera.zoom, size), now);
        }
    }

    /// Selects a table and brings it to the middle, close enough to read it.
    pub fn go_to(&mut self, table: usize, size: Point, now: f64) {
        let scene = self.scene.as_ref();
        let Some(rect) = scene.and_then(|s| s.table_rects().get(table).copied()) else {
            return;
        };
        self.selected = Some(table);
        let zoom = self.camera.zoom.max(1.0);
        // The top of a table taller than the window says more than its middle.
        let half = (size.y * 0.5 - camera::FIT_MARGIN).max(0.0) / zoom;
        let center = Point::new(rect.center().x, rect.center().y.min(rect.min.y + half));
        self.fly_to(Camera::centered(center, zoom, size), now);
    }
}

/// Width of the panel to edit until the user chooses another.
pub const PANEL_WIDTH: f32 = 350.0;

fn pushed_text(arranged: &Arranged) -> Option<String> {
    let name = |table: usize| &arranged.keys[table].name;
    let (a, b) = arranged.pushed.first()?;
    let more = match arranged.pushed.len() - 1 {
        0 => String::new(),
        1 => " Hay otro caso igual.".to_string(),
        n => format!(" Hay otros {n} casos iguales."),
    };
    Some(format!(
        "«{}» ha crecido y tapaba a «{}», que se aparta lo justo. El sitio donde la \
         colocaste sigue guardado; muévela si la quieres en otro.{more}",
        name(*a),
        name(*b)
    ))
}

#[cfg(test)]
mod tests;
