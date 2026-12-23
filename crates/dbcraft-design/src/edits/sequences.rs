use dbcraft_core::domain::schema::{OpaqueKind, OpaqueObject, QualifiedName, SchemaModel};

/// PostgreSQL drops the sequence of a `serial` with its column, or with its table. `column` is
/// `None` if it is the whole table that goes away.
pub fn drop_owned(model: &mut SchemaModel, table: &QualifiedName, column: Option<&str>) {
    let owned: Vec<QualifiedName> = model
        .opaque
        .iter()
        .filter(|o| o.parent.as_ref() == Some(table))
        .filter_map(|o| owned_by(o, column))
        .collect();
    if owned.is_empty() {
        return;
    }
    model.opaque.retain(|o| {
        let is_sequence = o.kind == OpaqueKind::Sequence && owned.contains(&o.name);
        let is_link = o.parent.as_ref() == Some(table) && owned_by(o, column).is_some();
        !is_sequence && !is_link
    });
}

/// The sequence that this setting ties to the column.
fn owned_by(setting: &OpaqueObject, column: Option<&str>) -> Option<QualifiedName> {
    let name = setting.name.name.strip_suffix(" OWNED BY")?;
    if setting.kind != OpaqueKind::Setting {
        return None;
    }
    if let Some(column) = column {
        let definition = setting.definition.as_deref()?;
        let quoted = format!(".\"{}\"", column.replace('"', "\"\""));
        let plain = format!(".{column}");
        // A plain name never has dots, or it would be quoted.
        let is_plain = !column.contains('.') && definition.ends_with(&plain);
        if !is_plain && !definition.ends_with(&quoted) {
            return None;
        }
    }
    Some(QualifiedName::new(setting.name.schema.clone(), name))
}
