//! Secrets that earlier versions left where they should not be. They are moved when the app
//! starts, with the window already open because the vault may ask the user something.

use dbcraft_storage::AppStore;
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::runtime::vault::Vault;
use crate::runtime::vault_chain::Done;
use crate::state::Level;

/// Connections whose secrets are being moved to where they belong, once per start.
pub(super) struct Protection {
    request: Uuid,
    connections: Vec<Uuid>,
}

impl Protection {
    /// `None` if there was nothing to ask the vault, and so everything is in order already.
    pub fn start(store: &AppStore, vault: &mut Vault) -> Option<Self> {
        let connections = store.protect_without_vault()?;
        let request = vault.change(Uuid::nil(), store.source()?, |store| {
            store.protect_secrets();
            Ok(Done::Other)
        });
        Some(Self {
            request,
            connections,
        })
    }
}

impl DbCraftApp {
    /// Its secrets are not where they should yet. Using it now could send one to another place.
    pub(crate) fn is_being_protected(&self, id: Uuid) -> bool {
        let protection = self.protection.as_ref();
        protection.is_some_and(|p| p.connections.contains(&id))
    }

    pub(crate) fn is_unusable(&self, id: Uuid) -> bool {
        self.is_being_deleted(id) || self.is_being_protected(id)
    }

    /// Why nothing can be done with it for now.
    pub(super) fn why_unusable(&self, id: Uuid, name: &str) -> Option<String> {
        if self.is_being_deleted(id) {
            return Some(format!("«{name}» se está eliminando."));
        }
        self.is_being_protected(id).then(|| {
            format!(
                "Se están poniendo en orden las contraseñas de «{name}» en el llavero del \
                 sistema. Podrás usarla cuando termine: puede estar esperando tu permiso."
            )
        })
    }

    /// If it cannot be used, it says why.
    pub(super) fn warn_if_unusable(&mut self, id: Uuid, name: &str) -> bool {
        let why = self.why_unusable(id, name);
        let is_unusable = why.is_some();
        if let Some(why) = why {
            self.messages.notify(Level::Warning, why);
        }
        is_unusable
    }

    pub(super) fn finish_protection(&mut self, request: Uuid) {
        if let Some(done) = self.protection.take_if(|p| p.request == request) {
            for id in done.connections {
                self.show_as_saved(id);
            }
            self.refresh_connections();
        }
    }
}
