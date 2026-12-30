use egui::{UserAttentionType, ViewportCommand};

use crate::app::DbCraftApp;
use crate::runtime::write_desk::{DeskEvent, WriteDesk};
use crate::state::write_review::Stage;
use crate::state::write_shown::connection_in_words;
use crate::state::Level;

impl DbCraftApp {
    /// Makes this window able to receive the changes that agents propose, and to run them when
    /// the user approves them.
    pub fn with_agent_writes(mut self) -> Self {
        let source = self.store.as_ref().and_then(|store| store.source());
        let started = source.map(|source| {
            let runtime = self.worker.runtime();
            WriteDesk::start(source, self.registry.clone(), runtime, self.ctx.clone())
        });
        match started {
            Some(Ok(desk)) => self.write_desk = Some(desk),
            Some(Err(err)) => self.write_desk_failed(&err.to_string()),
            // Already told: there is no local database, so agents have no permission either.
            None => {}
        }
        self
    }

    pub(super) fn process_write_events(&mut self) {
        let events = self.write_desk.as_ref().map(WriteDesk::drain_events);
        for event in events.into_iter().flatten() {
            match event {
                DeskEvent::Received(proposal) => self.agent_writes.receive(*proposal),
                DeskEvent::Withdrawn { id, why } => self.agent_writes.withdraw(id, why),
                DeskEvent::Ended { id, end } => self.agent_writes.finish(id, end),
                DeskEvent::Failed(err) => self.write_desk_failed(&err),
            }
        }
    }

    /// With the window minimized nothing is drawn, and that is when it matters most.
    pub(super) fn call_for_attention(&mut self, ctx: &egui::Context) {
        self.agent_writes.forget_expired();
        // `focused` is the one of the last frame drawn.
        if self.agent_writes.take_call_for_attention() && !ctx.input(|i| i.raw.focused) {
            let command = ViewportCommand::RequestUserAttention(UserAttentionType::Informational);
            ctx.send_viewport_cmd(command);
        }
    }

    /// Right after the dialog, so that an answer does not wait for another frame.
    pub(super) fn send_write_decisions(&mut self) {
        if let Some(desk) = &self.write_desk {
            for decision in self.agent_writes.take_decisions() {
                desk.decide(decision);
            }
        }
    }

    pub(super) fn write_lost_on_exit(&self) -> Option<String> {
        let dialog = self.agent_writes.dialog.as_ref()?;
        let Stage::Running { change, .. } = &dialog.stage else {
            return None;
        };
        Some(format!(
            "El cambio que aprobaste en {} todavía se está ejecutando: se detendrá y se deshará.",
            connection_in_words(&change.connection, change.group.as_deref())
        ))
    }

    /// The desk goes on trying, so closing again later may not have to ask.
    pub(super) fn permission_lost_on_exit(&self) -> Option<String> {
        let desk = self.write_desk.as_ref()?;
        desk.is_taking_permission_away().then(|| {
            "Todavía no se ha guardado que los agentes dejen de escribir, porque otro programa \
             está usando la base de datos local de DB Craft. Si cierras ahora, puede que conserven \
             el permiso."
                .to_string()
        })
    }

    fn write_desk_failed(&mut self, err: &str) {
        let text = format!("Problema con los cambios que proponen los agentes de IA: {err}");
        self.messages.notify(Level::Error, text);
    }
}
