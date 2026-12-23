mod arrange;
mod camera;
mod search;
mod view;

use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;

use dbcraft_diagram::{DiagramScene, Point};
use dbcraft_schema_diagram::match_tables;
use uuid::Uuid;

use arrange::{Arranged, Start};
use camera::Flight;

pub use arrange::Wake;
pub use camera::Camera;
pub use dbcraft_schema_diagram::{DiagramSource, TableKey};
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
}

/// Diagram open in the workspace. It goes from reading the database (`reading`) to arranging it
/// on another thread (`is_arranging`) to a drawing (`scene`), and back when it is refreshed,
/// always with the previous drawing in view.
pub struct DiagramState {
    /// Name of the database, or of the example.
    pub name: String,
    /// Connection it was read from. `None` for the example.
    pub connection: Option<Uuid>,
    /// False while a console is in front. The diagram keeps its arrangement.
    pub visible: bool,
    pub view: DiagramView,
    /// The read of the database being waited for. An answer to any other is late.
    pub reading: Option<u64>,
    /// Why there is no drawing.
    pub error: Option<String>,
    pub source: Option<Arc<DiagramSource>>,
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
    /// Table that the view is about.
    pub focus: Option<usize>,
    /// Table under the context menu.
    pub menu_table: Option<usize>,
    pub drag: Option<Drag>,
    /// Table moved by the current drag.
    pub moved: Option<usize>,
    pub minimap: bool,
    pub search: String,
    pub search_open: bool,
    pub search_index: usize,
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
            source: None,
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
            focus: None,
            menu_table: None,
            drag: None,
            moved: None,
            minimap: true,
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

    /// Takes a new version of the database. Returns false if the table that the view is about
    /// is not drawn, in which case the view has become its whole schema.
    pub fn receive(&mut self, source: DiagramSource) -> bool {
        self.reading = None;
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
    pub fn draw(&mut self, saved: Vec<(TableKey, Point)>, any_size: bool) {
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
            if !self.by_hand.contains(key) {
                self.by_hand.push(key.clone());
            }
        }
    }

    /// Brings the drawing up to date. What was already there only moves if something has grown
    /// over it.
    pub fn draw_in_place(&mut self) {
        if let Some(scene) = &self.scene {
            let start = Start::InPlace {
                scene: Box::new(scene.clone()),
                keys: self.keys.clone(),
                by_hand: self.by_hand.clone(),
            };
            self.arrange(start);
        }
    }

    fn view_tables(&self) -> Vec<usize> {
        let source = self.source.as_ref();
        source.and_then(|s| self.view.tables(s)).unwrap_or_default()
    }

    fn arrange(&mut self, start: Start) {
        let Some(source) = self.source.clone() else {
            return;
        };
        let tables = self.view_tables();
        self.left_out = LeftOut::of(&source, &self.view, &tables);
        self.error = None;
        self.drag = None;
        self.moved = None;
        match arrange::spawn(source, tables, start, self.wake.clone()) {
            Ok(receiver) => self.pending = Some(receiver),
            Err(err) => self.error = Some(format!("No se pudo ordenar el diagrama: {err}")),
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
                self.error = Some("No se pudo ordenar el diagrama.".to_string());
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
        self.selected = selected.and_then(find);
        self.focus = match &self.view {
            DiagramView::Around { table, .. } => find(table.clone()),
            _ => None,
        };
        self.menu_table = None;
        self.warning = covered_text(&arranged);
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

fn covered_text(arranged: &Arranged) -> Option<String> {
    let name = |table: usize| &arranged.keys[table].name;
    let (a, b) = arranged.covered.first()?;
    let more = match arranged.covered.len() - 1 {
        0 => String::new(),
        1 => " Hay otro caso igual.".to_string(),
        n => format!(" Hay otros {n} casos iguales."),
    };
    Some(format!(
        "Al crecer, «{}» y «{}» se tapan. No se han movido porque las colocaste a mano.{more}",
        name(*a),
        name(*b)
    ))
}

#[cfg(test)]
mod tests;
