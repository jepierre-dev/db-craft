use dbcraft_core::domain::schema::{Index, IndexKey, IndexPart, ObjectId, SchemaModel};

use super::{find, Outcome};
use crate::design::Applied;
use crate::edit::EditError;
use crate::names::relation_name;

pub fn add(
    model: &mut SchemaModel,
    table: &ObjectId,
    columns: &[ObjectId],
    unique: bool,
) -> Outcome {
    let place = find::table(model, table)?;
    let table = &model.tables[place];
    let columns = find::column_names(table, columns)?;
    let wanted = format!("{}_{}_idx", table.name.name, columns.join("_"));
    let part = |name: String| IndexPart {
        key: IndexKey::Column(name),
        descending: false,
    };
    let index = Index {
        id: ObjectId::generate(),
        name: relation_name(model, table, &wanted),
        unique,
        parts: columns.into_iter().map(part).collect(),
        predicate: None,
        method: None,
        native: None,
    };
    let created = index.id.clone();
    model.tables[place].indexes.push(index);
    Ok(Applied::created(created))
}

pub fn set(
    model: &mut SchemaModel,
    id: &ObjectId,
    columns: &[(ObjectId, bool)],
    unique: bool,
) -> Outcome {
    let (table, place) = find::index(model, id)?;
    let table = &mut model.tables[table];
    let ids: Vec<ObjectId> = columns.iter().map(|(id, _)| id.clone()).collect();
    let names = find::column_names(table, &ids)?;
    let parts: Vec<IndexPart> = names
        .into_iter()
        .zip(columns)
        .map(|(name, &(_, descending))| IndexPart {
            key: IndexKey::Column(name),
            descending,
        })
        .collect();
    let index = &mut table.indexes[place];
    if index.parts == parts && index.unique == unique {
        return Ok(Applied::default());
    }
    if !is_editable(index) {
        return Err(EditError::refused(format!(
            "El índice «{}» usa expresiones u opciones que el editor no entiende. Se puede \
             renombrar o eliminar, y crear otro.",
            index.name
        )));
    }
    index.parts = parts;
    index.unique = unique;
    Ok(Applied::default())
}

/// Whether it is only made of columns.
fn is_editable(index: &Index) -> bool {
    let plain = |part: &IndexPart| matches!(part.key, IndexKey::Column(_));
    index.native.is_none() && index.parts.iter().all(plain)
}

pub fn rename(model: &mut SchemaModel, id: &ObjectId, name: &str) -> Outcome {
    let (table, place) = find::index(model, id)?;
    let name = find::name(name)?;
    let index = &mut model.tables[table].indexes[place];
    if index.name != name && index.native.is_some() {
        return Err(EditError::refused(format!(
            "El índice «{}» se guarda como texto: solo se puede eliminar.",
            index.name
        )));
    }
    index.name = name;
    Ok(Applied::default())
}

pub fn drop(model: &mut SchemaModel, id: &ObjectId) -> Outcome {
    let (table, place) = find::index(model, id)?;
    model.tables[table].indexes.remove(place);
    Ok(Applied::default())
}
