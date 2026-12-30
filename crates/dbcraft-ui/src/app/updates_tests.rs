//! «Actualizaciones», clicked through without a window, against a local server and with programs
//! that are not the real ones.

use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_storage::{AppStore, MemorySecretStore};
use dbcraft_update::{Obstacle, Source, Updater, Version, Way, RELEASE_KEYS};
use egui::{Key, Modifiers, OutputCommand, ViewportCommand, ViewportId};

use super::tests::{Harness, TempDir};
use super::updates::Updates;
use crate::state::updates::UpdateStep;
use crate::state::ConfirmedAction;
use crate::test_frames::draw_app;

#[path = "../../../dbcraft-update/tests/common/mod.rs"]
mod common;

use common::server::Answer;
use common::{World, HANGS, LIST};

const TITLE: &str = "Actualizaciones";

struct Desk {
    h: Harness,
    world: World,
    data: TempDir,
}

impl Desk {
    /// Of somebody who already knows that it looks for new versions.
    fn new() -> Self {
        let desk = Self::first_time();
        desk.h.app.remember("update_told", "true");
        desk
    }

    fn first_time() -> Self {
        let (world, data) = (World::new(), TempDir::new());
        let h = Self::window(&data, world.updater());
        Self { h, world, data }
    }

    /// The same data in a new window, as when it is opened again.
    fn open_again(&mut self) {
        self.h = Self::window(&self.data, self.world.updater());
    }

    /// As if the time to wait had passed.
    fn a_day_later(&mut self) {
        self.h.app.remember("update_next_check", "0");
        self.let_startup_pass();
    }

    /// Time with the notice painted, without waiting for it.
    fn read_notice_for(&mut self, seconds: u64) {
        let start = Instant::now();
        for second in 0..=seconds {
            let at = start + Duration::from_secs(second);
            self.h.app.count_notice_as_read(at);
        }
    }

    fn is_told(&self) -> bool {
        self.setting("update_told").is_some()
    }

    fn next_check(&self) -> Duration {
        let next = self.h.app.updating.as_ref().unwrap().next_check;
        next.saturating_duration_since(Instant::now())
    }

    fn look(&mut self) {
        self.open();
        self.h.click("Buscar ahora");
    }

    fn window(data: &TempDir, updater: Updater) -> Harness {
        let secrets = Arc::new(MemorySecretStore::new());
        let store = AppStore::open_at_path(&data.0.join("db.sqlite"), secrets).unwrap();
        let mut h = Harness::new(store);
        h.app.updating = Some(Updates::new(updater));
        assert!(h.app.read_update_settings());
        h
    }

    /// As if the time to look for versions had come.
    fn let_startup_pass(&mut self) {
        let updating = self.h.app.updating.as_mut().unwrap();
        updating.next_check = Instant::now();
        updating.tidy_at = Some(Instant::now());
        self.h.frame(Vec::new(), Modifiers::NONE);
    }

    /// While it is working, however long that takes: starting a program that has just been written
    /// takes many seconds if the antivirus is busy. The work has limits of its own, and if it ends
    /// in another way this fails at once.
    fn wait_while_busy(&mut self, what: &str, done: impl Fn(&UpdateStep) -> bool) {
        loop {
            let updates = &self.h.app.updates;
            if done(&updates.step) {
                return;
            }
            assert!(updates.is_busy(), "{what}: {:?}", updates.step);
            std::thread::sleep(Duration::from_millis(5));
            self.h.frame(Vec::new(), Modifiers::NONE);
        }
    }

    fn wait_until(&mut self, step: UpdateStep) {
        self.wait_while_busy(&format!("{step:?}"), |now| *now == step);
    }

    fn wait_for_failure(&mut self) -> String {
        self.wait_while_busy("fallo", |step| matches!(step, UpdateStep::Failed(_)));
        let UpdateStep::Failed(text) = &self.h.app.updates.step else {
            unreachable!();
        };
        text.clone()
    }

    fn wait_for_answer(&mut self) {
        while self.h.app.updates.is_busy() {
            std::thread::sleep(Duration::from_millis(5));
            self.h.frame(Vec::new(), Modifiers::NONE);
        }
    }

    fn open(&mut self) {
        self.h.app.open_updates();
        self.h.frame(Vec::new(), Modifiers::NONE);
    }

    fn checks(&self) -> usize {
        let requests = self.world.server.requests();
        requests
            .iter()
            .filter(|r| r.contains("api.github.com"))
            .count()
    }

    fn setting(&self, key: &str) -> Option<String> {
        self.h.app.store.as_ref().unwrap().get_setting(key).unwrap()
    }
}

fn asked_to_close(output: &egui::FullOutput) -> bool {
    let commands = &output.viewport_output[&ViewportId::ROOT].commands;
    commands.contains(&ViewportCommand::Close)
}

fn asked_to_stay(output: &egui::FullOutput) -> bool {
    let commands = &output.viewport_output[&ViewportId::ROOT].commands;
    commands.contains(&ViewportCommand::CancelClose)
}

#[test]
fn the_daily_check_tells_only_the_news_and_only_once() {
    let mut desk = Desk::new();
    assert_eq!(desk.checks(), 0, "startup is not the moment");
    desk.let_startup_pass();
    desk.wait_until(UpdateStep::Offer);
    assert!(desk.h.app.updates.has_news());
    assert!(!desk.h.app.updates.open, "nothing gets in the way");
    assert!(desk.h.sees("DB Craft 0.5.0 está disponible"));

    // Another window, or this one opened again the same day.
    desk.open_again();
    desk.let_startup_pass();
    desk.h.pause(0.1);
    assert_eq!(desk.h.app.updates.step, UpdateStep::Idle);
    assert_eq!(desk.checks(), 1);

    // The day after, or with a clock that was wrong.
    for next in [0, i64::MIN, i64::MAX] {
        let next = next.to_string();
        desk.h.app.remember("update_next_check", &next);
        desk.h.app.updates.step = UpdateStep::Idle;
        desk.let_startup_pass();
        desk.wait_until(UpdateStep::Offer);
    }
    assert_eq!(desk.checks(), 4);
}

/// What is kept only tells. To install, it has to be found again.
#[test]
fn the_mark_of_a_new_version_is_there_when_it_opens_again() {
    let mut desk = Desk::new();
    desk.let_startup_pass();
    desk.wait_until(UpdateStep::Offer);
    desk.open_again();
    assert!(desk.h.app.updates.has_news() && desk.h.app.updates.found.is_none());
    desk.h.app.update_now();
    assert!(!desk.h.app.updates.is_busy());
    desk.open();
    assert!(desk
        .h
        .sees("En la última búsqueda se encontró DB Craft 0.5.0."));
    assert!(!desk.h.texts().iter().any(|(text, _)| text == "Actualizar"));
    assert_eq!(desk.checks(), 1);

    // Once updated, even by hand, and with whatever may be written there.
    let source = desk.world.source();
    let newer = Updater::new(Version::new(0, 5, 0), None, source);
    assert!(!Desk::window(&desk.data, newer).app.updates.has_news());
    desk.h.app.remember("update_found", "<b>9</b>");
    desk.open_again();
    assert!(!desk.h.app.updates.has_news());

    // A skipped one, and one that is no longer published.
    desk.h.app.remember("update_found", "0.5.0");
    desk.h.app.remember("update_skipped", "0.5.0");
    desk.open_again();
    assert!(!desk.h.app.updates.has_news());
    desk.h.app.remember("update_skipped", "0.4.9");
    desk.world.answer(LIST, Answer::ok("[]"));
    desk.open_again();
    assert!(desk.h.app.updates.has_news());
    desk.look();
    desk.wait_until(UpdateStep::UpToDate);
    desk.open_again();
    assert!(!desk.h.app.updates.has_news());
}

#[test]
fn a_connection_that_is_cut_is_not_a_refusal() {
    let mut desk = Desk::new();
    let list = r#"[{"tag_name":"v0.5.0","draft":false}]"#;
    let cut = Answer {
        cut_at: Some(20),
        ..Answer::ok(list)
    };
    desk.world.answer(LIST, cut);
    for _ in 0..3 {
        desk.let_startup_pass();
        desk.wait_for_answer();
        let next = desk.next_check().as_secs();
        assert!((3_500..=3_600).contains(&next), "{next}");
        assert_eq!(desk.setting("update_next_check"), None);
    }
    assert_eq!(desk.checks(), 3);
    // The next start asks again.
    desk.world.answer(LIST, Answer::ok(list));
    desk.open_again();
    desk.let_startup_pass();
    desk.wait_until(UpdateStep::Offer);
}

#[test]
fn without_network_it_only_complains_to_who_asked() {
    let desk = Desk::new();
    let mut source = desk.world.source();
    if let Some((_, address)) = &mut source.local {
        address.set_port(1);
    }
    let updater = Updater::new(Version::new(0, 4, 0), None, source);
    let mut h = Desk::window(&desk.data, updater);
    h.app.updating.as_mut().unwrap().next_check = Instant::now();
    h.frame(Vec::new(), Modifiers::NONE);
    assert_eq!(h.app.updates.step, UpdateStep::Checking);
    h.wait_for("respuesta", |app| app.updates.step == UpdateStep::Idle);
    let next = h.app.updating.as_ref().unwrap().next_check;
    assert!(next > Instant::now() + Duration::from_secs(3_000));
    assert!(!h.sees("GitHub"));
    let store = h.app.store.as_ref().unwrap();
    assert_eq!(store.get_setting("update_next_check").unwrap(), None);

    h.app.open_updates();
    h.click("Buscar ahora");
    h.wait_for("fallo", |app| !app.updates.is_busy());
    assert!(h.sees("No se pudo conectar con GitHub"));
    assert!(h.sees("Abrir página de descarga"));
}

#[test]
fn it_can_be_turned_off_and_a_version_skipped() {
    let mut desk = Desk::new();
    desk.look();
    desk.wait_until(UpdateStep::Offer);
    assert!(desk.h.sees("Novedades") && desk.h.sees("• Algo nuevo"));
    desk.h.click("Saltar esta versión");
    assert!(!desk.h.app.updates.open && !desk.h.app.updates.has_news());
    assert_eq!(desk.setting("update_skipped").as_deref(), Some("0.5.0"));

    desk.open_again();
    desk.a_day_later();
    desk.wait_for_answer();
    assert!(!desk.h.app.updates.has_news());
    assert!(!desk.h.sees("0.5.0"));
    // It is still there for whoever asks.
    desk.look();
    desk.wait_until(UpdateStep::Offer);
    assert!(desk.h.sees("Actualizar"));

    desk.h.click("Buscar una vez al día");
    assert_eq!(desk.setting("update_check").as_deref(), Some("false"));
    let checks = desk.checks();
    desk.open_again();
    assert!(!desk.h.app.updates.automatic);
    desk.a_day_later();
    desk.h.pause(0.1);
    assert_eq!(desk.checks(), checks);
}

#[test]
fn updates_and_restarts_only_after_the_usual_questions() {
    let mut desk = Desk::new();
    desk.h.connect();
    desk.look();
    desk.wait_until(UpdateStep::Offer);
    // A reflex Enter does nothing: the keyboard starts in «Cerrar».
    desk.h.pause(1.0);
    desk.h.key(Modifiers::NONE, Key::Enter);
    assert!(!desk.h.app.updates.open);
    assert_eq!(desk.world.installed_versions(), ["0.4.0", "0.4.0"]);

    desk.open();
    desk.h.click("Actualizar");
    desk.wait_until(UpdateStep::Ready);
    assert_eq!(desk.world.installed_versions(), ["0.5.0", "0.5.0"]);
    assert!(desk.h.sees("DB Craft 0.5.0 está instalada."));

    // An open transaction would be lost.
    desk.h.app.updates.open = false;
    desk.h.write("BEGIN");
    desk.h.key(Modifiers::COMMAND, Key::Enter);
    desk.h.wait_for("transacción", |app| {
        !app.tabs[0].unsaved_work().is_empty() && !app.tabs[0].is_running()
    });
    desk.open();
    desk.h.pause(1.0);
    let button = desk.h.place("Reiniciar ahora");
    desk.h.click_at(button);
    assert!(desk.h.app.is_restarting());
    desk.h
        .wait_for("guardado", |app| app.text_lost_on_exit().is_empty());
    let mut output = desk.h.close_window();
    // It may first wait for the consoles to be saved.
    let started = Instant::now();
    while desk.h.app.confirmation.is_none() {
        assert!(asked_to_stay(&output) && started.elapsed().as_secs() < 20);
        std::thread::sleep(Duration::from_millis(20));
        output = desk.h.close_window();
    }
    assert!(asked_to_stay(&output));
    assert!(desk.h.sees("¿Reiniciar DB Craft?"));
    assert!(desk.h.sees("tiene una transacción abierta"));
    desk.h.click("Cancelar");
    assert!(!desk.h.app.is_restarting(), "closing later is only closing");
    assert_eq!(desk.h.app.updates.step, UpdateStep::Ready);

    desk.h.app.restart_to_update();
    desk.h.close_window();
    let question = desk.h.app.confirmation.as_ref().unwrap();
    assert!(matches!(question.action, ConfirmedAction::CloseApp));
    desk.h.click("Reiniciar de todos modos");
    assert!(desk.h.app.close_confirmed && desk.h.app.is_restarting());
    assert!(!asked_to_stay(&desk.h.close_window()));
}

#[test]
fn a_bad_signature_is_told_and_nothing_changes() {
    let mut desk = Desk::new();
    let signature = desk.world.asset("SHA256SUMS.txt.sig");
    let other = common::sign(b"something else");
    desk.world.answer(&signature, Answer::ok(other));
    desk.look();
    desk.wait_until(UpdateStep::Offer);
    desk.h.click("Actualizar");
    let text = desk.wait_for_failure();
    assert!(text.contains("La firma de esta versión no es válida."));
    assert!(text.ends_with("La versión instalada no ha cambiado."));
    assert_eq!(desk.world.installed_versions(), ["0.4.0", "0.4.0"]);
    let commands = desk.h.click("Abrir página de descarga");
    let page = "https://github.com/jepierre-dev/db-craft/releases/tag/v0.5.0";
    let opens = |c: &OutputCommand| matches!(c, OutputCommand::OpenUrl(open) if open.url == page);
    assert!(commands.iter().any(opens));
}

#[test]
fn a_download_goes_on_with_the_dialog_closed_and_can_be_cancelled() {
    let mut desk = Desk::new();
    // The programs of the tests are scripts outside Windows, so the package may be tiny.
    let package = desk.world.good_package("0.5.0");
    desk.world.publish_package(Answer {
        stop_at: Some(package.len() / 2),
        ..Answer::ok(package)
    });
    desk.look();
    desk.wait_until(UpdateStep::Offer);
    desk.h.click("Actualizar");
    let advances = |step: &UpdateStep| matches!(step, UpdateStep::Downloading { total, .. } if total.is_some());
    desk.wait_while_busy("descarga", advances);
    assert!(desk.h.sees("Descargando DB Craft 0.5.0"));
    desk.h.click("Seguir trabajando");
    assert!(!desk.h.app.dialog_open());
    desk.h.write("SELECT 1");
    desk.open();
    assert_eq!(desk.checks(), 1, "it does not start again");
    desk.h.click("Cancelar");
    desk.wait_until(UpdateStep::Offer);
    desk.world.wait_until_tidy();

    // Closing the app also cancels it, and waits until it has tidied up.
    desk.h.click("Actualizar");
    desk.wait_while_busy("descarga", advances);
    let started = Instant::now();
    desk.h.app.finish_update();
    // It waits a second at most.
    let has_waited = started.elapsed() >= Duration::from_secs(1);
    assert!(has_waited || desk.world.files().len() == 2);
    desk.world.wait_until_tidy();
    assert_eq!(desk.world.installed_versions(), ["0.4.0", "0.4.0"]);
}

/// An antivirus can keep a new program waiting for long.
#[test]
fn trying_the_new_programs_can_be_cancelled_and_does_not_delay_closing() {
    let mut desk = Desk::new();
    desk.world.publish(&desk.world.good_package(HANGS));
    desk.look();
    desk.wait_until(UpdateStep::Offer);
    desk.h.click("Actualizar");
    desk.wait_until(UpdateStep::Trying);
    assert!(desk.h.sees("Probando DB Craft 0.5.0") && !desk.h.sees("Descargando"));
    desk.h.click("Cancelar");
    desk.wait_until(UpdateStep::Offer);
    desk.world.wait_until_tidy();

    desk.h.click("Actualizar");
    desk.wait_until(UpdateStep::Trying);
    let started = Instant::now();
    desk.h.app.finish_update();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(desk.world.installed_versions(), ["0.4.0", "0.4.0"]);
}

#[test]
fn the_apps_of_ai_are_only_mentioned_if_their_server_was_replaced() {
    for has_server in [true, false] {
        let mut desk = Desk::new();
        if !has_server {
            std::fs::remove_file(desk.world.installed("dbcraft-mcp")).unwrap();
        }
        desk.look();
        desk.wait_until(UpdateStep::Offer);
        desk.h.click("Actualizar");
        desk.wait_until(UpdateStep::Ready);
        assert_eq!(desk.h.sees("Las aplicaciones de IA siguen"), has_server);
    }
}

#[test]
fn closing_does_not_wait_for_a_check() {
    let mut desk = Desk::new();
    desk.world.answer(
        LIST,
        Answer {
            stop_at: Some(1),
            ..Answer::ok("[]")
        },
    );
    desk.look();
    desk.h
        .wait_for("pregunta", |app| app.updates.step == UpdateStep::Checking);
    while desk.checks() == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let started = Instant::now();
    desk.h.app.finish_update();
    assert!(started.elapsed() < Duration::from_secs(1));
}

/// As long as `RELEASE_KEYS` is empty, this is what users have.
#[test]
fn without_a_release_key_it_only_opens_the_page() {
    let desk = Desk::new();
    let source = Source {
        keys: Vec::new(),
        ..desk.world.source()
    };
    let app = desk.world.installed("dbcraft");
    let updater = Updater::new(Version::new(0, 4, 0), Some(app), source);
    let mut h = Desk::window(&desk.data, updater);
    h.app.open_updates();
    h.click("Buscar ahora");
    h.wait_for("oferta", |app| app.updates.step == UpdateStep::Offer);
    let found = h.app.updates.found.as_ref().unwrap();
    assert_eq!(found.way, Way::Page(Obstacle::NoKey));
    assert!(h.sees("todavía no van firmadas"));
    assert!(!h.texts().iter().any(|(text, _)| text == "Actualizar"));
    let commands = h.click("Abrir página de descarga");
    assert!(commands
        .iter()
        .any(|c| matches!(c, OutputCommand::OpenUrl(_))));
    assert_eq!(desk.world.installed_versions(), ["0.4.0", "0.4.0"]);
    assert_eq!(Source::github().keys.len(), RELEASE_KEYS.len());
}

#[test]
fn it_is_in_the_palette_and_in_the_side_bar() {
    let mut desk = Desk::new();
    desk.h.key(Modifiers::COMMAND, Key::K);
    desk.h.type_text("actualiz");
    desk.h.key(Modifiers::NONE, Key::Enter);
    assert!(desk.h.app.updates.open);
    assert_eq!(desk.checks(), 0, "nobody has asked for it yet");
    desk.world.answer(LIST, Answer::ok("[]"));
    desk.h.click("Buscar ahora");
    desk.wait_until(UpdateStep::UpToDate);
    assert!(desk.h.sees("Es la última versión publicada."));
    assert!(desk.h.sees(TITLE) && desk.h.sees("Tienes DB Craft 0.4.0."));
    let output = desk.h.frame(Vec::new(), Modifiers::NONE);
    assert!(!asked_to_close(&output));
    desk.h.key(Modifiers::NONE, Key::Escape);
    assert!(!desk.h.app.updates.open);
    // The last button of the left bar but one.
    let height = desk.h.screen.y;
    let search = crate::theme::keys(&desk.h.ctx, "Ctrl+K para buscar");
    let mut place = desk.h.place(&search);
    place.x = 19.0;
    for y in (0..height as i32).rev().step_by(4) {
        place.y = y as f32;
        desk.h.pause(1.0);
        desk.h.click_at(place);
        if desk.h.app.updates.open {
            return;
        }
    }
    panic!("no button opens it");
}

#[test]
fn the_first_time_it_says_so_before_asking_anything() {
    const NOTICE: &str = "DB Craft buscará versiones nuevas en GitHub";
    let mut desk = Desk::first_time();
    assert!(!desk.h.sees(NOTICE));
    desk.let_startup_pass();
    assert!(desk.h.sees(NOTICE) && desk.h.sees("dirección IP"));
    assert!(desk.h.sees("Puedes cambiarlo en «Actualizaciones»."));
    assert!(!desk.h.app.dialog_open(), "nothing gets in the way");
    // Closed at once, nobody can say that it was read.
    desk.open_again();
    desk.let_startup_pass();
    assert!(desk.h.sees(NOTICE));

    // Not answered, but in sight for a while: the next start goes ahead, and this one does not.
    desk.read_notice_for(31);
    desk.let_startup_pass();
    desk.h.pause(0.1);
    assert!(desk.h.sees(NOTICE));
    assert_eq!(desk.checks(), 0);
    desk.open_again();
    desk.let_startup_pass();
    desk.wait_until(UpdateStep::Offer);
    assert!(!desk.h.sees(NOTICE));
    assert_eq!(desk.checks(), 1);
}

#[test]
fn notice_does_not_cover_the_buttons_of_an_open_dialog() {
    const NOTICE: &str = "DB Craft buscará versiones nuevas en GitHub";
    for size in [[1280.0, 800.0], [1000.0, 650.0], [860.0, 540.0]] {
        for what in ["connection_modal", "about_dialog", "command_palette"] {
            // Opened before the notice, and after it.
            for is_first in [true, false] {
                let mut desk = Desk::first_time();
                desk.h.screen = size.into();
                if !is_first {
                    desk.let_startup_pass();
                    assert!(desk.h.sees(NOTICE));
                }
                match what {
                    "connection_modal" => desk.h.app.conn_form.open = true,
                    "about_dialog" => desk.h.app.open_about(),
                    _ => desk.h.app.open_command_palette(),
                }
                desk.h.frame(Vec::new(), Modifiers::NONE);
                desk.let_startup_pass();
                assert!(desk.h.app.dialog_open());
                let read = |desk: &Desk| desk.h.app.updating.as_ref().unwrap().notice_read_for();
                let before = read(&desk);
                let id = egui::Id::unique(what);
                let dialog = desk.h.ctx.memory(|m| m.area_rect(id)).unwrap();
                for (text, place) in desk.h.texts() {
                    let layer = desk.h.ctx.layer_id_at(place).map(|layer| layer.id);
                    let is_under = layer == Some(egui::Id::unique("toasts"));
                    assert!(!(dialog.contains(place) && is_under), "{what}: {text}");
                }
                assert!(!desk.h.sees(NOTICE), "{size:?} {what}");
                desk.h.pause(1.0);
                assert_eq!(read(&desk), before);
                assert_eq!(desk.checks(), 0);
                desk.h.key(Modifiers::NONE, Key::Escape);
                assert!(!desk.h.app.dialog_open());
                desk.h.frame(Vec::new(), Modifiers::NONE);
                assert!(desk.h.sees(NOTICE), "{size:?} {what}");
            }
        }
    }
}

#[test]
fn the_notice_can_be_accepted_or_refused() {
    let mut desk = Desk::first_time();
    desk.let_startup_pass();
    desk.h.click("De acuerdo");
    // It starts looking in the next frame.
    desk.h.frame(Vec::new(), Modifiers::NONE);
    desk.wait_until(UpdateStep::Offer);
    assert_eq!(desk.checks(), 1);

    let mut desk = Desk::first_time();
    desk.let_startup_pass();
    desk.h.click("No buscar");
    assert!(desk.h.sees("No se buscarán versiones nuevas."));
    assert_eq!(desk.setting("update_check").as_deref(), Some("false"));
    for _ in 0..2 {
        desk.a_day_later();
        desk.h.pause(0.1);
        assert!(!desk.h.app.updates.notice && !desk.h.app.updates.automatic);
        desk.open_again();
    }
    assert_eq!(desk.checks(), 0);
}

/// A build with the option of the trial (see `trial` in dbcraft-update), when nobody directs it.
#[cfg(feature = "update-trial")]
#[test]
fn the_option_of_the_trial_does_nothing_by_itself() {
    let mut desk = Desk::first_time();
    for _ in 0..3 {
        desk.h.pause(0.2);
        assert_eq!(desk.h.app.updates.step, UpdateStep::Idle);
        assert!(!desk.h.app.updates.open && desk.h.app.trial.is_none());
    }
    assert_eq!(desk.checks(), 0);
}

#[test]
fn opening_the_dialog_asks_nothing_and_turning_it_off_counts_in_every_window() {
    let mut desk = Desk::new();
    let mut other = Desk::window(&desk.data, desk.world.updater());
    desk.open();
    desk.h.pause(0.1);
    assert_eq!(desk.h.app.updates.step, UpdateStep::Idle);
    desk.h.click("Buscar una vez al día");
    assert_eq!(desk.checks(), 0);

    assert!(other.app.updates.automatic, "it does not know yet");
    other.app.updating.as_mut().unwrap().next_check = Instant::now();
    other.frame(Vec::new(), Modifiers::NONE);
    other.pause(0.1);
    assert_eq!(other.app.updates.step, UpdateStep::Idle);
    assert!(!other.app.updates.automatic);
    assert_eq!(desk.checks(), 0);
}

#[test]
fn an_offer_is_replaced_by_a_newer_one() {
    let mut desk = Desk::new();
    desk.let_startup_pass();
    desk.wait_until(UpdateStep::Offer);
    let list = r#"[{"tag_name":"v0.6.0"},{"tag_name":"v0.5.0"}]"#;
    desk.world.answer(LIST, Answer::ok(list));
    desk.a_day_later();
    desk.wait_for_answer();
    assert!(desk.h.sees("DB Craft 0.6.0 está disponible. Mírala"));
    assert_eq!(desk.checks(), 2);

    // Without an answer, what was known is still there. Whoever asked is told.
    desk.world.answer(LIST, Answer::status(500));
    desk.a_day_later();
    desk.wait_for_answer();
    assert_eq!(desk.h.app.updates.step, UpdateStep::Offer);
    desk.look();
    desk.wait_for_answer();
    assert!(desk.h.sees("GitHub ha respondido con el error 500"));
    desk.h.click("Cerrar");
    desk.open();
    assert!(desk.h.sees("DB Craft 0.6.0 está disponible"));
}

#[test]
fn a_refusal_is_not_the_check_of_the_day() {
    const HOUR: u64 = 3_600;
    let mut desk = Desk::new();
    let about = |time: Duration, hours: u64| (hours * HOUR).abs_diff(time.as_secs()) < 60;
    for (status, retry_after, hours) in [
        (403, None, 1),
        (429, Some(5 * HOUR), 5),
        (503, Some(1), 4),
        (500, None, 8),
        (500, Some(1_000_000), 24),
    ] {
        let refusal = Answer {
            retry_after,
            ..Answer::status(status)
        };
        desk.world.answer(LIST, refusal);
        desk.a_day_later();
        desk.wait_for_answer();
        assert!(about(desk.next_check(), hours), "{:?}", desk.next_check());
    }
    let checks = desk.checks();
    // Neither does another start insist.
    desk.open_again();
    desk.let_startup_pass();
    desk.h.pause(0.1);
    assert_eq!(desk.checks(), checks);
    assert!(about(desk.next_check(), 24));

    desk.world.answer(LIST, Answer::ok("[]"));
    desk.a_day_later();
    desk.wait_for_answer();
    desk.world.answer(LIST, Answer::status(403));
    desk.a_day_later();
    desk.wait_for_answer();
    assert!(about(desk.next_check(), 1), "it starts again");
}

/// Cancelling stands for whatever ends the thread without an answer.
#[test]
fn a_check_that_dies_waits_an_hour() {
    let mut desk = Desk::new();
    let never = Answer {
        stop_at: Some(1),
        ..Answer::ok("[]")
    };
    desk.world.answer(LIST, never);
    desk.let_startup_pass();
    desk.h.app.cancel_update();
    desk.wait_until(UpdateStep::Idle);
    assert!(desk.next_check() > Duration::from_secs(3_500));
    desk.look();
    desk.h.app.cancel_update();
    desk.wait_for_answer();
    assert!(desk.h.sees("Se ha detenido por un error interno."));
}

/// Takes away a program that has just been installed or started. Another one, such as the antivirus,
/// may still have it open: Windows lets it be moved, which is what the app does, but not written.
fn take_away(program: &std::path::Path) {
    let name = uuid::Uuid::new_v4().to_string();
    std::fs::rename(program, program.with_file_name(name)).unwrap();
}

#[test]
fn if_it_cannot_open_again_there_is_something_to_tell() {
    let mut desk = Desk::new();
    desk.look();
    desk.wait_until(UpdateStep::Offer);
    desk.h.click("Actualizar");
    desk.wait_until(UpdateStep::Ready);
    assert_eq!(desk.h.app.start_again(), None, "nobody asked to restart");
    desk.h.app.restart_to_update();
    assert_eq!(desk.h.app.start_again(), None);
    let program = desk.world.installed("dbcraft");
    take_away(&program);
    std::fs::write(&program, "not a program").unwrap();
    let text = desk.h.app.start_again().unwrap();
    assert!(text.contains(program.to_str().unwrap()), "{text}");
    take_away(&program);
    assert!(desk.h.app.start_again().is_some());
}

/// A frame while another program has the keyboard.
fn frame_behind(h: &mut Harness) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, h.screen)),
        focused: false,
        ..egui::RawInput::default()
    };
    let (app, ctx) = (&mut h.app, h.ctx.clone());
    let _ = draw_app(&ctx, app, input);
}

#[test]
fn only_the_time_in_use_counts_as_reading_the_notice() {
    let mut desk = Desk::first_time();
    desk.let_startup_pass();
    desk.read_notice_for(20);
    // Behind another program.
    frame_behind(&mut desk.h);
    desk.read_notice_for(60);
    assert!(!desk.is_told());
    // Under a dialog.
    desk.h.frame(Vec::new(), Modifiers::NONE);
    desk.h.app.open_command_palette();
    desk.h.frame(Vec::new(), Modifiers::NONE);
    desk.read_notice_for(60);
    assert!(!desk.is_told());
    desk.h.key(Modifiers::NONE, Key::Escape);
    assert!(!desk.h.app.dialog_open());
    // Without any frame for a long time: the computer was asleep.
    let now = Instant::now();
    desk.h.app.count_notice_as_read(now);
    let later = now + Duration::from_secs(3_600);
    desk.h.app.count_notice_as_read(later);
    assert!(!desk.is_told());
    // It goes on from where it was.
    desk.h.app.updates.notice = true;
    frame_behind(&mut desk.h);
    desk.h.frame(Vec::new(), Modifiers::NONE);
    desk.read_notice_for(5);
    assert!(!desk.is_told());
    desk.read_notice_for(6);
    assert_eq!(desk.setting("update_told").as_deref(), Some("seen"));
    assert_eq!(desk.checks(), 0);
}

#[test]
fn what_is_answered_in_one_window_counts_in_the_others() {
    const NOTICE: &str = "DB Craft buscará versiones nuevas en GitHub";
    for (first, automatic) in [("No buscar", false), ("De acuerdo", true)] {
        // The other window finds out by itself, or because it is answered before that.
        for finds_out in [true, false] {
            let mut desk = Desk::first_time();
            let mut other = Desk::window(&desk.data, desk.world.updater());
            for h in [&mut desk.h, &mut other] {
                h.app.updating.as_mut().unwrap().next_check = Instant::now();
                h.frame(Vec::new(), Modifiers::NONE);
                assert!(h.sees(NOTICE));
            }
            desk.h.click(first);
            desk.h.pause(0.1);
            desk.wait_for_answer();
            if finds_out {
                std::thread::sleep(Duration::from_millis(1_100));
                assert!(!other.sees(NOTICE));
            } else {
                other.app.answer_update_notice(true);
                assert!(!other.app.updates.notice);
                assert_eq!(other.sees("ya se desactivó en otra ventana"), !automatic);
            }
            other.pause(0.1);
            assert_eq!(other.app.updates.automatic, automatic);
            assert_eq!(other.app.updates.step, UpdateStep::Idle);
            assert_eq!(desk.checks(), usize::from(automatic));
        }
    }
}

/// Another window is writing in the local database.
#[test]
fn if_turning_it_off_cannot_be_saved_it_says_so() {
    for is_first_time in [true, false] {
        let mut desk = Desk::first_time();
        if is_first_time {
            desk.let_startup_pass();
        } else {
            desk.h.app.remember("update_told", "answered");
            desk.open();
        }
        let button = if is_first_time {
            "No buscar"
        } else {
            "Buscar una vez al día"
        };
        let other = rusqlite::Connection::open(desk.data.0.join("db.sqlite")).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        desk.h.click(button);
        other.execute_batch("ROLLBACK").unwrap();
        assert!(desk
            .h
            .sees("No se pudo guardar si se buscan versiones nuevas"));
        assert!(!desk.h.sees("No se buscarán versiones nuevas."));
        assert!(desk.h.app.updates.automatic, "as it is saved");
        if is_first_time {
            // It neither asks nor takes it for read.
            desk.read_notice_for(60);
            assert!(desk.h.app.updates.notice && !desk.is_told());
        }
        assert_eq!(desk.checks(), 0);
        desk.h.click(button);
        assert_eq!(desk.setting("update_check").as_deref(), Some("false"));
        assert!(!desk.h.app.updates.notice && !desk.h.app.updates.automatic);
    }
}

#[test]
fn a_damaged_copy_is_told_when_it_opens() {
    let mut desk = Desk::new();
    desk.look();
    desk.wait_until(UpdateStep::Offer);
    desk.h.click("Actualizar");
    desk.wait_until(UpdateStep::Ready);
    // As if the power had failed before replacing the app, and its disk were not to be trusted.
    let server = desk.world.installed("dbcraft-mcp");
    let app = desk.world.installed("dbcraft");
    let kept = desk.world.kept();
    take_away(&app);
    std::fs::rename(kept.join(app.file_name().unwrap()), &app).unwrap();
    std::fs::remove_file(kept.join("done")).unwrap();
    let copy = kept.join(server.file_name().unwrap());
    take_away(&copy);
    std::fs::write(&copy, "damaged").unwrap();

    desk.open_again();
    desk.let_startup_pass();
    let started = Instant::now();
    while !desk.h.sees("está dañada. Descarga DB Craft") {
        assert!(started.elapsed().as_secs() < 20);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(desk.world.installed_versions(), ["0.4.0", "0.5.0"]);
    assert_eq!(std::fs::read_to_string(copy).unwrap(), "damaged");
}

#[test]
fn long_notes_leave_some_of_the_smallest_window_in_sight() {
    let mut desk = Desk::new();
    desk.h.screen = egui::Vec2::new(860.0, 540.0);
    let notes = "- Una línea\\n".repeat(200);
    let list = format!(r#"[{{"tag_name":"v0.5.0","draft":false,"body":"{notes}"}}]"#);
    desk.world.answer(LIST, Answer::ok(list));
    // Without a key there is one more text.
    let source = Source {
        keys: Vec::new(),
        ..desk.world.source()
    };
    let program = Some(desk.world.installed("dbcraft"));
    let updater = Updater::new(Version::new(0, 4, 0), program, source);
    desk.h.app.updating = Some(Updates::new(updater));
    desk.look();
    desk.wait_until(UpdateStep::Offer);
    assert!(desk.h.sees("No se puede instalar desde aquí"));
    let id = egui::Id::unique("updates_dialog");
    let rect = desk.h.ctx.memory(|m| m.area_rect(id)).unwrap();
    assert!(rect.top() >= 10.0 && rect.bottom() <= 530.0, "{rect:?}");
}

#[test]
fn what_was_on_its_way_neither_installs_nor_restarts() {
    let mut desk = Desk::new();
    desk.look();
    desk.wait_until(UpdateStep::Offer);
    // The place where «Actualizar» is.
    let update = desk.h.place("Actualizar");
    desk.h.app.updates.open = false;
    desk.h.pause(1.0);

    // It opens again with somebody pressing keys, and there is a click in that place.
    desk.open();
    for key in [Key::Tab, Key::ArrowRight, Key::Space, Key::Enter] {
        desk.h.key(Modifiers::NONE, key);
    }
    desk.h.click_at(update);
    assert_eq!(desk.h.app.updates.step, UpdateStep::Offer);

    desk.h.click("Actualizar");
    // «Reiniciar ahora» appears by itself where there was «Cancelar».
    desk.wait_until(UpdateStep::Ready);
    let restart = desk.h.place("Reiniciar ahora");
    desk.h.click_at(restart);
    assert!(!desk.h.app.is_restarting());
    desk.h.key(Modifiers::NONE, Key::ArrowRight);
    desk.h.key(Modifiers::NONE, Key::Space);
    assert!(!desk.h.app.is_restarting() && desk.h.app.updates.open);

    // On purpose, also with the keyboard alone.
    desk.h.pause(1.0);
    for _ in 0..10 {
        let focused = desk.h.ctx.memory(|m| m.focused());
        let button = focused.and_then(|id| desk.h.ctx.read_response(id));
        if button.is_some_and(|b| b.rect.contains(restart)) {
            break;
        }
        desk.h.key(Modifiers::NONE, Key::Tab);
    }
    desk.h.key(Modifiers::NONE, Key::Space);
    assert!(desk.h.app.is_restarting());
}

/// Neither the console nor anything else changes behind one of the dialogs.
#[test]
fn ctrl_tab_does_nothing_behind_a_dialog() {
    let mut desk = Desk::new();
    desk.h.key(Modifiers::COMMAND, Key::T);
    assert_eq!(desk.h.app.tabs.len(), 2);
    let active = desk.h.app.active_tab_idx;
    let open: [fn(&mut crate::app::DbCraftApp, bool); 3] = [
        |app, open| app.updates.open = open,
        |app, open| app.about.open = open,
        |app, open| {
            app.confirmation = open.then(|| crate::state::Confirmation {
                title: "¿Permitir?".into(),
                reasons: Vec::new(),
                sql: None,
                accept_label: "Permitir",
                action: ConfirmedAction::ChangeAgentApp { disconnects: false },
            });
        },
    ];
    for (index, set) in open.into_iter().enumerate() {
        set(&mut desk.h.app, true);
        desk.h.pause(1.0);
        desk.h.key(Modifiers::CTRL, Key::Tab);
        assert_eq!(desk.h.app.active_tab_idx, active, "dialog {index}");
        set(&mut desk.h.app, false);
        desk.h.pause(1.0);
    }
    desk.h.key(Modifiers::CTRL, Key::Tab);
    assert_ne!(desk.h.app.active_tab_idx, active);
}
