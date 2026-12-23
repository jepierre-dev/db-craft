use dbcraft_core::domain::schema::{ObjectId, SchemaModel, Table};

use crate::edit::EditError;

type Found<T> = Result<T, EditError>;

pub fn table(model: &SchemaModel, id: &ObjectId) -> Found<usize> {
    let place = model.tables.iter().position(|t| &t.id == id);
    place.ok_or_else(|| missing_table(model, id))
}

/// Tables kept as text are there, but only to be seen.
fn missing_table(model: &SchemaModel, id: &ObjectId) -> EditError {
    match model.opaque.iter().find(|o| &o.id == id) {
        Some(object) => EditError::refused(format!(
            "«{}» se guarda como texto porque usa opciones que el editor no entiende: es de solo \
             lectura.",
            object.name
        )),
        None => EditError::NotFound,
    }
}

/// Places of the table and of its column.
pub fn column(model: &SchemaModel, id: &ObjectId) -> Found<(usize, usize)> {
    find_in(model, |t| t.columns.iter().position(|c| &c.id == id))
}

pub fn constraint(model: &SchemaModel, id: &ObjectId) -> Found<(usize, usize)> {
    find_in(model, |t| t.constraints.iter().position(|c| &c.id == id))
}

pub fn index(model: &SchemaModel, id: &ObjectId) -> Found<(usize, usize)> {
    find_in(model, |t| t.indexes.iter().position(|i| &i.id == id))
}

fn find_in(model: &SchemaModel, place: impl Fn(&Table) -> Option<usize>) -> Found<(usize, usize)> {
    let mut tables = model.tables.iter().enumerate();
    tables
        .find_map(|(i, table)| Some((i, place(table)?)))
        .ok_or(EditError::NotFound)
}

/// Names of some columns of a table, which cannot be repeated.
pub fn column_names(table: &Table, ids: &[ObjectId]) -> Found<Vec<String>> {
    if ids.is_empty() {
        return Err(EditError::refused("Elige al menos una columna."));
    }
    let mut names: Vec<String> = Vec::with_capacity(ids.len());
    for id in ids {
        let column = table.columns.iter().find(|c| &c.id == id);
        let name = &column.ok_or(EditError::NotFound)?.name;
        if names.contains(name) {
            return Err(EditError::refused(format!("«{name}» está repetida.")));
        }
        names.push(name.clone());
    }
    Ok(names)
}

/// A name without the spaces around it, which are never wanted.
pub fn name(written: &str) -> Found<String> {
    let name = written.trim();
    if name.is_empty() {
        return Err(EditError::refused("El nombre no puede estar vacío."));
    }
    if name.contains('\0') {
        return Err(EditError::refused(
            "El nombre tiene un carácter que no se admite.",
        ));
    }
    Ok(name.to_string())
}
