use dbcraft_core::domain::schema::{ConstraintKind, ObjectId, QualifiedName, SchemaModel};

use crate::sql_text::{is_plain, normalized, quote, quote_qualified, replace_names};

/// How a column declares that it holds values of an enum, with quotes only if they are needed.
pub fn type_name(name: &QualifiedName) -> String {
    let part = |text: &str| match is_plain(text) && !text.starts_with(|c: char| c.is_ascii_digit())
    {
        true => text.to_string(),
        false => quote(text),
    };
    format!("{}.{}", part(&name.schema), part(&name.name))
}

/// Whether `native` is that enum, or an array of it.
pub fn mentions_type(native: &str, enum_name: &QualifiedName) -> bool {
    let native = normalized(native);
    let rest = native.strip_prefix(&normalized(&quote_qualified(enum_name)));
    rest.is_some_and(|rest| matches!(rest.trim(), "" | "[ ]"))
}

/// Renames an enum in every column, default value and expression that uses it. Returns `false` if
/// there is no such enum.
pub fn rename_enum(model: &mut SchemaModel, enum_type: &ObjectId, new_name: &str) -> bool {
    let Some(target) = model.enums.iter_mut().find(|e| &e.id == enum_type) else {
        return false;
    };
    let old = target.name.clone();
    if old.name == new_name {
        return true;
    }
    target.name.name = new_name.to_string();
    let new_type = type_name(&target.name);

    let replace = |sql: &mut String| {
        *sql = replace_names(sql, |qualifier, name| {
            let same = name == old.name && qualifier == Some(old.schema.as_str());
            same.then(|| new_name.to_string())
        });
    };
    for table in &mut model.tables {
        for column in &mut table.columns {
            let native = &mut column.column_type.native;
            if mentions_type(native, &old) {
                let array = if native.ends_with(']') { "[]" } else { "" };
                *native = format!("{new_type}{array}");
            }
            column.default.iter_mut().for_each(replace);
            if let Some(generated) = &mut column.generated {
                replace(&mut generated.expression);
            }
        }
        for constraint in &mut table.constraints {
            if let ConstraintKind::Check { expression } = &mut constraint.kind {
                replace(expression);
            }
            constraint.native.iter_mut().for_each(replace);
        }
        for index in &mut table.indexes {
            index.predicate.iter_mut().for_each(replace);
            index.native.iter_mut().for_each(replace);
        }
    }
    true
}
