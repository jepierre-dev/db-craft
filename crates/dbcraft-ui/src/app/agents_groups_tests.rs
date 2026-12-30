//! The connections of «Agentes de IA» in their groups: what is said about each one, folding them,
//! finding one among hundreds, and telling apart two with the same name.

use dbcraft_core::{AgentAccess, ConnectionConfig};
use dbcraft_storage::AgentCall;
use egui::{Event, Key, Modifiers, MouseWheelUnit, Pos2, Vec2};

use super::agents_tests::Panel;
use super::tests::Harness;
use crate::app::DbCraftApp;
use crate::state::write_review::samples::{proposal, Sample};
use crate::theme::ThemeMode;

const NONE: Modifiers = Modifiers::NONE;

fn postgres(name: &str, group: Option<&str>, tag: Option<&str>) -> ConnectionConfig {
    let host = format!("{name}.acme");
    let mut config = ConnectionConfig::postgres(name, &host, 5432, "app", "ana", None);
    config.group = group.map(str::to_string);
    config.color_tag = tag.map(str::to_string);
    config
}

fn allow(panel: &mut Panel, config: &ConnectionConfig, level: AgentAccess) {
    panel.store.set_agent_access(config.id, level).unwrap();
    panel.wait_for_grant(config.id, level);
}

/// The texts on screen that are one of these, from top to bottom.
fn in_order(panel: &mut Panel, wanted: &[&str]) -> Vec<String> {
    let mut found = panel.texts();
    found.retain(|(text, _)| wanted.contains(&text.as_str()));
    found.sort_by(|(_, a), (_, b)| a.y.total_cmp(&b.y));
    found.into_iter().map(|(text, _)| text).collect()
}

/// What a screen reader is told: the name of each control and whether it is unfolded.
fn announced(h: &mut Harness) -> Vec<(String, Option<bool>)> {
    h.ctx.enable_accesskit();
    let output = h.frame(Vec::new(), NONE);
    let tree = output.platform_output.accesskit_update.unwrap();
    let nodes = tree.nodes.iter();
    nodes
        .filter_map(|(_, node)| Some((node.label()?.to_string(), node.is_expanded())))
        .collect()
}

fn focused(h: &Harness) -> Option<egui::Response> {
    let id = h.ctx.memory(|m| m.focused())?;
    h.ctx.read_response(id)
}

fn tab(h: &mut Harness) {
    h.key(NONE, Key::Tab);
    h.frame(Vec::new(), NONE);
}

#[test]
fn the_groups_are_those_of_the_explorer_and_never_hide_a_permission() {
    let all = [
        postgres("suelta", None, None),
        postgres("cliente", Some("Clientes"), Some("staging")),
        postgres("taller", Some("Desarrollo"), Some("dev")),
        postgres("ensayos", Some("Desarrollo"), Some("dev")),
        postgres("ventas", Some("Producción"), Some("prod")),
    ];
    let mut panel = Panel::open(&all.each_ref());
    allow(&mut panel, &all[2], AgentAccess::Write);
    allow(&mut panel, &all[4], AgentAccess::Schema);
    let expected = [
        "Producción",
        "ventas",
        "Desarrollo",
        "taller",
        "ensayos",
        "Clientes",
        "cliente",
        "Sin grupo",
        "suelta",
    ];
    // The environment of a connection can have the name of a group: the first one is the group.
    let shown = in_order(&mut panel, &expected);
    let first = |name: &str| shown.iter().position(|text| text == name).unwrap();
    let is_sorted = expected.windows(2).all(|w| first(w[0]) < first(w[1]));
    assert!(is_sorted, "{shown:?}");
    let names = ["ventas", "taller", "ensayos", "cliente", "suelta"];
    let in_panel = in_order(&mut panel, &names);
    panel.h.app.toggle_agents();
    assert_eq!(in_order(&mut panel, &names), in_panel, "as in the explorer");
    panel.h.app.toggle_agents();

    for text in [
        "1 de 2 · hasta Escritura",
        "1 de 1 · hasta Solo esquema",
        "0 de 1",
    ] {
        assert!(panel.sees(text), "{text}");
    }
    let header = panel.place("1 de 2 · hasta Escritura");
    panel.h.click_at(header);
    panel.h.pause(1.0);
    assert!(!panel.sees("taller") && !panel.sees("ensayos"));
    assert!(panel.sees("1 de 2 · hasta Escritura") && panel.sees("ventas"));
    let name = "Desarrollo, 1 de 2 · hasta Escritura".to_string();
    assert!(announced(&mut panel.h).contains(&(name.clone(), Some(false))));

    // Still folded when the panel comes back, and only here.
    panel.h.app.toggle_agents();
    assert!(panel.sees("taller"), "the explorer has its own");
    panel.h.app.toggle_agents();
    assert!(!panel.sees("taller"));
    // What the filter finds is in sight, and then all is as it was.
    panel.h.app.agents.filter.text = "taller".to_string();
    assert!(panel.sees("taller.acme") && !panel.sees("ensayos"));
    assert!(panel.sees("1 de 2 · hasta Escritura") && !panel.sees("ventas"));
    assert!(panel.sees("El filtro oculta 1 conexión permitida."));
    panel.h.app.agents.filter.text.clear();
    assert!(!panel.sees("taller"));

    // The keyboard does the same.
    for _ in 0..80 {
        tab(&mut panel.h);
        if focused(&panel.h).is_some_and(|r| r.rect.contains(header)) {
            break;
        }
    }
    panel.h.key(NONE, Key::Space);
    panel.h.pause(1.0);
    assert!(panel.sees("taller"));
    assert!(announced(&mut panel.h).contains(&(name, Some(true))));
}

#[test]
fn each_row_says_its_environment_its_server_and_if_it_is_read_only() {
    let mut read_only = postgres("informes", None, Some("staging"));
    read_only.read_only = true;
    let all = [
        read_only,
        postgres("ventas", None, Some("prod")),
        postgres("nueva", None, None),
        postgres("rara", None, Some("demo")),
    ];
    let mut panel = Panel::open(&all.each_ref());
    for text in [
        "Staging",
        "Solo lectura",
        "Producción",
        "Sin entorno",
        "demo",
        "ventas.acme:5432 · app",
    ] {
        assert!(panel.sees(text), "{text}");
    }
}

#[test]
fn two_connections_with_the_same_name_are_told_apart() {
    let dev = postgres("ventas", Some("Desarrollo"), Some("dev"));
    let prod = postgres("ventas", Some("Producción"), Some("prod"));
    let mut panel = Panel::open(&[&dev, &prod]);
    let said = announced(&mut panel.h);
    for name in [
        "ventas · Desarrollo: Lectura",
        "ventas · Producción: Lectura",
    ] {
        assert!(said.iter().any(|(n, _)| n == name), "{name} in {said:?}");
    }

    let read = AgentAccess::Read;
    panel.h.app.request_agent_access(prod.id, read);
    assert!(panel.sees("lean filas de «ventas», del grupo «Producción»?"));
    panel.h.key(NONE, Key::Escape);
    let write = AgentAccess::Write;
    panel.h.app.request_agent_access(dev.id, write);
    assert!(panel.sees("propongan cambios en «ventas», del grupo «Desarrollo»?"));
    panel.h.key(NONE, Key::Escape);

    let gone = postgres("borrada", None, None);
    for config in [&dev, &prod, &gone] {
        let call = AgentCall {
            connection: Some((config.id, config.name.clone())),
            tool: "describe_schema".to_string(),
            ..AgentCall::default()
        };
        panel.store.begin_agent_call(&call).unwrap();
    }
    panel.click("Actividad");
    let is_read = |app: &DbCraftApp| matches!(&app.agents.activity, Some(Ok(a)) if a.len() == 3);
    panel.h.wait_for("actividad", is_read);
    for text in [
        "· ventas · Desarrollo · No se identificó",
        "· ventas · Producción · No se identificó",
        "· borrada · No se identificó",
    ] {
        assert!(panel.sees(text), "{text}");
    }
    let oldest = match &panel.h.app.agents.activity {
        Some(Ok(entries)) => entries.last().cloned(),
        _ => None,
    };
    panel.h.app.agents.detail = oldest;
    panel.h.app.show_agents_tab(Default::default());
    assert!(
        panel.sees("ventas · Desarrollo · No se identificó"),
        "whole"
    );
}

#[test]
fn a_change_to_approve_says_the_group() {
    let mut h = Harness::in_memory();
    let mut change = proposal(Sample::default());
    change.set_group(Some("Clientes\u{202e}"));
    h.app.agent_writes.receive(change);
    assert!(h.sees("ventas · Clientes"), "in the notice");
    h.click("Revisar");
    // Marked as everything that somebody wrote.
    assert!(h.sees("· grupo") && h.sees("«Clientes⟦U+202E⟧»"));
}

fn many(n: usize) -> Vec<ConnectionConfig> {
    let groups = ["Producción", "Staging", "Desarrollo", "Clientes", "Local"];
    let tags = ["prod", "staging", "dev", "dev", "local"];
    let config = |i: usize| {
        let name = format!("base_{i:03}");
        postgres(&name, Some(groups[i % 5]), Some(tags[i % 5]))
    };
    (0..n).map(config).collect()
}

fn wheel(h: &mut Harness, at: Pos2, delta: f32) {
    let wheel = Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: Vec2::new(0.0, delta),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: NONE,
    };
    h.frame(vec![Event::PointerMoved(at), wheel], NONE);
    for _ in 0..60 {
        h.frame(Vec::new(), NONE);
    }
}

#[test]
fn among_hundreds_only_the_near_ones_are_drawn_and_all_can_be_reached() {
    let all = many(500);
    let mut panel = Panel::open(&all.iter().collect::<Vec<_>>());
    panel.h.pause(1.0);
    let drawn = |panel: &mut Panel| {
        let texts = panel.texts().into_iter();
        let names = texts.filter(|(t, _)| t.starts_with("base_") && t.len() == 8);
        names.count()
    };
    let count = drawn(&mut panel);
    assert!(count > 5 && count < 60, "{count}");

    // Tab brings into view the one it gets to, with its name.
    let mut seen = 0;
    for _ in 0..90 {
        tab(&mut panel.h);
        let field = focused(&panel.h).expect("never lost");
        if field.rect.left() < 320.0 && field.rect.top() > 250.0 {
            for _ in 0..30 {
                panel.h.frame(Vec::new(), NONE);
            }
            let field = focused(&panel.h).expect("never lost");
            let cut = field.rect.height() - field.interact_rect.height();
            assert!(cut < 1.0, "{:?} of {:?}", field.interact_rect, field.rect);
            seen += 1;
        }
    }
    assert!(seen > 40, "{seen}");
    // And it stays there when it is scrolled away.
    let before = focused(&panel.h).unwrap().id;
    let at = Pos2::new(100.0, 400.0);
    wheel(&mut panel.h, at, -9000.0);
    assert_eq!(panel.h.ctx.memory(|m| m.focused()), Some(before));

    wheel(&mut panel.h, at, -1.0e6);
    // «Clientes» goes after the usual groups.
    assert!(panel.sees("base_498"), "the last one");
    let count = drawn(&mut panel);
    assert!(count < 60, "{count}");
}

#[test]
fn all_fits_in_the_narrowest_window_and_in_both_themes() {
    let long = "Clientes del norte y del sur con un nombre que no cabe";
    let mut all = many(9);
    let tag = Some("una etiqueta larguísima de otro programa");
    all.push(postgres(&"b".repeat(80), Some(long), tag));
    all[9].read_only = true;
    let mut panel = Panel::open(&all.iter().collect::<Vec<_>>());
    allow(&mut panel, &all[2], AgentAccess::Write);
    allow(&mut panel, &all[9], AgentAccess::Schema);
    for theme in [ThemeMode::Dark, ThemeMode::Light] {
        panel.h.app.theme_mode = theme;
        panel.h.screen = Vec2::new(860.0, 2400.0);
        panel.h.pause(1.0);
        let output = panel.h.frame(Vec::new(), NONE);
        let mut found = 0;
        for shape in &output.shapes {
            let egui::Shape::Text(text) = &shape.shape else {
                continue;
            };
            let rect = text.visual_bounding_rect();
            // What the panel lets see of it: at most, 45% of the window.
            let edge = shape.clip_rect.right();
            if edge < 860.0 * 0.46 && rect.top() > 60.0 && rect.bottom() < 2370.0 {
                let words = text.galley.text();
                assert!(rect.right() <= edge, "{words}: {rect:?}, {edge}");
                found += 1;
            }
        }
        assert!(found > 60, "{found}");
        assert!(panel.sees("1 de 1 · hasta Solo esquema"));
    }
}

/// `cargo test --release -p dbcraft-ui frame_time_with_500 -- --ignored --nocapture`
#[test]
#[ignore = "a measure"]
fn frame_time_with_500_connections() {
    for n in [10, 500] {
        let all = many(n);
        let mut panel = Panel::open(&all.iter().collect::<Vec<_>>());
        panel.h.pause(1.0);
        for filter in ["", "acme"] {
            panel.h.app.agents.filter.text = filter.to_string();
            let start = std::time::Instant::now();
            panel.h.frame(Vec::new(), NONE);
            let first = start.elapsed();
            panel.h.pause(1.0);
            let start = std::time::Instant::now();
            for _ in 0..100 {
                panel.h.frame(Vec::new(), NONE);
            }
            let each = start.elapsed() / 100;
            println!("{n}, «{filter}»: first {first:?}, then {each:?}");
        }
    }
}
