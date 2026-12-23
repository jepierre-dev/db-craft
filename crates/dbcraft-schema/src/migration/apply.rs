use dbcraft_core::domain::schema::{
    MigrationError, MigrationOptions, MigrationPlan, MigrationReport, MigrationRequest, ObjectId,
    SchemaModel,
};
use dbcraft_core::{DatabaseSession, TxState};

use super::{differences, plan_migration, reconcile, Differences};

/// A design ready to be applied, together with the plan the user has seen.
#[derive(Debug, Clone)]
pub struct Migration {
    /// The schema as it was imported.
    pub base: SchemaModel,
    pub design: SchemaModel,
    pub plan: MigrationPlan,
}

impl Migration {
    pub fn new(base: SchemaModel, design: SchemaModel, options: MigrationOptions) -> Self {
        let plan = plan_migration(&base, &design, options);
        Self { base, design, plan }
    }
}

#[derive(Debug, Clone)]
pub struct MigrationResult {
    pub report: MigrationReport,
    /// The schema read once everything was done. It is the base of the next design. `None` if
    /// the connection failed just then.
    pub schema: Option<SchemaModel>,
    pub differences: Differences,
}

/// Applies the plan if the database is still the one it was made for, and checks the outcome.
/// `confirmed` lists the objects of `plan.destructive` whose loss has been accepted.
pub async fn apply_migration(
    session: &mut dyn DatabaseSession,
    migration: &Migration,
    confirmed: &[ObjectId],
) -> Result<MigrationResult, MigrationError> {
    if session.tx_state() != TxState::Idle {
        return Err(MigrationError::Rejected(
            "la sesión tiene una transacción abierta; confírmala o deshazla antes".to_string(),
        ));
    }
    let current = session.read_schema().await.map_err(|error| {
        MigrationError::Rejected(format!("no se pudo volver a leer el esquema: {error}"))
    })?;
    let target = reconcile(&migration.base, &migration.design, &current)
        .map_err(MigrationError::Conflict)?;
    // The user approved some exact SQL. If the current schema needs another one, it has to be
    // shown again.
    let plan = plan_migration(&current, &target, migration.plan.options.clone());
    if plan != migration.plan {
        let changes = crate::diff(&migration.base, &current).changes;
        let mut reasons: Vec<_> = changes.iter().map(|c| c.action.to_string()).collect();
        if reasons.is_empty() {
            reasons.push("el plan ya no corresponde a este diseño".to_string());
        }
        return Err(MigrationError::Conflict(reasons));
    }

    let request = MigrationRequest {
        plan,
        expected: current,
        confirmed: confirmed.to_vec(),
    };
    let mut report = session.apply_migration(&request).await?;
    let (schema, differences) = match session.read_schema().await {
        Ok(schema) => {
            let differences = differences(&target, &schema);
            (Some(schema), differences)
        }
        Err(error) => {
            report.notes.push(format!(
                "los cambios están aplicados, pero no se pudo volver a leer el esquema para \
                 comprobarlo: {error}"
            ));
            (None, Differences::default())
        }
    };
    Ok(MigrationResult {
        report,
        schema,
        differences,
    })
}
