//! Every text that names a key, in each system: pages, menus and what appears under the pointer.

use std::collections::BTreeSet;

use dbcraft_core::{ObjectKind, ObjectPath};
use dbcraft_design::Edit;
use dbcraft_storage::AppStore;
use egui::os::OperatingSystem;
use egui::{Event, FullOutput, Modifiers, PointerButton, Pos2, Shape, Vec2};

use super::design_flow_tests::{column, open_diagram};
use super::diagram_flow_tests::{run, settle};
use super::held_input_tests::{click, place};
use super::tests::Harness;
use crate::state::{CellPos, DiagramView, RunScope};
use crate::theme::keys_on;

const NONE: Modifiers = Modifiers::NONE;

struct Walk {
    h: Harness,
    seen: BTreeSet<String>,
}

impl Walk {
    fn look(&mut self, output: &FullOutput) {
        fn read(shape: &Shape, seen: &mut BTreeSet<String>) {
            match shape {
                Shape::Text(text) => {
                    let text = text.galley.text();
                    let names_a_key = ["Ctrl", "Cmd", "Alt", "Opción"];
                    if names_a_key.iter().any(|key| text.contains(key)) {
                        seen.insert(text.to_string());
                    }
                }
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| read(shape, seen)),
                _ => {}
            }
        }
        for clipped in &output.shapes {
            read(&clipped.shape, &mut self.seen);
        }
    }

    fn frame(&mut self, events: Vec<Event>) {
        let output = self.h.frame(events, NONE);
        self.look(&output);
    }

    /// The page, and what is told about each thing on it.
    fn hover_everything(&mut self) {
        for _ in 0..3 {
            self.frame(Vec::new());
        }
        let places: Vec<Pos2> = self.h.ctx.viewport(|viewport| {
            let widgets = &viewport.prev_pass.widgets;
            let rects = widgets.layers().flat_map(|(_, widgets)| widgets);
            rects.map(|w| w.interact_rect.center()).collect()
        });
        // Two things may be in the same place, and what is told takes some frames to appear.
        let places: BTreeSet<(i32, i32)> = places
            .into_iter()
            .map(|p| (p.x.round() as i32, p.y.round() as i32))
            .collect();
        for (x, y) in places {
            let place = Pos2::new(x as f32, y as f32);
            for _ in 0..4 {
                self.frame(vec![Event::PointerMoved(place)]);
            }
        }
    }

    fn right_click(&mut self, pos: Pos2) {
        self.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: NONE,
            }]);
        }
        for _ in 0..3 {
            self.frame(Vec::new());
        }
    }

    fn escape(&mut self) {
        self.h.key(NONE, egui::Key::Escape);
        self.frame(Vec::new());
    }
}

/// The texts with a key in all that can be seen.
fn walk(os: OperatingSystem) -> BTreeSet<String> {
    let ctx = egui::Context::default();
    ctx.set_os(os);
    let mut h = Harness::with_context(ctx, AppStore::open_in_memory().unwrap());
    h.screen = Vec2::new(1400.0, 900.0);
    h.ctx.all_styles_mut(|style| {
        style.interaction.tooltip_delay = 0.0;
        style.interaction.show_tooltips_only_when_still = false;
    });
    let mut w = Walk {
        h,
        seen: BTreeSet::new(),
    };
    assert!(!w.h.app.active_tab().unwrap().has_content(), "{os:?}");
    w.hover_everything();
    w.h.connect();
    w.h.app.tabs[0].large = true;
    w.hover_everything();
    w.h.app.tabs[0].large = false;
    w.h.app.open_command_palette();
    w.hover_everything();
    w.escape();

    // The menus of the console and of its text.
    let menu = place(&mut w.h, "SQL     ");
    click(&mut w.h, menu);
    w.hover_everything();
    w.escape();
    run(
        &mut w.h,
        "CREATE TABLE cosas (id INTEGER PRIMARY KEY, nombre TEXT)",
    );
    run(&mut w.h, "INSERT INTO cosas VALUES (1, 'uno')");
    w.h.write("SELECT nombre FROM cosas");
    let text = place(&mut w.h, "SELECT nombre FROM cosas");
    w.right_click(text);
    w.escape();
    // An accent apart from its letter, as in this one: it is not sure where the cursor is.
    w.h.app.tabs[0].cursor_is_sure = false;
    w.h.app.run_active_tab(RunScope::Current);
    w.frame(Vec::new());

    // A table, with the menu of a cell and the cell itself.
    w.h.app.run_active_tab(RunScope::All);
    settle(&mut w.h);
    let cell = place(&mut w.h, "uno");
    w.right_click(cell);
    w.escape();
    w.h.app.refresh_schema();
    w.h.wait_for("esquema", |app| !app.root_nodes.is_empty());
    let path = ObjectPath::new(ObjectKind::Table, vec!["cosas".to_string()]);
    w.h.app.open_table_preview(path);
    settle(&mut w.h);
    w.h.app.tabs[w.h.app.active_tab_idx].selected_cell = Some(CellPos { row: 0, col: 1 });
    w.hover_everything();

    open_diagram(&mut w.h, DiagramView::All);
    w.hover_everything();
    w.h.app.start_design();
    let drop = Edit::DropColumn(column(&w.h, "cosas", "nombre"));
    let diagram = w.h.app.diagram.as_mut().unwrap();
    diagram.edit(&drop).unwrap();
    w.hover_everything();
    w.h.app.diagram.as_mut().unwrap().undo();
    w.hover_everything();
    w.seen
}

#[test]
fn every_text_names_the_keys_of_its_system() {
    let on = |os| std::thread::spawn(move || walk(os));
    let (windows, mac) = (on(OperatingSystem::Windows), on(OperatingSystem::Mac));
    let (windows, mac) = (windows.join().unwrap(), mac.join().unwrap());
    // One of each place, or the walk would be leaving some out.
    for text in [
        "Escribe tu consulta SQL y pulsa Ctrl+Enter",
        "Escribe SQL y pulsa Ctrl+Enter",
        "Explorador (Ctrl+B)",
        "Nueva consola SQL (Ctrl+T)",
        "Cerrar pestaña (Ctrl+W)",
        "conexiones y acciones (Ctrl+K)",
        "Ctrl+K para buscar",
        "Todo el script: Ctrl+Mayús+Enter",
        "Ctrl+Enter sigue ejecutando",
        "Guardar como... (Ctrl+Mayús+S)",
        "Con Ctrl+Espacio",
        "Formatear (Ctrl+Alt+L)",
        "Comentar línea (Ctrl+/)",
        "Seleccionar todo (Ctrl+A)",
        "Ejecutar todo (Ctrl+Mayús+Enter).",
        "Ctrl+Enter. No se escribe",
        "Buscar tabla (Ctrl+F)",
        "(Ctrl+Z)",
        "(Ctrl+Y)",
        "No aplica nada todavía. (Ctrl+Enter)",
        "Alt y flechas",
        "Ctrl + rueda",
    ] {
        assert!(windows.iter().any(|seen| seen.contains(text)), "{text}");
    }
    assert!(!windows.iter().any(|seen| seen.contains("Cmd")));
    let translated = windows
        .iter()
        .map(|text| keys_on(OperatingSystem::Mac, text));
    assert_eq!(mac, translated.collect());
    assert!(mac.contains("Cmd+Enter") && mac.contains("Ctrl+Espacio"));
}
