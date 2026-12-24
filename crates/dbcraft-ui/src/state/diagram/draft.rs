use dbcraft_core::domain::schema::ObjectId;
use dbcraft_design::Edit;

/// What a text field of the editor is about.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    TableName(ObjectId),
    ColumnName(ObjectId),
    ColumnType(ObjectId),
    ColumnDefault(ObjectId),
    ConstraintName(ObjectId),
    IndexName(ObjectId),
    EnumName(ObjectId),
    /// One value per line.
    EnumValues(ObjectId),
}

/// Text being written. It becomes an edit when the user is done with the field, not with each
/// letter: half a type is not a type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub field: Field,
    pub text: String,
}

impl Draft {
    pub fn into_edit(self) -> Edit {
        let text = self.text;
        match self.field {
            Field::TableName(table) => Edit::RenameTable { table, name: text },
            Field::ColumnName(column) => Edit::RenameColumn { column, name: text },
            Field::ColumnType(column) => Edit::SetType {
                column,
                native: text,
            },
            Field::ColumnDefault(column) => Edit::SetDefault {
                column,
                default: Some(text),
            },
            Field::ConstraintName(constraint) => Edit::RenameConstraint {
                constraint,
                name: text,
            },
            Field::IndexName(index) => Edit::RenameIndex { index, name: text },
            Field::EnumName(enum_type) => Edit::RenameEnum {
                enum_type,
                name: text,
            },
            Field::EnumValues(enum_type) => Edit::SetEnumValues {
                enum_type,
                values: text
                    .lines()
                    .map(|line| line.trim().to_string())
                    .filter(|line| !line.is_empty())
                    .collect(),
            },
        }
    }
}
