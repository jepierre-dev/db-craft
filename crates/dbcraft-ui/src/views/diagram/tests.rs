use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use dbcraft_diagram::{sample, DiagramGraph, Point};
use egui::{pos2, vec2, Event, Modifiers, PointerButton, Pos2, RawInput, Vec2};

use super::*;
use crate::state::{Camera, DiagramSource};
use crate::theme::ThemeMode;

/// The view in a window without a screen.
pub struct Window {
    pub ctx: egui::Context,
    pub diagram: DiagramState,
    pub size: Vec2,
    pub time: f64,
    pub requests: Vec<Request>,
}

impl Window {
    fn new(graph: DiagramGraph, size: Vec2) -> Self {
        Self::showing(DiagramSource::from_graph(graph), size)
    }

    pub fn showing(source: DiagramSource, size: Vec2) -> Self {
        let ctx = crate::test_frames::context();
        theme::fonts::install_fonts(&ctx);
        theme::apply_theme(&ctx, ThemeMode::Dark);
        let (sender, receiver) = mpsc::channel();
        let wake = Arc::new(move || {
            let _ = sender.send(());
        });
        let mut diagram = DiagramState::new("Prueba", DiagramView::All, wake);
        diagram.receive(source);
        diagram.draw(Vec::new(), true);
        receiver.recv().unwrap();
        let mut window = Self {
            ctx,
            diagram,
            size,
            time: 0.0,
            requests: Vec::new(),
        };
        for _ in 0..3 {
            window.frame(Vec::new());
        }
        window
    }

    pub fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.time += 1.0 / 60.0;
        let input = RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..RawInput::default()
        };
        let p = Palette::dark();
        let target = review::Target {
            name: "prueba".into(),
            refusal: None,
        };
        crate::test_frames::draw(&self.ctx, input, |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::new())
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let request = render(&mut self.diagram, ui, &p, true, &target);
                    self.requests.extend(request);
                });
        })
    }

    pub fn drag(&mut self, from: Pos2, to: Pos2) {
        self.drag_with(PointerButton::Primary, from, to);
    }

    fn drag_with(&mut self, button: PointerButton, from: Pos2, to: Pos2) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(from)]);
        self.frame(vec![button(from, true)]);
        self.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
        self.frame(vec![Event::PointerMoved(to)]);
        self.frame(vec![button(to, false)]);
    }

    pub fn table(&self, index: usize) -> dbcraft_diagram::Rect {
        self.diagram.scene.as_ref().unwrap().table_rects()[index]
    }

    /// Screen position of a point of the diagram. The canvas goes down to the bottom.
    pub fn screen(&self, point: Point) -> Pos2 {
        let camera = self.diagram.camera;
        let bar = self.size.y - self.canvas_height();
        pos2(
            (point.x - camera.origin.x) * camera.zoom,
            (point.y - camera.origin.y) * camera.zoom + bar,
        )
    }

    fn canvas_height(&self) -> f32 {
        self.diagram.canvas.y
    }
}

#[test]
fn an_idle_diagram_does_not_repaint() {
    let mut window = Window::new(sample::workshop(), vec2(1_200.0, 800.0));
    let mut delay = Duration::ZERO;
    for _ in 0..5 {
        let output = window.frame(Vec::new());
        delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    }
    assert_eq!(delay, Duration::MAX);
}

#[test]
fn dragging_a_table_moves_only_that_table() {
    let mut window = Window::new(sample::workshop(), vec2(1_200.0, 800.0));
    let (before, other) = (window.table(0), window.table(1));
    let camera = window.diagram.camera;
    let from = window.screen(before.center());
    window.drag(from, from + vec2(60.0, 40.0));
    let after = window.table(0);
    assert!((after.min.x - before.min.x - 60.0 / camera.zoom).abs() < 0.5);
    assert!((after.min.y - before.min.y - 40.0 / camera.zoom).abs() < 0.5);
    assert_eq!(window.table(1), other);
    assert_eq!(window.diagram.camera, camera);
    // Once, when it is dropped: that is when it is worth saving.
    assert_eq!(window.requests, [Request::Moved(0)]);
}

#[test]
fn dragging_the_background_moves_the_view() {
    let mut window = Window::new(sample::workshop(), vec2(1_200.0, 800.0));
    let (table, camera) = (window.table(0), window.diagram.camera);
    let corner = window.screen(window.diagram.scene.as_ref().unwrap().bounds().min);
    window.drag(corner + vec2(1.0, -8.0), corner + vec2(-50.0, -8.0));
    assert_eq!(window.table(0), table);
    assert!(window.diagram.camera.origin.x > camera.origin.x + 40.0);
}

#[test]
fn clicking_selects_and_clicking_outside_clears() {
    let mut window = Window::new(sample::workshop(), vec2(1_200.0, 800.0));
    let on_table = window.screen(window.table(2).center());
    window.drag(on_table, on_table);
    assert_eq!(window.diagram.selected, Some(2));
    window.time += 1.0;
    let outside = window.screen(window.diagram.scene.as_ref().unwrap().bounds().min);
    window.drag(outside - vec2(0.0, 8.0), outside - vec2(0.0, 8.0));
    assert_eq!(window.diagram.selected, None);
}

#[test]
fn the_search_never_covers_the_buttons() {
    // The narrowest window with the explorer open leaves about this much.
    let mut window = Window::new(sample::workshop(), vec2(550.0, 480.0));
    window.diagram.search = "pedidos".into();
    let output = window.frame(Vec::new());
    let find = |wanted: &str| {
        let mut shapes = output.shapes.iter();
        shapes.find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == wanted => Some((s.clip_rect, t.pos)),
            _ => None,
        })
    };
    let (field, _) = find("pedidos").unwrap();
    let (_, button) = find("−").unwrap();
    assert!(
        field.right() + 7.0 <= button.x - 7.0,
        "{field:?} {button:?}"
    );
}

/// Texts on the screen.
pub fn texts(window: &mut Window) -> Vec<String> {
    let output = window.frame(Vec::new());
    let texts = output.shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::Text(t) => Some(t.galley.text().to_string()),
        _ => None,
    });
    texts.collect()
}

#[test]
fn a_database_with_too_many_tables_offers_a_part_and_can_be_drawn_anyway() {
    let mut window = Window::new(sample::synthetic(301, 400), vec2(1_200.0, 800.0));
    assert!(window.diagram.scene.is_some(), "the user can insist");
    window.diagram.draw(Vec::new(), false);
    let shown = texts(&mut window);
    assert!(shown
        .iter()
        .any(|t| t == "Este diagrama tendría 301 tablas"));
    assert!(shown.iter().any(|t| t == "Dibujar las 301"));
}

#[test]
fn the_menu_of_a_table_leads_to_its_neighbours() {
    let mut window = Window::new(sample::workshop(), vec2(1_200.0, 800.0));
    let table = window.screen(window.table(2).center());
    window.drag_with(PointerButton::Secondary, table, table);
    let output = window.frame(Vec::new());
    let label = "Ver esta tabla y sus vecinas";
    let mut shapes = output.shapes.iter();
    let item = shapes.find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos),
        _ => None,
    });
    let item = item.expect("the menu is open") + vec2(5.0, 5.0);
    window.drag(item, item);
    let key = window.diagram.key(2).unwrap().clone();
    let view = DiagramView::Around {
        table: key,
        levels: 1,
    };
    assert_eq!(window.requests, [Request::SetView(view)]);
}

#[test]
fn what_is_not_drawn_is_said_on_the_screen() {
    use dbcraft_core::domain::schema::SchemaModel;
    use dbcraft_core::domain::schema::{ObjectId, OpaqueKind, OpaqueObject, QualifiedName};

    let mut model = SchemaModel::empty(dbcraft_core::EngineKind::Sqlite);
    model.opaque = ["a", "b"]
        .map(|name| OpaqueObject {
            id: ObjectId::from_name(name),
            kind: OpaqueKind::View,
            name: QualifiedName::new("main", name),
            parent: None,
            definition: None,
        })
        .into();
    // Even with nothing at all to draw.
    let mut window = Window::new(DiagramGraph::default(), vec2(1_200.0, 800.0));
    assert!(!texts(&mut window).iter().any(|t| t.contains("sin dibujar")));
    window.diagram.receive(DiagramSource::from_model(model));
    window.diagram.draw(Vec::new(), false);
    while window.diagram.is_arranging() {
        window.frame(Vec::new());
    }
    let shown = texts(&mut window);
    assert!(
        shown.iter().any(|t| t == "2 objetos sin dibujar"),
        "{shown:?}"
    );
}

/// `cargo test --release -p dbcraft-ui measure_frame -- --ignored --nocapture`
///
/// CPU time of a frame: input, layout, drawing and the triangles for the GPU.
#[test]
#[ignore = "a measurement, only meaningful in release"]
fn measure_frame() {
    crate::full_speed::ask_for_full_speed();
    let size = vec2(1_920.0, 1_080.0);
    let mut window = Window::new(sample::synthetic(500, 700), size);
    let bounds = window.diagram.scene.as_ref().unwrap().bounds();
    let canvas = Point::new(size.x, size.y);
    let fitted = window.diagram.camera.zoom;
    let selected = Some(0);
    for (name, zoom, selection) in [
        ("everything in view", fitted, None),
        ("everything, one selected", fitted, selected),
        ("names, zoom 0.30", 0.30, None),
        ("columns, zoom 0.55", 0.55, None),
        ("types, zoom 0.67 (most text)", 0.67, None),
        ("types, zoom 1.00", 1.0, None),
    ] {
        window.diagram.selected = selection;
        // With everything in view it only trembles, so that nothing leaves the window.
        let travel = if zoom == fitted { 0.01 } else { 0.5 };
        for (motion, zooming) in [("panning", false), ("zooming", true)] {
            let mut times = Vec::new();
            for i in 0..240 {
                let t = i as f32 / 240.0;
                let center = Point::new(
                    bounds.center().x + bounds.width() * travel * (t - 0.5),
                    bounds.center().y,
                );
                let zoom = if zooming {
                    zoom * (1.0 - 0.15 * t)
                } else {
                    zoom
                };
                window.diagram.camera = Camera::centered(center, zoom, canvas);
                let start = Instant::now();
                let output = window.frame(Vec::new());
                let triangles = window
                    .ctx
                    .tessellate(output.shapes, output.pixels_per_point);
                times.push(start.elapsed().as_secs_f64() * 1e3);
                std::hint::black_box(triangles);
            }
            times.sort_by(f64::total_cmp);
            println!(
                "{name:30} {motion}: median {:.2} ms, p95 {:.2}, max {:.2}",
                times[120], times[228], times[239]
            );
        }
    }
}

#[test]
fn the_minimap_is_only_offered_when_there_is_one_to_show() {
    let mut window = Window::new(sample::workshop(), Vec2::new(1_200.0, 800.0));
    let press = |window: &mut Window, label: &str| {
        let output = window.frame(Vec::new());
        let button = output.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        });
        let pos = button.expect(label);
        window.requests.clear();
        window.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            window.frame(vec![Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        let asked = window.requests.iter();
        asked
            .filter(|r| matches!(r, Request::ToggleMinimap))
            .count()
    };
    // Everything is in view when it opens, so there is nothing to hide.
    assert!(window.diagram.minimap);
    assert_eq!(press(&mut window, "Mostrar minimapa"), 0);

    window.diagram.camera.zoom = 2.0;
    window.frame(Vec::new());
    assert_eq!(press(&mut window, "Ocultar minimapa"), 1);
    window.diagram.minimap = false;
    assert_eq!(press(&mut window, "Mostrar minimapa"), 1);

    window.size = Vec2::new(1_200.0, 200.0);
    window.frame(Vec::new());
    assert_eq!(press(&mut window, "Mostrar minimapa"), 0);
}

#[test]
fn a_refresh_that_fails_is_said_over_the_old_drawing() {
    let mut window = Window::new(sample::workshop(), vec2(1100.0, 700.0));
    let says = |window: &mut Window, wanted: &str| {
        let output = window.frame(Vec::new());
        output.shapes.iter().any(|shape| match &shape.shape {
            egui::Shape::Text(text) => text.galley.text().contains(wanted),
            _ => false,
        })
    };
    let config = dbcraft_core::ConnectionConfig::sqlite_memory("x");
    window.diagram.connection = Some(config);
    window.diagram.read_at = Some(Instant::now());
    assert!(says(&mut window, "Leído"));
    window.diagram.error = Some("se cayó".to_string());
    for _ in 0..600 {
        window.frame(Vec::new());
    }
    assert!(says(&mut window, "No se pudo actualizar: esto se leyó"));
    assert!(says(&mut window, "Actualizar"));
    assert!(window.diagram.scene.is_some());

    // That it cannot be arranged is something else.
    window.diagram.error = None;
    window.diagram.layout_error = Some("sin hilos".to_string());
    assert!(says(&mut window, "No se pudo ordenar el diagrama"));
    assert!(!says(&mut window, "No se pudo actualizar"));
}
