use std::mem::size_of;

use super::{
    Column, Constraint, ConstraintKind, EnumType, Index, IndexKey, ObjectId, OpaqueObject,
    QualifiedName, SchemaModel, Table,
};

impl SchemaModel {
    /// Approximate memory taken by the model, in bytes. It counts what each text and list
    /// holds, but not what the allocator adds to them.
    pub fn heap_size(&self) -> usize {
        list(&self.tables, table) + list(&self.enums, enum_type) + list(&self.opaque, opaque)
    }
}

fn list<T>(items: &Vec<T>, content: impl Fn(&T) -> usize) -> usize {
    items.capacity() * size_of::<T>() + items.iter().map(content).sum::<usize>()
}

fn text(text: &Option<String>) -> usize {
    text.as_ref().map_or(0, String::capacity)
}

fn texts(items: &Vec<String>) -> usize {
    list(items, String::capacity)
}

fn id(id: &ObjectId) -> usize {
    id.as_str().len()
}

fn name(name: &QualifiedName) -> usize {
    name.schema.capacity() + name.name.capacity()
}

fn table(t: &Table) -> usize {
    id(&t.id)
        + name(&t.name)
        + list(&t.columns, column)
        + list(&t.constraints, constraint)
        + list(&t.indexes, index)
        + list(&t.options, |_| 0)
        + text(&t.comment)
}

fn column(c: &Column) -> usize {
    let identity = c.identity.as_ref().map_or(0, |i| text(&i.options));
    let generated = c.generated.as_ref().map_or(0, |g| g.expression.capacity());
    let texts = [&c.default, &c.collation, &c.extra, &c.comment];
    id(&c.id)
        + c.name.capacity()
        + c.column_type.native.capacity()
        + identity
        + generated
        + texts.into_iter().map(text).sum::<usize>()
}

fn constraint(c: &Constraint) -> usize {
    let kind = match &c.kind {
        ConstraintKind::PrimaryKey { columns } | ConstraintKind::Unique { columns } => {
            texts(columns)
        }
        ConstraintKind::ForeignKey(fk) => {
            texts(&fk.columns) + name(&fk.referenced_table) + texts(&fk.referenced_columns)
        }
        ConstraintKind::Check { expression } => expression.capacity(),
    };
    id(&c.id) + text(&c.name) + kind + text(&c.native)
}

fn index(i: &Index) -> usize {
    let parts = list(&i.parts, |part| match &part.key {
        IndexKey::Column(sql) | IndexKey::Expression(sql) => sql.capacity(),
    });
    let texts = [&i.predicate, &i.method, &i.native];
    id(&i.id) + i.name.capacity() + parts + texts.into_iter().map(text).sum::<usize>()
}

fn enum_type(e: &EnumType) -> usize {
    id(&e.id) + name(&e.name) + texts(&e.values) + text(&e.comment)
}

fn opaque(o: &OpaqueObject) -> usize {
    id(&o.id) + name(&o.name) + o.parent.as_ref().map_or(0, name) + text(&o.definition)
}
