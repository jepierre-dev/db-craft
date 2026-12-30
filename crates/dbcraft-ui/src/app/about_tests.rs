//! «Acerca de DB Craft», clicked through without a window and without a browser.

use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{
    Event, Key, Modifiers, OutputCommand, PointerButton, Pos2, Vec2, ViewportCommand, ViewportId,
};

use super::tests::Harness;
use crate::state::about::Link;

const DIALOG: &str = "about_dialog";
const SUPPORT: &str = "Apoyar el proyecto";
const LINKS: [(&str, Link); 3] = [
    ("Repositorio", Link::Repository),
    ("Informar de un problema", Link::Report),
    (SUPPORT, Link::Support),
];

struct Desk {
    h: Harness,
    opened: Arc<Mutex<Vec<String>>>,
}

impl Desk {
    fn new(works: bool) -> Self {
        let mut h = Harness::in_memory();
        let opened = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&opened);
        h.app.browser = Arc::new(move |address: &str| {
            log.lock().unwrap().push(address.to_string());
            match works {
                true => Ok(()),
                false => Err(io::ErrorKind::NotFound.into()),
            }
        });
        Self { h, opened }
    }

    fn opened(&self) -> Vec<String> {
        self.opened.lock().unwrap().clone()
    }

    fn wait_for_the_browser(&mut self) {
        let start = Instant::now();
        while self.h.app.about.opening.is_some() {
            assert!(start.elapsed() < Duration::from_secs(20), "no answer");
            std::thread::sleep(Duration::from_millis(2));
            self.h.frame(Vec::new(), Modifiers::NONE);
        }
    }

    /// Without drawing, so that for the app no time goes by, however long the thread takes.
    fn wait_with_the_clock_stopped(&mut self) {
        let start = Instant::now();
        while self.h.app.about.opening.is_some() {
            assert!(start.elapsed() < Duration::from_secs(20), "no answer");
            std::thread::sleep(Duration::from_millis(2));
            self.h.app.about.attend();
        }
    }

    fn choose(&mut self, action: &str) {
        self.h.key(Modifiers::COMMAND, Key::K);
        self.h.type_text(action);
        assert!(self.h.sees(action));
        self.h.key(Modifiers::NONE, Key::Enter);
        self.h.frame(Vec::new(), Modifiers::NONE);
    }
}

#[test]
fn it_says_what_the_program_is() {
    let mut desk = Desk::new(true);
    desk.h.app.open_about();
    let version = format!("Versión {}", env!("CARGO_PKG_VERSION"));
    for text in [
        version.as_str(),
        "MIT o Apache-2.0",
        "Inter y JetBrains Mono",
        "SIL Open Font License",
        "Repositorio",
        "Informar de un problema",
        "DB Craft es gratis y de código abierto. Si te sirve, puedes apoyar su desarrollo. Es \
         opcional y no desbloquea nada.",
        SUPPORT,
    ] {
        assert!(desk.h.sees(text), "{text}");
    }
    assert!(desk.opened().is_empty());
}

#[test]
fn each_link_opens_its_page_and_only_when_it_is_pressed() {
    let mut desk = Desk::new(true);
    desk.h.app.open_about();
    for (label, link) in LINKS {
        let before = desk.opened().len();
        let place = desk.h.place(label);
        desk.h
            .frame(vec![Event::PointerMoved(place)], Modifiers::NONE);
        desk.h.pause(2.0);
        assert!(desk.h.sees(link.address()), "the address shows on hover");
        assert_eq!(desk.opened().len(), before, "hovering opens nothing");

        desk.h.click(label);
        desk.wait_for_the_browser();
        assert_eq!(desk.opened().len(), before + 1);
        assert_eq!(desk.opened()[before], link.address());
        assert!(!desk.h.sees("No se pudo abrir"));
        assert!(desk.h.is_visible(DIALOG));
    }
}

#[test]
fn a_double_click_opens_the_page_once() {
    let mut desk = Desk::new(true);
    desk.h.app.open_about();
    let place = desk.h.place(SUPPORT);
    desk.h.click_at(place);
    desk.wait_with_the_clock_stopped();
    desk.h.click_at(place);
    desk.wait_with_the_clock_stopped();
    assert_eq!(desk.opened().len(), 1);
}

#[test]
fn without_a_browser_it_says_so_and_the_address_can_be_copied() {
    for (label, link) in LINKS {
        let mut desk = Desk::new(false);
        desk.h.screen = Vec2::new(860.0, 540.0);
        desk.h.app.open_about();
        desk.h.click(label);
        desk.wait_for_the_browser();
        desk.h
            .frame(vec![Event::PointerMoved(Pos2::ZERO)], Modifiers::NONE);
        assert!(desk.h.sees("No se pudo abrir el navegador"));
        assert!(desk.h.sees(link.address()));
        let commands = desk.h.click("Copiar dirección");
        let copied = commands
            .iter()
            .any(|c| matches!(c, OutputCommand::CopyText(text) if text == link.address()));
        assert!(copied, "{commands:?}");
        assert!(desk.h.sees("Copiada"));
        // The next time starts clean.
        desk.h.click("Cerrar");
        desk.h.app.open_about();
        assert!(!desk.h.sees("No se pudo abrir"));
    }
}

#[test]
fn it_is_in_the_palette_and_behind_the_name_of_the_app() {
    let mut desk = Desk::new(true);
    desk.choose("Acerca de DB Craft");
    assert!(desk.h.is_visible(DIALOG));
    // A reflex Enter closes it.
    desk.h.key(Modifiers::NONE, Key::Enter);
    assert!(!desk.h.app.about.open);

    desk.h.click("DB Craft");
    assert!(desk.h.app.about.open);
    desk.h.key(Modifiers::NONE, Key::Escape);
    assert!(!desk.h.app.about.open);
    assert!(desk.opened().is_empty());
}

#[test]
fn asking_for_support_shows_it_and_opens_nothing_until_it_is_pressed() {
    let mut desk = Desk::new(true);
    desk.choose(SUPPORT);
    assert!(desk.h.is_visible(DIALOG));
    assert!(desk.opened().is_empty());
    assert!(desk.h.sees(Link::Support.address()), "for the keyboard too");
    desk.h.key(Modifiers::NONE, Key::Enter);
    desk.wait_for_the_browser();
    assert_eq!(desk.opened(), [Link::Support.address()]);
}

#[test]
fn it_leads_to_the_updates() {
    let mut desk = Desk::new(true);
    desk.h.app.open_about();
    desk.h.click("Actualizaciones");
    assert!(!desk.h.app.about.open);
    assert!(desk.h.app.updates.open);
}

#[test]
fn it_owns_the_keyboard_while_it_is_open() {
    let mut desk = Desk::new(true);
    desk.h.app.open_about();
    let tabs = desk.h.app.tabs.len();
    desk.h.key(Modifiers::COMMAND, Key::T);
    assert_eq!(desk.h.app.tabs.len(), tabs);
}

#[test]
fn it_fits_in_the_smallest_window_even_when_the_browser_fails() {
    let mut desk = Desk::new(false);
    desk.h.screen = Vec2::new(860.0, 540.0);
    desk.h.app.open_support();
    desk.h.click(SUPPORT);
    desk.wait_for_the_browser();
    desk.h.frame(Vec::new(), Modifiers::NONE);
    let id = egui::Id::unique(DIALOG);
    let rect = desk.h.ctx.memory(|m| m.area_rect(id)).unwrap();
    assert!(rect.top() >= 0.0 && rect.bottom() <= 540.0, "{rect:?}");
    assert!(rect.left() >= 0.0 && rect.right() <= 860.0, "{rect:?}");
}

#[test]
fn nothing_mentions_the_support_unless_the_user_looks_for_it() {
    let mut desk = Desk::new(true);
    assert!(!desk.h.sees("Apoyar"));
    desk.h.app.open_updates();
    assert!(!desk.h.sees("Apoyar"));
    assert!(desk.opened().is_empty());
}

/// Agents only see what `dbcraft-mcp` and the crates below it have.
#[test]
fn the_support_page_is_only_known_to_the_window() {
    fn look(dir: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                look(&path, found);
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                let host = Link::Support.address().split('/').nth(2).unwrap();
                if text.contains(host) {
                    found.push(path.file_name().unwrap().to_string_lossy().into_owned());
                }
            }
        }
    }
    let mut found = Vec::new();
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    look(crates, &mut found);
    assert_eq!(found, ["about.rs"]);
}

#[test]
fn the_window_can_still_be_dragged_from_the_name_of_the_app() {
    let mut desk = Desk::new(true);
    let from = desk.h.place("DB Craft");
    let button = Event::PointerButton {
        pos: from,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    };
    desk.h
        .frame(vec![Event::PointerMoved(from)], Modifiers::NONE);
    desk.h.frame(vec![button], Modifiers::NONE);
    let mut dragged = false;
    for step in 1..=5 {
        let to = from + Vec2::new(10.0 * step as f32, 0.0);
        let output = desk.h.frame(vec![Event::PointerMoved(to)], Modifiers::NONE);
        let commands = &output.viewport_output[&ViewportId::ROOT].commands;
        dragged |= commands.contains(&ViewportCommand::StartDrag);
    }
    assert!(dragged);
    assert!(!desk.h.app.about.open);
}
