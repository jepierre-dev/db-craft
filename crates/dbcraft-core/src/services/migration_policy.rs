use crate::domain::schema::{MigrationError, MigrationRequest};
use crate::domain::{ConnectionConfig, TxState};

/// Decides whether a connection may change its schema. Every driver asks before running a plan,
/// so no interface can skip it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationPolicy {
    is_production: bool,
    is_read_only: bool,
}

impl MigrationPolicy {
    pub fn new(config: &ConnectionConfig) -> Self {
        let tag = config.color_tag.as_deref().unwrap_or_default();
        Self {
            is_production: tag.trim().to_ascii_lowercase().starts_with("prod"),
            is_read_only: config.read_only,
        }
    }

    /// Forbids whatever any of the two forbids.
    pub(crate) fn stricter(self, other: Self) -> Self {
        Self {
            is_production: self.is_production || other.is_production,
            is_read_only: self.is_read_only || other.is_read_only,
        }
    }

    /// Fails with the reason if this connection cannot change its schema at all.
    pub(crate) fn allow_changes(&self) -> Result<(), String> {
        if self.is_production {
            return Err(
                "la conexión está marcada como producción; copia el SQL y aplícalo por el \
                 procedimiento de esa base"
                    .to_string(),
            );
        }
        if self.is_read_only {
            return Err("la conexión es de solo lectura".to_string());
        }
        Ok(())
    }

    pub fn authorize(
        &self,
        request: &MigrationRequest,
        tx_state: TxState,
    ) -> Result<(), MigrationError> {
        let reject = |reason: String| Err(MigrationError::Rejected(reason));
        self.allow_changes().map_err(MigrationError::Rejected)?;
        if tx_state != TxState::Idle {
            return reject(
                "la sesión tiene una transacción abierta; confírmala o deshazla antes".to_string(),
            );
        }
        let plan = &request.plan;
        if !plan.unsupported.is_empty() {
            return reject(plan.unsupported.join("; "));
        }
        let unconfirmed: Vec<&str> = plan
            .destructive
            .iter()
            .filter(|change| !request.confirmed.contains(&change.object))
            .map(|change| change.description.as_str())
            .collect();
        if !unconfirmed.is_empty() {
            let list = unconfirmed.join("; ");
            return reject(format!("falta confirmar cambios que pierden datos: {list}"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::schema::{
        DestructiveChange, MigrationOptions, MigrationPlan, ObjectId, SchemaModel,
    };
    use crate::domain::EngineKind;

    fn request() -> MigrationRequest {
        let lost = |name: &str| DestructiveChange {
            object: ObjectId::from_name(name),
            description: format!("Eliminar {name}"),
        };
        MigrationRequest {
            plan: MigrationPlan {
                engine: EngineKind::Sqlite,
                options: MigrationOptions::default(),
                opening: Vec::new(),
                checks: Vec::new(),
                steps: Vec::new(),
                destructive: vec![lost("a"), lost("b")],
                unsupported: Vec::new(),
                databases: Vec::new(),
            },
            expected: SchemaModel::empty(EngineKind::Sqlite),
            confirmed: vec![ObjectId::from_name("a"), ObjectId::from_name("b")],
        }
    }

    fn reason(config: &ConnectionConfig, request: &MigrationRequest, tx: TxState) -> String {
        let result = MigrationPolicy::new(config).authorize(request, tx);
        result.map_or_else(|e| e.to_string(), |()| "ok".to_string())
    }

    #[test]
    fn only_confirmed_plans_on_ordinary_connections_can_run() {
        let config = ConnectionConfig::sqlite_memory("x");
        assert_eq!(reason(&config, &request(), TxState::Idle), "ok");
        for tx in [TxState::InTransaction, TxState::FailedTransaction] {
            assert!(reason(&config, &request(), tx).contains("transacción abierta"));
        }

        let mut production = config.clone();
        production.color_tag = Some("prod".to_string());
        assert!(reason(&production, &request(), TxState::Idle).contains("producción"));
        let mut read_only = config.clone();
        read_only.read_only = true;
        assert!(reason(&read_only, &request(), TxState::Idle).contains("solo lectura"));
    }

    #[test]
    fn each_loss_needs_its_own_confirmation() {
        let config = ConnectionConfig::sqlite_memory("x");
        let mut partial = request();
        partial.confirmed.pop();
        let message = reason(&config, &partial, TxState::Idle);
        assert!(message.contains("Eliminar b") && !message.contains("Eliminar a"));

        let mut impossible = request();
        impossible.plan.unsupported.push("algo".to_string());
        assert!(reason(&config, &impossible, TxState::Idle).contains("algo"));
    }
}
