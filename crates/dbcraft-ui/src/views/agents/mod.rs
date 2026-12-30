//! «Agentes de IA»: what agents may read, which applications are connected and what they did.
mod access;
mod activity;
mod apps;
mod connections;
mod detail;

pub use detail::render_call_dialog;

use egui::{Label, Margin, RichText, ScrollArea};

use crate::app::DbCraftApp;
use crate::runtime::agents::AgentRequest;
use crate::state::agents::AgentsTab;
use crate::theme::{self, Icon, Palette};

const WIDTH: f32 = 340.0;
const MIN_WIDTH: f32 = 290.0;

pub fn render_agents_panel(app: &mut DbCraftApp, root: &mut egui::Ui) {
    let p = app.palette();
    // On a small window it must leave room for the console.
    let max_width = (root.content_rect().width() * 0.45).clamp(MIN_WIDTH, 560.0);
    egui::Panel::left("agents_panel")
        .resizable(true)
        .default_size(WIDTH)
        .size_range(MIN_WIDTH..=max_width)
        .frame(
            egui::Frame::new()
                .fill(p.bg_panel)
                .inner_margin(Margin::same(8)),
        )
        .show(root, |ui| {
            header(app, ui, &p);
            // Whatever the tab, nobody should have to look for this.
            wrapped(
                ui,
                "Lo que un agente lee se envía al proveedor de su modelo.",
                p.text_secondary,
            );
            waiting_changes(app, ui, &p);
            ui.add_space(4.0);
            tabs(app, ui, &p);
            theme::hairline(ui, p.border);
            ui.add_space(8.0);
            match app.agents.tab {
                AgentsTab::Access => {
                    scroll(ui, "agents_access_scroll", |ui| access::render(app, ui, &p))
                }
                AgentsTab::Apps => scroll(ui, "agents_apps_scroll", |ui| apps::render(app, ui, &p)),
                AgentsTab::Activity => activity::render(app, ui, &p),
            }
        });
}

fn header(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ICON_BUTTON_SIZE);
        ui.label(
            RichText::new("Agentes de IA")
                .color(p.text_primary)
                .size(13.0)
                .strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let color = p.text_secondary;
            if theme::icon_button(ui, p, Icon::Close, color, "Cerrar el panel", true).clicked() {
                app.toggle_agents();
            }
            let is_apps = app.agents.tab == AgentsTab::Apps;
            let tip = "Volver a comprobar las aplicaciones";
            if is_apps && theme::icon_button(ui, p, Icon::Refresh, color, tip, true).clicked() {
                app.agents.notes.clear();
                app.ask_agents(AgentRequest::ReadApps);
            }
        });
    });
}

/// Changes that agents propose and nobody has answered yet.
fn waiting_changes(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let text = match app.agent_writes.waiting() {
        0 => return,
        1 => "1 cambio espera tu respuesta.".to_string(),
        n => format!("{n} cambios esperan tu respuesta."),
    };
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(text).color(p.warning).size(12.5));
        if theme::clicked_once(&ui.add(theme::secondary_button(p, "Revisar"))) {
            app.agent_writes.review();
        }
    });
}

fn tabs(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (tab, label) in [
            (AgentsTab::Access, "Acceso"),
            (AgentsTab::Apps, "Aplicaciones"),
            (AgentsTab::Activity, "Actividad"),
        ] {
            let selected = app.agents.tab == tab;
            if theme::underline_tab(ui, label, selected, false, false, p).0 {
                app.show_agents_tab(tab);
            }
        }
    });
}

/// Each tab stays where it was left.
fn scroll(ui: &mut egui::Ui, id: &str, content: impl FnOnce(&mut egui::Ui)) {
    ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // The bar floats over the content: this keeps it off the buttons.
            ui.set_max_width(ui.available_width() - 8.0);
            content(ui);
        });
}

fn wrapped(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    ui.add(Label::new(RichText::new(text).color(color).size(12.5)).wrap());
}
