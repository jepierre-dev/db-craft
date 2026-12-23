use std::sync::mpsc::{self, Receiver, TryRecvError};

use dbcraft_diagram::{DiagramGraph, DiagramScene, Point, Rect};

pub const MIN_ZOOM: f32 = 0.02;
pub const MAX_ZOOM: f32 = 3.0;
const FIT_MARGIN: f32 = 28.0;
const FLIGHT_SECONDS: f64 = 0.22;

/// Part of the diagram in view. Screen positions are relative to the corner of the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// Diagram point at the top left corner.
    pub origin: Point,
    pub zoom: f32,
}

impl Camera {
    pub fn to_world(self, screen: Point) -> Point {
        Point::new(
            self.origin.x + screen.x / self.zoom,
            self.origin.y + screen.y / self.zoom,
        )
    }

    pub fn visible(self, size: Point) -> Rect {
        Rect::from_corners(self.origin, self.to_world(size))
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.origin.x -= dx / self.zoom;
        self.origin.y -= dy / self.zoom;
    }

    /// The diagram point under `anchor` stays under it.
    pub fn zoom_at(&mut self, anchor: Point, factor: f32) {
        let fixed = self.to_world(anchor);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.origin = Point::new(
            fixed.x - anchor.x / self.zoom,
            fixed.y - anchor.y / self.zoom,
        );
    }

    pub fn centered(center: Point, zoom: f32, size: Point) -> Self {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let origin = Point::new(
            center.x - size.x * 0.5 / zoom,
            center.y - size.y * 0.5 / zoom,
        );
        Self { origin, zoom }
    }

    /// Everything in view, never enlarged beyond its real size.
    pub fn fitting(bounds: Rect, size: Point) -> Self {
        let room = |total: f32| (total - FIT_MARGIN * 2.0).max(1.0);
        let zoom = (room(size.x) / bounds.width().max(1.0))
            .min(room(size.y) / bounds.height().max(1.0))
            .min(1.0);
        Self::centered(bounds.center(), zoom, size)
    }
}

/// Short trip of the camera, so that jumping to a table does not disorient.
#[derive(Clone, Copy, Debug)]
struct Flight {
    from: Camera,
    to: Camera,
    start: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drag {
    Canvas,
    /// `grab` goes from the corner of the table to the pointer.
    Table {
        table: usize,
        grab: Point,
    },
}

pub struct DiagramState {
    pub title: String,
    /// False while a console is in front. The diagram keeps its arrangement.
    pub visible: bool,
    pub scene: Option<DiagramScene>,
    pending: Option<Receiver<DiagramScene>>,
    pub failed: bool,
    pub camera: Camera,
    flight: Option<Flight>,
    /// Fits the diagram to the window as soon as its size is known.
    pub fit_pending: bool,
    pub selected: Option<usize>,
    pub drag: Option<Drag>,
    pub search: String,
    pub search_open: bool,
    pub search_index: usize,
}

impl DiagramState {
    /// Arranges `graph` on another thread. `notify` runs there once it is done, to wake up the UI.
    pub fn open(
        title: impl Into<String>,
        graph: DiagramGraph,
        notify: impl FnOnce() + Send + 'static,
    ) -> Self {
        let mut state = Self {
            title: title.into(),
            visible: true,
            scene: None,
            pending: None,
            failed: false,
            camera: Camera {
                origin: Point::default(),
                zoom: 1.0,
            },
            flight: None,
            fit_pending: true,
            selected: None,
            drag: None,
            search: String::new(),
            search_open: false,
            search_index: 0,
        };
        state.arrange(graph, notify);
        state
    }

    /// Forgets the tables moved by hand. The current drawing stays until the new one is ready.
    pub fn rearrange(&mut self, notify: impl FnOnce() + Send + 'static) {
        if let (Some(scene), None) = (&self.scene, &self.pending) {
            self.arrange(scene.graph().clone(), notify);
        }
    }

    pub fn is_arranging(&self) -> bool {
        self.pending.is_some()
    }

    fn arrange(&mut self, graph: DiagramGraph, notify: impl FnOnce() + Send + 'static) {
        let (sender, receiver) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("dbcraft-diagram".into())
            .spawn(move || {
                // If the layout panics the channel still closes and the UI still wakes up.
                let _wake = WakeOnDrop(Some(notify));
                let _ = sender.send(DiagramScene::build(graph));
            });
        self.failed = spawned.is_err();
        self.pending = spawned.is_ok().then_some(receiver);
    }

    /// Collects the arrangement if it is ready.
    pub fn poll(&mut self) {
        let Some(receiver) = &self.pending else {
            return;
        };
        match receiver.try_recv() {
            Ok(scene) => {
                self.scene = Some(scene);
                self.fit_pending = true;
                self.drag = None;
            }
            Err(TryRecvError::Disconnected) => self.failed = true,
            Err(TryRecvError::Empty) => return,
        }
        self.pending = None;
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
        let t = ((now - flight.start) / FLIGHT_SECONDS).clamp(0.0, 1.0) as f32;
        if t >= 1.0 {
            self.camera = flight.to;
            self.flight = None;
            return false;
        }
        let eased = 1.0 - (1.0 - t).powi(3);
        let mix = |a: f32, b: f32| a + (b - a) * eased;
        let (from, to) = (flight.from, flight.to);
        let (a, b) = (from.visible(size).center(), to.visible(size).center());
        let center = Point::new(mix(a.x, b.x), mix(a.y, b.y));
        // Zoom is a ratio: halfway between 0.1 and 1 is 0.3, not 0.55.
        let zoom = mix(from.zoom.ln(), to.zoom.ln()).exp();
        self.camera = Camera::centered(center, zoom, size);
        true
    }

    /// Selects a table and brings it to the middle, close enough to read it.
    pub fn go_to(&mut self, table: usize, size: Point, now: f64) {
        let Some(rect) = self
            .scene
            .as_ref()
            .and_then(|s| s.table_rects().get(table).copied())
        else {
            return;
        };
        self.selected = Some(table);
        let zoom = self.camera.zoom.max(1.0);
        // The top of a table taller than the window says more than its middle.
        let half = (size.y * 0.5 - FIT_MARGIN).max(0.0) / zoom;
        let center = Point::new(rect.center().x, rect.center().y.min(rect.min.y + half));
        self.fly_to(Camera::centered(center, zoom, size), now);
    }

    /// Tables whose name contains the search, the ones that start with it first.
    pub fn matches(&self) -> Vec<usize> {
        let query = self.search.trim().to_lowercase();
        let Some(scene) = self.scene.as_ref().filter(|_| !query.is_empty()) else {
            return Vec::new();
        };
        let mut found: Vec<(bool, String, usize)> = scene
            .graph()
            .tables
            .iter()
            .enumerate()
            .filter_map(|(i, table)| {
                let name = table.name.to_lowercase();
                let full = table.qualified_name().to_lowercase();
                full.contains(&query)
                    .then(|| (!name.starts_with(&query), name, i))
            })
            .collect();
        found.sort();
        found.into_iter().map(|(_, _, i)| i).collect()
    }
}

struct WakeOnDrop<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Drop for WakeOnDrop<F> {
    fn drop(&mut self) {
        if let Some(notify) = self.0.take() {
            notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbcraft_diagram::sample;

    const SIZE: Point = Point::new(1_000.0, 700.0);

    fn ready() -> DiagramState {
        let (sender, receiver) = mpsc::channel();
        let mut state = DiagramState::open("x", sample::workshop(), move || {
            let _ = sender.send(());
        });
        receiver.recv().unwrap();
        state.poll();
        state
    }

    fn close(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor() {
        let mut camera = Camera {
            origin: Point::new(-120.0, 45.0),
            zoom: 0.8,
        };
        let cursor = Point::new(333.0, 222.0);
        let before = camera.to_world(cursor);
        for factor in [1.3, 0.4, 100.0, 0.0001] {
            camera.zoom_at(cursor, factor);
            assert!((MIN_ZOOM..=MAX_ZOOM).contains(&camera.zoom));
            assert!(close(before, camera.to_world(cursor)), "{camera:?}");
        }
    }

    #[test]
    fn fitting_shows_everything_without_enlarging() {
        let bounds = Rect::new(-500.0, 100.0, 4_000.0, 900.0);
        let seen = Camera::fitting(bounds, SIZE).visible(SIZE);
        assert!(seen.contains(bounds.min) && seen.contains(bounds.max));
        let small = Rect::new(0.0, 0.0, 50.0, 50.0);
        assert_eq!(Camera::fitting(small, SIZE).zoom, 1.0);
        assert!(Camera::fitting(Rect::default(), Point::default())
            .zoom
            .is_finite());
    }

    #[test]
    fn the_arrangement_arrives_from_another_thread() {
        let state = ready();
        assert!(state.scene.is_some() && !state.failed && !state.is_arranging());
        assert!(state.fit_pending);
    }

    #[test]
    fn a_trip_ends_exactly_at_its_destination() {
        let mut state = ready();
        state.go_to(3, SIZE, 10.0);
        assert!(state.advance_flight(10.1, SIZE));
        assert!(!state.advance_flight(11.0, SIZE));
        let rect = state.scene.as_ref().unwrap().table_rects()[3];
        assert!(close(state.camera.visible(SIZE).center(), rect.center()));
        assert_eq!(state.selected, Some(3));
    }

    #[test]
    fn search_puts_first_the_names_that_start_with_it() {
        let mut state = ready();
        let names = |state: &DiagramState| -> Vec<String> {
            let tables = &state.scene.as_ref().unwrap().graph().tables;
            let found = state.matches().into_iter();
            found.map(|i| tables[i].name.clone()).collect()
        };
        state.search = " PEDIDO".into();
        assert_eq!(names(&state), ["pedidos", "lineas_pedido"]);
        state.search = "almacen.l".into();
        assert_eq!(names(&state), ["lotes"]);
        state.search = "  ".into();
        assert!(names(&state).is_empty());
    }
}
