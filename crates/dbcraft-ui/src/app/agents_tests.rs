//! The whole «Agentes de IA» panel, clicked through without a window. Always in a temporary
//! folder: never with the settings of any real application.
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::{AgentAccess, AgentGrant, ConnectionConfig, DbValue};
use dbcraft_mcp::clients::{ClientKind, ClientPaths, ClientStatus, ServerEntry};
use dbcraft_storage::{AgentCall, AgentOutcome, AppStore, MemorySecretStore};
use egui::{
    Event, Key, Modifiers, OutputCommand, PointerButton, Pos2, Shape, ViewportEvent, ViewportId,
};
use uuid::Uuid;

use super::tests::{Harness, TempDir};
use crate::runtime::agents::{AgentApps, AgentRequest, FindApps};
use crate::state::agents::AgentsTab;
use crate::state::ConfirmedAction;

const SECRET: &str = "clave-de-otro-servidor";
const PRIVACY: &str = "Lo que un agente lee se envía al proveedor de su modelo.";

fn store(dir: &Path) -> AppStore {
    let secrets = Arc::new(MemorySecretStore::new());
    AppStore::open_at_path(&dir.join("db.sqlite"), secrets).unwrap()
}

fn apps_in(dir: &Path) -> FindApps {
    let (home, command) = (dir.join("home"), dir.join("dbcraft-mcp"));
    Arc::new(move || AgentApps {
        paths: Some(ClientPaths::under(&home)),
        entry: Some(ServerEntry {
            command: command.clone(),
            data_dir: None,
        }),
    })
}

struct Panel {
    h: Harness,
    /// Another view of the same database, like the one the server has.
    store: AppStore,
    dir: TempDir,
}

impl Panel {
    fn open(connections: &[&ConnectionConfig]) -> Self {
        let dir = TempDir::new();
        let store = store(&dir.0);
        for connection in connections {
            store.save_connection(connection).unwrap();
        }
        let mut h = Harness::new(self::store(&dir.0));
        h.app.find_agent_apps = apps_in(&dir.0);
        h.app.toggle_agents();
        h.wait_for("permisos", |app| app.agents.access.is_some());
        Self { h, store, dir }
    }

    /// Texts of a new frame, with the center of each one.
    fn texts(&mut self) -> Vec<(String, Pos2)> {
        fn collect(shape: &Shape, found: &mut Vec<(String, Pos2)>) {
            match shape {
                Shape::Text(text) => {
                    let center = text.visual_bounding_rect().center();
                    found.push((text.galley.text().to_string(), center));
                }
                Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, found)),
                _ => {}
            }
        }
        // The first one lays out what is new and the second one paints it.
        self.h.frame(Vec::new(), Modifiers::NONE);
        let output = self.h.frame(Vec::new(), Modifiers::NONE);
        let mut found = Vec::new();
        let shapes = output.shapes.iter();
        shapes.for_each(|s| collect(&s.shape, &mut found));
        assert!(found.iter().all(|(text, _)| !text.contains(SECRET)));
        found
    }

    fn sees(&mut self, text: &str) -> bool {
        self.texts().iter().any(|(t, _)| t.contains(text))
    }

    /// Presses the last control with exactly this text: a dialog is painted after the panel.
    fn click(&mut self, text: &str) {
        self.click_and_get_copied(text);
    }

    /// Where the last control with exactly this text is.
    fn place(&mut self, text: &str) -> Pos2 {
        let texts = self.texts();
        let found = texts.iter().rfind(|(t, _)| t == text);
        found
            .unwrap_or_else(|| panic!("no «{text}» in {texts:?}"))
            .1
    }

    fn click_and_get_copied(&mut self, text: &str) -> Option<String> {
        // Two different clicks, not a double one.
        self.h.pause(1.0);
        let pos = self.place(text);
        self.click_at(pos)
    }

    fn click_at(&mut self, pos: Pos2) -> Option<String> {
        self.h
            .frame(vec![Event::PointerMoved(pos)], Modifiers::NONE);
        let mut copied = None;
        for pressed in [true, false] {
            let event = Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let output = self.h.frame(vec![event], Modifiers::NONE);
            for command in output.platform_output.commands {
                if let OutputCommand::CopyText(text) = command {
                    copied = Some(text);
                }
            }
        }
        copied
    }

    fn close_window(&mut self) {
        let mut input = egui::RawInput::default();
        let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
        viewport.events.push(ViewportEvent::Close);
        self.h.frame_with(input);
    }

    fn grant(&self, id: Uuid) -> AgentGrant {
        self.store.agent_grant(id).unwrap()
    }

    fn wait_for_grant(&mut self, id: Uuid, level: AgentAccess) {
        self.h.wait_for("permiso", |app| {
            let Some(Ok(access)) = &app.agents.access else {
                return false;
            };
            let mut all = access.connections.iter();
            all.any(|c| c.id == id && c.grant.level == level)
        });
    }

    fn status(&self, kind: ClientKind) -> ClientStatus {
        let apps = &self.h.app.agents.apps.as_ref().unwrap().apps;
        apps.iter().find(|a| a.kind == kind).unwrap().status.clone()
    }

    fn wait_for_note(&mut self, text: &str) {
        self.h.wait_for(text, |app| {
            app.agents.busy.is_none() && app.agents.notes.values().any(|n| n.text.contains(text))
        });
    }
}

fn connection(name: &str, tag: &str) -> ConnectionConfig {
    let mut config = ConnectionConfig::sqlite_file(name, "ventas.db");
    config.color_tag = Some(tag.to_string());
    config
}

#[test]
fn everything_starts_off_and_the_warning_never_goes_away() {
    let dev = connection("taller", "dev");
    let mut panel = Panel::open(&[&dev]);
    assert!(panel.sees("no pueden usar ninguna conexión"));
    assert!(!panel.store.agents_enabled().unwrap());
    for tab in ["Acceso", "Aplicaciones", "Actividad"] {
        panel.click(tab);
        assert!(panel.sees(PRIVACY), "{tab}");
    }

    panel.click("Acceso");
    panel.click("Permitir el acceso de agentes de IA");
    panel.h.wait_for("encendido", |app| app.agents.is_enabled());
    assert!(panel.sees("Ninguna conexión permitida todavía"));
    panel.click("Lectura");
    panel.wait_for_grant(dev.id, AgentAccess::Read);
    assert!(panel.h.app.confirmation.is_none());
    assert_eq!(panel.store.connections_for_agents().unwrap().len(), 1);

    panel.click("Permitir el acceso de agentes de IA");
    panel.h.wait_for("apagado", |app| !app.agents.is_enabled());
    assert!(panel.store.connections_for_agents().unwrap().is_empty());
    assert!(panel.sees("se conservan"));
    assert_eq!(panel.grant(dev.id).level, AgentAccess::Read);
}

#[test]
fn reading_production_needs_its_own_yes() {
    let prod = connection("ventas", "prod");
    let mut panel = Panel::open(&[&prod]);
    panel.click("Lectura");
    let question = "¿Permitir que los agentes lean filas de «ventas»?";
    assert!(panel.sees(question));
    assert_eq!(panel.grant(prod.id).level, AgentAccess::None, "not yet");
    panel.h.key(Modifiers::NONE, Key::Escape);
    assert!(!panel.sees(question));

    panel.click("Lectura");
    panel.click("Permitir la lectura");
    panel.wait_for_grant(prod.id, AgentAccess::Read);
    assert!(panel.grant(prod.id).production_read_confirmed);
    assert!(panel.sees("Lectura de producción confirmada."));

    // Pointing it to another database asks again.
    let mut moved = prod.clone();
    moved.database = "nominas.db".to_string();
    panel.store.save_connection(&moved).unwrap();
    panel.h.wait_for("otra base", |app| {
        let Some(Ok(access)) = &app.agents.access else {
            return false;
        };
        access.connections.iter().any(|c| c.needs_confirmation())
    });
    assert!(panel.sees("falta confirmar la lectura"));
    panel.click("Confirmar la lectura...");
    // Meanwhile it stops being the production of the question.
    moved.color_tag = Some("dev".to_string());
    panel.store.save_connection(&moved).unwrap();
    panel.click("Permitir la lectura");
    // Not the change itself, which the panel may have read before the answer.
    let notice = "La conexión ha cambiado. Revisa su permiso.";
    panel.h.wait_for("aviso", |app| {
        let mut messages = app.messages.entries().iter();
        messages.any(|m| m.text == notice)
    });
    assert!(panel.sees(notice));
    assert!(!panel.grant(prod.id).production_read_confirmed);
}

#[test]
fn proposing_changes_needs_its_own_yes() {
    let dev = connection("taller", "dev");
    let mut panel = Panel::open(&[&dev]);
    let question = "¿Permitir que los agentes propongan cambios en «taller»?";
    for answer in [Key::Enter, Key::Escape] {
        panel.click("Escritura");
        assert!(panel.sees(question));
        assert!(panel.sees("no se ejecuta nada sin que lo apruebes"));
        assert!(panel.sees("También podrán consultar sus filas"));
        panel.h.pause(1.0);
        // Enter is «Cancelar», where the keyboard starts.
        panel.h.key(Modifiers::NONE, answer);
        assert!(!panel.sees(question));
        settle(&mut panel);
        assert_eq!(panel.grant(dev.id), AgentGrant::default(), "{answer:?}");
    }

    // The connection changes with the question open: it was not for this one.
    panel.click("Escritura");
    let mut moved = dev.clone();
    moved.database = "nominas.db".to_string();
    panel.store.save_connection(&moved).unwrap();
    panel.click("Permitir proponer cambios");
    let notice = "La conexión ha cambiado. Revisa su permiso.";
    panel.h.wait_for("aviso", |app| {
        let mut messages = app.messages.entries().iter();
        messages.any(|m| m.text == notice)
    });
    assert_eq!(panel.grant(dev.id).level, AgentAccess::None);

    panel.h.wait_for("otra base", |app| {
        let Some(Ok(access)) = &app.agents.access else {
            return false;
        };
        access.connections[0].target.database == "nominas.db"
    });
    panel.click("Escritura");
    panel.click("Permitir proponer cambios");
    panel.wait_for_grant(dev.id, AgentAccess::Write);
    assert!(panel.sees("Solo se hacen los que apruebes."));
    // Going down asks nothing.
    panel.click("Lectura");
    panel.wait_for_grant(dev.id, AgentAccess::Read);
    panel.click("Escritura");
    assert!(panel.sees(question));
    assert!(!panel.sees("También podrán consultar sus filas"));
}

/// The answer arrives when another window has already taken the permission away.
#[test]
fn an_open_question_gives_nothing_back() {
    for (tag, option, accept) in [
        ("prod", "Lectura", "Permitir la lectura"),
        ("dev", "Escritura", "Permitir proponer cambios"),
    ] {
        let config = connection("ventas", tag);
        let mut panel = Panel::open(&[&config]);
        let schema = AgentAccess::Schema;
        panel.store.set_agent_access(config.id, schema).unwrap();
        panel.wait_for_grant(config.id, schema);
        panel.click(option);
        let none = AgentAccess::None;
        panel.store.set_agent_access(config.id, none).unwrap();
        panel.click(accept);
        let notice = "El permiso de esta conexión cambió mientras tanto";
        panel.h.wait_for("aviso", |app| {
            let mut messages = app.messages.entries().iter();
            messages.any(|m| m.text.starts_with(notice))
        });
        assert_eq!(panel.grant(config.id), AgentGrant::default(), "{tag}");
    }
}

#[test]
fn where_changes_cannot_be_proposed_it_says_why() {
    let mut read_only = connection("ventas", "dev");
    read_only.read_only = true;
    let mut unmarked = connection("ventas", "dev");
    unmarked.color_tag = None;
    let prod = connection("ventas", "prod");
    for (config, why) in [
        (read_only, "desmarca «Solo lectura»"),
        (unmarked, "elige uno en «Color»"),
        (prod, "nunca pueden proponer cambios en producción"),
    ] {
        let mut panel = Panel::open(&[&config]);
        assert!(!panel.sees(why));
        panel.click("Escritura");
        assert!(panel.h.app.confirmation.is_none() && panel.sees(why));
        settle(&mut panel);
        assert_eq!(panel.grant(config.id), AgentGrant::default());
        panel.click("Solo esquema");
        panel.wait_for_grant(config.id, AgentAccess::Schema);
        assert!(!panel.sees(why));
    }
}

/// Leaves time for anything that was asked by mistake to reach the disk.
fn settle(panel: &mut Panel) {
    panel.h.app.show_agents_tab(AgentsTab::Apps);
    panel.h.app.agents.apps = None;
    panel.h.app.ask_agents(AgentRequest::ReadApps);
    panel
        .h
        .wait_for("aplicaciones", |app| app.agents.apps.is_some());
    panel.h.app.show_agents_tab(AgentsTab::Access);
}

#[test]
fn no_way_of_saying_no_gives_more_than_there_was() {
    for (level, safe_answer) in [
        (AgentAccess::None, "Mantener sin acceso"),
        (AgentAccess::Schema, "Mantener solo el esquema"),
    ] {
        let prod = connection("ventas", "prod");
        let mut panel = Panel::open(&[&prod]);
        panel.store.set_agent_access(prod.id, level).unwrap();
        panel.wait_for_grant(prod.id, level);
        let before = panel.grant(prod.id);
        for answer in ["button", "enter", "escape", "close"] {
            panel.click("Lectura");
            assert!(panel.sees(safe_answer), "{level:?}");
            panel.h.pause(1.0);
            match answer {
                "button" => panel.click(safe_answer),
                "enter" => panel.h.key(Modifiers::NONE, Key::Enter),
                "escape" => panel.h.key(Modifiers::NONE, Key::Escape),
                _ => {}
            }
            assert_eq!(panel.h.app.confirmation.is_some(), answer == "close");
            settle(&mut panel);
            assert_eq!(panel.grant(prod.id), before, "{level:?}, {answer}");
        }

        // The window closes with the question open.
        panel.close_window();
        eframe::App::on_exit(&mut panel.h.app, None);
        assert_eq!(panel.grant(prod.id), before, "{level:?}");
    }
}

#[test]
fn closing_with_unsaved_work_replaces_the_question_without_accepting_it() {
    let prod = connection("ventas", "prod");
    let mut panel = Panel::open(&[&prod]);
    panel.click("Lectura");
    panel.h.app.confirmation.as_ref().expect("the question");
    let changes = &mut panel.h.app.tabs[0].changes;
    changes.stage_update(0, 1, DbValue::Null);
    panel.close_window();
    if panel.h.app.confirmation.is_none() {
        // The consoles were still being saved: it asks when that is answered.
        let is_saved = |app: &crate::app::DbCraftApp| app.autosave.unanswered == 0;
        panel.h.wait_for("guardado", is_saved);
        panel.close_window();
    }
    let action = panel.h.app.confirmation.as_ref().map(|c| &c.action);
    assert!(matches!(action, Some(ConfirmedAction::CloseApp)));
    panel.h.key(Modifiers::NONE, Key::Escape);
    settle(&mut panel);
    assert_eq!(panel.grant(prod.id), AgentGrant::default());
}

#[test]
fn a_held_key_or_a_double_click_gives_one_order() {
    let prod = connection("ventas", "prod");
    let mut panel = Panel::open(&[&prod]);
    let hold = |panel: &mut Panel, modifiers, key| {
        for _ in 0..5 {
            panel.h.press(modifiers, key);
            settle(panel);
        }
        panel.h.release(key);
    };

    // As if the first click had opened the question under the pointer.
    panel.click("Lectura");
    let accept = panel.place("Permitir la lectura");
    panel.h.key(Modifiers::NONE, Key::Escape);
    panel.h.pause(1.0);
    panel.click_at(accept);
    panel.h.app.request_agent_access(prod.id, AgentAccess::Read);
    panel.click_at(accept);
    assert!(panel.h.app.confirmation.is_some());
    panel.h.key(Modifiers::NONE, Key::Escape);
    settle(&mut panel);
    assert_eq!(panel.grant(prod.id), AgentGrant::default());

    // Tab goes on moving while it is held, and Enter opens the question without answering it.
    let level = panel.place("Lectura");
    for key in [Key::Enter, Key::Space] {
        hold_tab_until(&mut panel, level);
        for _ in 0..5 {
            panel.h.press(Modifiers::NONE, key);
            panel.h.frame(Vec::new(), Modifiers::NONE);
        }
        assert!(panel.h.app.confirmation.is_some(), "{key:?}");
        panel.h.release(key);
        panel.h.key(Modifiers::NONE, Key::Escape);
        assert_eq!(panel.grant(prod.id), AgentGrant::default());
    }

    // It would open and close the panel over and over.
    hold(&mut panel, Modifiers::COMMAND, Key::B);
    assert!(!panel.h.app.agents.open);
}

/// Holds Tab until the control at that place has the keyboard.
fn hold_tab_until(panel: &mut Panel, at: Pos2) {
    for _ in 0..80 {
        let id = panel.h.ctx.memory(|m| m.focused());
        let response = id.and_then(|id| panel.h.ctx.read_response(id));
        if response.is_some_and(|r| r.rect.contains(at)) {
            panel.h.release(Key::Tab);
            return;
        }
        panel.h.press(Modifiers::NONE, Key::Tab);
        panel.h.frame(Vec::new(), Modifiers::NONE);
    }
    panic!("Tab does not reach {at:?}");
}

#[test]
fn holding_a_key_goes_on_writing_in_the_filter() {
    let all: Vec<_> = (1..=9)
        .map(|n| connection(&format!("Base {n}"), "dev"))
        .collect();
    let mut panel = Panel::open(&all.iter().collect::<Vec<_>>());
    panel.click("Filtrar conexiones...");
    panel.h.type_text("abcde");
    for _ in 0..4 {
        panel.h.press(Modifiers::NONE, Key::Backspace);
    }
    assert_eq!(panel.h.app.agents.filter.text, "a");
}

#[test]
fn a_pending_request_shows_what_applies_and_can_be_withdrawn() {
    let prod = connection("ventas", "prod");
    let mut panel = Panel::open(&[&prod]);
    let store = &panel.store;
    store.set_agent_access(prod.id, AgentAccess::Read).unwrap();
    panel.wait_for_grant(prod.id, AgentAccess::Read);
    assert!(panel.sees("falta confirmar la lectura"));
    assert!(panel.sees("Ve tablas y columnas, no filas."));
    panel.click("Solo esquema");
    panel.wait_for_grant(prod.id, AgentAccess::Schema);
    assert!(!panel.sees("falta confirmar la lectura"));
}

#[test]
fn a_database_in_memory_offers_no_permission() {
    let demo = ConnectionConfig::sqlite_memory("demo");
    let mut panel = Panel::open(&[&demo]);
    assert!(panel.sees("No disponible: solo existe dentro de DB Craft."));
    for level in AgentAccess::ALL {
        assert!(!panel.sees(level.label()));
    }
}

#[test]
fn many_connections_can_be_filtered() {
    let all: Vec<_> = (1..=50)
        .map(|n| {
            connection(
                &format!("Base {n:02}"),
                if n % 2 == 0 { "prod" } else { "dev" },
            )
        })
        .collect();
    let mut panel = Panel::open(&all.iter().collect::<Vec<_>>());
    let store = &panel.store;
    store
        .set_agent_access(all[36].id, AgentAccess::Read)
        .unwrap();
    panel.wait_for_grant(all[36].id, AgentAccess::Read);
    assert!(panel.sees("Base 01"));

    panel.click("Solo las permitidas");
    assert!(panel.sees("Base 37") && !panel.sees("Base 01"));
    panel.click("Solo las permitidas");
    panel.click("Filtrar conexiones...");
    panel.h.type_text("base 42");
    assert!(panel.sees("Base 42") && !panel.sees("Base 37"));
    panel.h.type_text("x");
    assert!(panel.sees("Ninguna conexión coincide con el filtro."));
    // Coming back, nothing is hidden.
    panel.h.app.toggle_agents();
    panel.h.app.toggle_agents();
    assert!(panel.sees("Base 01"));
}

#[test]
fn an_application_is_connected_undone_and_disconnected() {
    let mut panel = Panel::open(&[]);
    let home = panel.dir.0.join("home");
    let file = home.join(".claude.json");
    let before =
        format!("{{\n  \"mcpServers\": {{\"otro\": {{\"env\": {{\"K\": \"{SECRET}\"}}}}}}\n}}\n");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(&file, &before).unwrap();
    let read = || std::fs::read_to_string(&file).unwrap();
    let kind = ClientKind::ClaudeCode;

    assert!(panel.h.app.agents.apps.is_none(), "not read until asked");
    panel.click("Aplicaciones");
    panel
        .h
        .wait_for("aplicaciones", |app| app.agents.apps.is_some());
    assert_eq!(panel.status(kind), ClientStatus::NotRegistered);

    // The question shows the file and what is added. Declining writes nothing.
    panel.click("Conectar");
    panel
        .h
        .wait_for("pregunta", |app| app.confirmation.is_some());
    assert!(panel.sees(".claude.json") && panel.sees("dbcraft-mcp"));
    panel.h.key(Modifiers::NONE, Key::Escape);
    assert_eq!(read(), before);
    assert!(panel.h.app.agents.busy.is_none());

    panel.click("Conectar");
    panel
        .h
        .wait_for("pregunta", |app| app.confirmation.is_some());
    panel.click("Conectar");
    panel.wait_for_note("el acceso de agentes está apagado");
    assert!(read().contains("dbcraft-mcp") && read().contains(SECRET));
    let copies = || {
        let files = std::fs::read_dir(&home).unwrap().flatten();
        let names = files.map(|f| f.file_name().into_string().unwrap());
        names.filter(|n| n.ends_with(".bak")).count()
    };
    assert_eq!(copies(), 1);
    panel.click("Deshacer el último cambio");
    panel.wait_for_note("como antes");
    assert_eq!((read(), copies()), (before.clone(), 0));

    panel.click("Conectar");
    panel
        .h
        .wait_for("pregunta", |app| app.confirmation.is_some());
    // The application writes its file while the question is open.
    let changed = before.replace("otro", "tercero");
    std::fs::write(&file, &changed).unwrap();
    panel.click("Conectar");
    panel.wait_for_note("Cierra Claude Code y vuelve a intentarlo.");
    assert_eq!(read(), changed);

    for button in ["Conectar", "Desconectar"] {
        panel.click(button);
        panel
            .h
            .wait_for("pregunta", |app| app.confirmation.is_some());
        panel.click(button);
        let done = if button == "Conectar" {
            "conectada, pero"
        } else {
            "desconectada"
        };
        panel.wait_for_note(done);
    }
    panel.h.wait_for("estado", |app| {
        let apps = &app.agents.apps.as_ref().unwrap().apps;
        apps[0].status == ClientStatus::NotRegistered
    });
    assert!(!read().contains("dbcraft"));
}

#[test]
fn activity_is_listed_and_cleared() {
    let mut panel = Panel::open(&[]);
    panel.click("Actividad");
    panel
        .h
        .wait_for("actividad", |app| app.agents.activity.is_some());
    assert!(panel.sees("Ningún agente ha usado DB Craft todavía."));
    let call = AgentCall {
        client: Some("Agente\nraro".to_string()),
        connection: None,
        tool: "run_read_query".to_string(),
        sql: Some("SELECT 1".to_string()),
    };
    let id = panel.store.begin_agent_call(&call).unwrap();
    let outcome = AgentOutcome::Denied;
    let result = panel.store.finish_agent_call(id, outcome, None, 3);
    result.unwrap();
    // The panel may also read between the two writes, when the call has not ended yet.
    panel.h.wait_for("actividad", |app| {
        let Some(Ok(entries)) = &app.agents.activity else {
            return false;
        };
        entries.first().is_some_and(|e| e.outcome == outcome)
    });
    assert!(panel.sees("Consultó filas · Denegado"));

    let long = format!("DELETE FROM t WHERE id IN ({}7)", "1, ".repeat(400));
    for (sql, title) in [
        (long.as_str(), "Intentó escribir · Bloqueado"),
        (
            "SELECT load_extension('x')",
            "Intentó algo no permitido · Bloqueado",
        ),
    ] {
        let call = AgentCall {
            sql: Some(sql.to_string()),
            ..call.clone()
        };
        let id = panel.store.begin_agent_call(&call).unwrap();
        let outcome = AgentOutcome::Blocked;
        let result = panel.store.finish_agent_call(id, outcome, None, 3);
        result.unwrap();
        panel.h.wait_for("la llamada", |app| {
            let Some(Ok(entries)) = &app.agents.activity else {
                return false;
            };
            let last = entries.first();
            last.is_some_and(|e| e.outcome == outcome && e.sql.as_deref() == Some(sql))
        });
        panel.click(title);
        assert!(panel.sees(sql), "whole, not cut");
        let copied = panel.click_and_get_copied("Copiar SQL");
        assert_eq!(copied.as_deref(), Some(sql));
        panel.h.key(Modifiers::NONE, Key::Escape);
        assert!(panel.h.app.agents.detail.is_none() && panel.h.app.agents.open);
    }
    panel.click("Borrar registro");
    panel.click("Borrar registro");
    panel.h.wait_for(
        "borrado",
        |app| matches!(&app.agents.activity, Some(Ok(entries)) if entries.is_empty()),
    );
    assert!(panel.store.list_agent_activity(10).unwrap().is_empty());
}

#[test]
fn the_panel_takes_the_place_of_the_explorer_and_keeps_quiet() {
    let mut panel = Panel::open(&[]);
    // At the top of the left panel: the word is also in the console.
    let explorer = |panel: &mut Panel| {
        let mut texts = panel.texts().into_iter();
        texts.any(|(t, at)| t == "Explorador" && at.x < 200.0 && at.y < 120.0)
    };
    assert!(!explorer(&mut panel));
    panel.h.key(Modifiers::COMMAND, Key::B);
    assert!(explorer(&mut panel) && !panel.h.app.agents.open);

    panel.h.app.toggle_agents();
    panel.h.app.show_agents_tab(AgentsTab::Access);
    // The last thing it reads when it is opened.
    panel
        .h
        .wait_for("actividad", |app| app.agents.activity.is_some());
    let worker = panel.h.app.agents_worker.take().unwrap();
    worker.drain_events();
    // Longer than a reading: nothing changed, so there is nothing to repaint.
    std::thread::sleep(Duration::from_millis(2_300));
    assert!(worker.drain_events().is_empty());
    worker.finish();
}

#[test]
fn without_local_storage_it_says_so() {
    let mut h = Harness::in_memory();
    h.app.toggle_agents();
    assert!(matches!(&h.app.agents.access, Some(Err(e)) if e.contains("almacenamiento")));
    for tab in [AgentsTab::Apps, AgentsTab::Activity, AgentsTab::Access] {
        h.app.show_agents_tab(tab);
        h.frame(Vec::new(), Modifiers::NONE);
    }
}

#[test]
fn antigravity_is_one_entry_for_its_programs() {
    let mut panel = Panel::open(&[]);
    let gemini = panel.dir.0.join("home").join(".gemini");
    let file = gemini.join("config").join("mcp_config.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "").unwrap();
    panel.click("Aplicaciones");
    panel
        .h
        .wait_for("aplicaciones", |app| app.agents.apps.is_some());
    assert!(panel.sees("Antigravity y Antigravity IDE"));
    assert_eq!(
        panel.status(ClientKind::GeminiCli),
        ClientStatus::NotInstalled
    );

    panel.click("Conectar");
    panel
        .h
        .wait_for("pregunta", |app| app.confirmation.is_some());
    let question = panel.h.app.confirmation.as_ref().unwrap();
    assert!(question.reasons.iter().any(|r| r.contains("a la vez")));
    panel.click("Conectar");
    panel.wait_for_note("Antigravity y Antigravity IDE conectadas, pero");
    assert!(panel.sees("Conectadas."));
    assert!(std::fs::read_to_string(&file)
        .unwrap()
        .contains("dbcraft-mcp"));
    // Nothing is written for the other application of the same folder.
    assert_eq!(std::fs::read_dir(&gemini).unwrap().count(), 1);
}
