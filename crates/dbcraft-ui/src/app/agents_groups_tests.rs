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
    assert!(panel.sees("lean filas de esta conexión?") && panel.sees("«Producción»"));
    panel.h.key(NONE, Key::Escape);
    let write = AgentAccess::Write;
    panel.h.app.request_agent_access(dev.id, write);
    assert!(panel.sees("propongan cambios en esta conexión?") && panel.sees("«Desarrollo»"));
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
        "· ventas · grupo «Desarrollo» · No se identificó",
        "· ventas · grupo «Producción» · No se identificó",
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
    assert!(panel.sees("El grupo es el que la conexión tiene ahora."));
    assert!(
        panel.sees("ventas · grupo «Desarrollo» · No se identificó"),
        "whole"
    );
}

#[test]
fn a_change_to_approve_says_the_group() {
    let mut h = Harness::in_memory();
    let mut change = proposal(Sample::default());
    change.set_group(Some("Clientes\u{202e}"));
    h.app.agent_writes.receive(change);
    assert!(h.sees("ventas · grupo «Clientes⟦U+202E⟧»"), "in the notice");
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

#[test]
fn what_each_search_finds_is_in_sight() {
    let all = many(12);
    let mut panel = Panel::open(&all.iter().collect::<Vec<_>>());
    let look_for = |panel: &mut Panel, text: &str| {
        panel.h.app.agents.filter.text = text.to_string();
        panel.h.pause(1.0);
    };
    // Both are in «Producción».
    look_for(&mut panel, "base_005");
    let header = panel.place("0 de 3");
    panel.h.click_at(header);
    panel.h.pause(1.0);
    assert!(!panel.sees("base_005.acme"), "folded");
    look_for(&mut panel, "base_010");
    assert!(panel.sees("base_010.acme"));
    look_for(&mut panel, "base_005");
    assert!(panel.sees("base_005.acme"), "also the same one again");
}

/// Where all of that text is painted, and what is seen of it.
fn painted(h: &mut Harness, text: &str) -> Option<(egui::Rect, egui::Rect)> {
    let output = h.frame(Vec::new(), NONE);
    let mut shapes = output.shapes.iter().rev();
    shapes.find_map(|clipped| match &clipped.shape {
        egui::Shape::Text(shape) if shape.galley.text().contains(text) => {
            Some((shape.visual_bounding_rect(), clipped.clip_rect))
        }
        _ => None,
    })
}

fn is_whole(h: &mut Harness, text: &str) -> bool {
    painted(h, text).is_some_and(|(rect, clip)| clip.contains_rect(rect))
}

#[test]
fn a_whole_connection_is_in_sight_while_filtering_in_the_smallest_window() {
    let mut all = many(12);
    all[0].name = "tienda".to_string();
    let mut panel = Panel::open(&all.iter().collect::<Vec<_>>());
    // All that can be there at the same time: the advice, a pending yes and a change that waits.
    allow(&mut panel, &all[1], AgentAccess::Write);
    allow(&mut panel, &all[0], AgentAccess::Read);
    panel
        .h
        .app
        .agent_writes
        .receive(proposal(Sample::default()));
    panel.h.app.show_agents_tab(Default::default());
    panel.h.screen = Vec2::new(860.0, 540.0);
    panel.h.pause(1.0);
    let last = "Confirmar la lectura...";
    assert!(!is_whole(&mut panel.h, last), "nothing to prove");
    panel.h.app.agents.filter.text = "tienda".to_string();
    panel.h.pause(1.0);
    for text in ["tienda", "Producción", "Sin acceso", last] {
        assert!(is_whole(&mut panel.h, text), "{text}");
    }
    assert!(
        is_whole(&mut panel.h, "Solo las permitidas"),
        "and the filter"
    );
}

#[test]
fn the_question_marks_strange_signs_and_says_where_it_goes() {
    let mut one = postgres("ventas\u{200b}", Some("Producción\u{202e}"), Some("dev"));
    one.host = Some("uno.acme".to_string());
    let mut other = one.clone();
    other.id = uuid::Uuid::new_v4();
    other.host = Some("dos.acme".to_string());
    let mut prod = one.clone();
    prod.id = uuid::Uuid::new_v4();
    prod.color_tag = Some("prod".to_string());
    prod.database = "nominas".to_string();
    let mut panel = Panel::open(&[&one, &other, &prod]);
    for (config, level, server, base) in [
        (
            &one,
            AgentAccess::Write,
            "uno.acme:5432",
            "app · usuario «ana»",
        ),
        (
            &other,
            AgentAccess::Write,
            "dos.acme:5432",
            "app · usuario «ana»",
        ),
        (
            &prod,
            AgentAccess::Read,
            "uno.acme:5432",
            "nominas · usuario «ana»",
        ),
    ] {
        panel.h.app.request_agent_access(config.id, level);
        for text in ["ventas⟦U+200B⟧", "«Producción⟦U+202E⟧»", server, base] {
            let texts = panel.texts();
            let after = texts
                .iter()
                .skip_while(|(t, _)| !t.starts_with("¿Permitir"));
            assert!(
                after.into_iter().any(|(t, _)| t.starts_with(text)),
                "{text}"
            );
        }
        panel.h.key(NONE, Key::Escape);
    }
}

/// The color of each piece of the text that contains that one.
fn colors(h: &mut Harness, text: &str) -> Vec<(String, egui::Color32)> {
    let output = h.frame(Vec::new(), NONE);
    let mut shapes = output.shapes.iter();
    let job = shapes.find_map(|clipped| match &clipped.shape {
        egui::Shape::Text(shape) if shape.galley.text().contains(text) => {
            Some(shape.galley.job.clone())
        }
        _ => None,
    });
    let job = job.unwrap_or_else(|| panic!("no «{text}»"));
    let sections = job.sections.iter();
    sections
        .map(|s| {
            let range = s.byte_range.start.0..s.byte_range.end.0;
            (job.text[range].to_string(), s.format.color)
        })
        .collect()
}

/// A name can say anything, but not with the color of what the application says.
#[test]
fn no_name_passes_for_a_group() {
    let real = postgres("ventas", Some("Producción"), Some("dev"));
    let fake = postgres("ventas · grupo «Producción»", None, Some("dev"));
    let text = "ventas · grupo «Producción»";
    let mut panel = Panel::open(&[&real, &fake]);
    panel
        .h
        .app
        .show_agents_tab(crate::state::agents::AgentsTab::Activity);
    let mut in_activity = Vec::new();
    let mut in_notice = Vec::new();
    let mut in_result = Vec::new();
    for (config, name) in [(&real, "ventas"), (&fake, text)] {
        let call = AgentCall {
            connection: Some((config.id, config.name.clone())),
            tool: "describe_schema".to_string(),
            ..AgentCall::default()
        };
        panel.store.clear_agent_activity().unwrap();
        panel.store.begin_agent_call(&call).unwrap();
        panel.h.wait_for("actividad", |app| {
            matches!(&app.agents.activity, Some(Ok(a)) if a.len() == 1
                && a[0].connection_name.as_deref() == Some(name))
        });
        in_activity.push(colors(&mut panel.h, text));

        let mut change = proposal(Sample {
            name,
            ..Sample::default()
        });
        change.set_group(config.group.as_deref());
        let id = change.id();
        let mut h = Harness::in_memory();
        h.app.agent_writes.receive(change);
        h.pause(1.0);
        in_notice.push(colors(&mut h, text));
        h.app.agent_writes.review();
        h.app.agent_writes.approve();
        let end = crate::state::write_review::WriteEnd::NotRun("no".to_string());
        h.app.agent_writes.finish(id, end);
        h.pause(1.0);
        in_result.push(h.sees("· grupo") && h.texts().iter().any(|(t, _)| t == "ventas"));
    }
    assert_ne!(in_activity[0], in_activity[1]);
    assert_ne!(in_notice[0], in_notice[1]);
    for pieces in [&in_activity, &in_notice] {
        let word = |pieces: &[(String, egui::Color32)]| {
            let found = pieces.iter().find(|(t, _)| t.contains("ventas"));
            found.unwrap().0.contains("grupo")
        };
        assert!(!word(&pieces[0]) && word(&pieces[1]), "{pieces:?}");
    }
    assert_eq!(in_result, [true, false], "each one apart");
}

#[test]
fn a_very_long_group_is_cut_and_the_buttons_stay_in_the_window() {
    let group = "muy largo ".repeat(300);
    let group = group.trim();
    let screen = Vec2::new(860.0, 540.0);
    let all = egui::Rect::from_min_size(Pos2::ZERO, screen);
    let is_inside = |h: &mut Harness, label: &str| {
        let (rect, clip) = painted(h, label).unwrap_or_else(|| panic!("no «{label}»"));
        assert!(
            all.contains_rect(rect) && clip.contains_rect(rect),
            "{label}: {rect:?}"
        );
    };
    let dev = postgres("ventas", Some(group), Some("dev"));
    let mut panel = Panel::open(&[&dev]);
    panel.h.screen = screen;
    panel.h.app.request_agent_access(dev.id, AgentAccess::Write);
    panel.h.pause(1.0);
    for label in [
        "Permitir proponer cambios",
        "Cancelar",
        "¿Permitir que",
        "«muy largo",
    ] {
        is_inside(&mut panel.h, label);
    }
    // Whole under the pointer.
    let (rect, _) = painted(&mut panel.h, "«muy largo").unwrap();
    let count = |h: &mut Harness| {
        let texts = h.texts();
        texts
            .iter()
            .filter(|(t, _)| t.starts_with("«muy largo"))
            .count()
    };
    assert_eq!(count(&mut panel.h), 1);
    panel
        .h
        .frame(vec![Event::PointerMoved(rect.center())], NONE);
    panel.h.pause(2.0);
    panel.h.pause(1.0);
    assert_eq!(count(&mut panel.h), 2, "the tooltip");
    panel.h.key(NONE, Key::Escape);

    let call = AgentCall {
        connection: Some((dev.id, dev.name.clone())),
        tool: "describe_schema".to_string(),
        ..AgentCall::default()
    };
    panel.store.begin_agent_call(&call).unwrap();
    panel
        .h
        .app
        .show_agents_tab(crate::state::agents::AgentsTab::Activity);
    panel.h.wait_for(
        "actividad",
        |app| matches!(&app.agents.activity, Some(Ok(a)) if a.len() == 1),
    );
    if let Some(Ok(entries)) = &panel.h.app.agents.activity {
        panel.h.app.agents.detail = entries.first().cloned();
    }
    panel.h.pause(1.0);
    is_inside(&mut panel.h, "Cerrar");

    let mut h = Harness::in_memory();
    h.screen = screen;
    let mut change = proposal(Sample::default());
    change.set_group(Some(group));
    let id = change.id();
    h.app.agent_writes.receive(change);
    h.pause(1.0);
    is_inside(&mut h, "Revisar");
    h.app.agent_writes.review();
    h.pause(1.0);
    h.pause(1.0);
    for label in [
        "Rechazar y quitar la escritura",
        "Aprobar y ejecutar",
        "«muy largo",
    ] {
        is_inside(&mut h, label);
    }
    assert!(!h.sees("No cabe todo"));
    h.app.agent_writes.approve();
    let end = crate::state::write_review::WriteEnd::NotRun("no".to_string());
    h.app.agent_writes.finish(id, end);
    h.pause(1.0);
    is_inside(&mut h, "Cerrar");
}
