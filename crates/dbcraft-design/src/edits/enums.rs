use dbcraft_core::domain::schema::{EnumType, ObjectId, QualifiedName, SchemaModel};
use dbcraft_core::EngineKind;
use dbcraft_schema::{mentions_type, rename_enum};

use super::{find, Outcome};
use crate::design::Applied;
use crate::edit::EditError;

/// Whether `native` is this enum, or an array of it.
pub(crate) fn is_type(native: &str, enum_type: &EnumType) -> bool {
    mentions_type(native, &enum_type.name)
}

pub fn create(model: &mut SchemaModel, name: &QualifiedName, values: &[String]) -> Outcome {
    if model.engine == EngineKind::Sqlite {
        return Err(EditError::refused(
            "SQLite no tiene tipos enumerados: usa una comprobación o una tabla de valores.",
        ));
    }
    let enum_type = EnumType {
        id: ObjectId::generate(),
        name: QualifiedName::new(name.schema.clone(), find::name(&name.name)?),
        values: checked(values)?,
        comment: None,
    };
    let created = enum_type.id.clone();
    model.enums.push(enum_type);
    Ok(Applied::created(created))
}

pub fn rename(model: &mut SchemaModel, id: &ObjectId, name: &str) -> Outcome {
    let name = find::name(name)?;
    match rename_enum(model, id, &name) {
        true => Ok(Applied::default()),
        false => Err(EditError::NotFound),
    }
}

pub fn set_values(model: &mut SchemaModel, id: &ObjectId, values: &[String]) -> Outcome {
    let values = checked(values)?;
    let found = model.enums.iter_mut().find(|e| &e.id == id);
    found.ok_or(EditError::NotFound)?.values = values;
    Ok(Applied::default())
}

fn checked(values: &[String]) -> Result<Vec<String>, EditError> {
    for (i, value) in values.iter().enumerate() {
        if value.is_empty() {
            return Err(EditError::refused("Hay un valor vacío."));
        }
        // PostgreSQL limits them like names.
        if value.len() > 63 {
            return Err(EditError::refused(format!("«{value}» es demasiado largo.")));
        }
        if values[..i].contains(value) {
            return Err(EditError::refused(format!("«{value}» está repetido.")));
        }
    }
    Ok(values.to_vec())
}

pub fn drop(model: &mut SchemaModel, id: &ObjectId) -> Outcome {
    let place = model.enums.iter().position(|e| &e.id == id);
    let place = place.ok_or(EditError::NotFound)?;
    let enum_type = &model.enums[place];
    let columns = model.tables.iter().flat_map(|t| {
        let used = t.columns.iter();
        used.filter(|c| is_type(&c.column_type.native, enum_type))
            .map(|c| format!("{}.{}", t.name.name, c.name))
    });
    let columns: Vec<String> = columns.take(4).collect();
    if !columns.is_empty() {
        return Err(EditError::refused(format!(
            "«{}» se usa en {}: cambia antes el tipo de esas columnas.",
            enum_type.name.name,
            columns.join(", ")
        )));
    }
    model.enums.remove(place);
    Ok(Applied::default())
}
