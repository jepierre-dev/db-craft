//! How the tests draw frames, as eframe does.

use egui::os::OperatingSystem;
use egui::{Context, Event, FullOutput, Modifiers, RawInput, Ui};

use crate::app::DbCraftApp;

/// The one of the tests that do not choose a system: it behaves as this one, and names its keys. To
/// find here what would only fail on a Mac, run them all with `DBCRAFT_TEST_OS=mac`.
pub fn context() -> Context {
    let ctx = Context::default();
    if let Some(name) = std::env::var_os("DBCRAFT_TEST_OS") {
        ctx.set_os(match name.to_str() {
            Some("windows") => OperatingSystem::Windows,
            Some("linux") => OperatingSystem::Nix,
            Some("mac") => OperatingSystem::Mac,
            _ => panic!("DBCRAFT_TEST_OS is windows, linux or mac, not {name:?}"),
        });
    }
    ctx
}

/// Draws a frame. Nobody uploads its textures, and egui complains if they are forgotten.
pub fn draw(ctx: &Context, input: RawInput, content: impl FnMut(&mut Ui)) -> FullOutput {
    let mut output = ctx.run_ui(input, content);
    output.textures_delta.clear();
    output
}

/// Draws a frame of the whole program, in the order of eframe.
pub fn draw_app(ctx: &Context, app: &mut DbCraftApp, input: RawInput) -> FullOutput {
    draw(ctx, input, |ui| show_app(app, ui))
}

pub fn show_app(app: &mut DbCraftApp, ui: &mut Ui) {
    let mut frame = eframe::Frame::_new_kittest();
    eframe::App::logic(app, ui.ctx(), &mut frame);
    eframe::App::ui(app, ui, &mut frame);
}

/// What the program does while its window is minimized: nothing is drawn.
pub fn run_hidden(ctx: &Context, app: &mut DbCraftApp, input: &RawInput) -> egui::LogicOutput {
    let mut frame = eframe::Frame::_new_kittest();
    ctx.run_logic(input, |ctx| eframe::App::logic(app, ctx, &mut frame))
}

/// The system tells which modifiers are held before the rest.
pub fn with_modifiers(modifiers: Modifiers, mut events: Vec<Event>) -> Vec<Event> {
    events.insert(0, Event::ModifiersChanged(modifiers));
    events
}
