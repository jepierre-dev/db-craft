/// How something compares to what is really in the database, while the diagram is being edited.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    #[default]
    Same,
    New,
    Changed,
    /// Still drawn, so that it can be seen that it goes away.
    Removed,
}

/// Neutral input of the diagram. Whoever knows the database fills it in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiagramGraph {
    pub tables: Vec<Table>,
    pub relations: Vec<Relation>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    /// Shown only when it is not empty.
    pub schema: String,
    pub name: String,
    pub columns: Vec<Column>,
    pub mark: Mark,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// As the engine writes it, e.g. `numeric(10,2)`.
    pub data_type: String,
    pub primary_key: bool,
    pub foreign_key: bool,
    pub nullable: bool,
    /// Unique by itself, not as part of a longer key.
    pub unique: bool,
    pub mark: Mark,
}

/// Foreign key: `source` holds the reference and `target` is the referenced table.
///
/// Tables are indexes into [`DiagramGraph::tables`] and columns into [`Table::columns`]. Both
/// column lists follow the order of the key, so they pair up. An index that does not exist never
/// panics: the relation is skipped, or anchored to the table header if only the column is wrong.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Relation {
    pub name: String,
    pub source: usize,
    pub source_columns: Vec<usize>,
    pub target: usize,
    pub target_columns: Vec<usize>,
    pub mark: Mark,
}

impl DiagramGraph {
    pub fn is_valid(&self, relation: &Relation) -> bool {
        relation.source < self.tables.len() && relation.target < self.tables.len()
    }

    /// True when a source row may reference nothing.
    pub fn is_optional(&self, relation: &Relation) -> bool {
        self.source_columns(relation).any(|c| c.nullable)
    }

    /// True when at most one source row can reference each target row.
    pub fn is_one_to_one(&self, relation: &Relation) -> bool {
        let Some(table) = self.tables.get(relation.source) else {
            return false;
        };
        let mut key = (0..table.columns.len())
            .filter(|&i| table.columns[i].primary_key)
            .peekable();
        let covers_key = key.peek().is_some() && key.all(|i| relation.source_columns.contains(&i));
        covers_key || self.source_columns(relation).any(|c| c.unique)
    }

    fn source_columns<'a>(&'a self, relation: &'a Relation) -> impl Iterator<Item = &'a Column> {
        let columns = self.tables.get(relation.source).map(|t| &t.columns);
        relation
            .source_columns
            .iter()
            .filter_map(move |&i| columns?.get(i))
    }
}

impl Table {
    pub fn qualified_name(&self) -> String {
        if self.schema.is_empty() {
            self.name.clone()
        } else {
            format!("{}.{}", self.schema, self.name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(primary_key: bool, nullable: bool, unique: bool) -> Column {
        Column {
            primary_key,
            nullable,
            unique,
            ..Column::default()
        }
    }

    fn graph(columns: Vec<Column>) -> DiagramGraph {
        DiagramGraph {
            tables: vec![Table {
                columns,
                ..Table::default()
            }],
            relations: Vec::new(),
        }
    }

    fn relation(source_columns: Vec<usize>) -> Relation {
        Relation {
            source_columns,
            ..Relation::default()
        }
    }

    #[test]
    fn a_key_that_is_only_part_of_the_primary_key_can_repeat() {
        let g = graph(vec![column(true, false, false), column(true, false, false)]);
        assert!(!g.is_one_to_one(&relation(vec![0])));
        assert!(g.is_one_to_one(&relation(vec![0, 1])));
    }

    #[test]
    fn unique_and_nullable_columns_decide_the_cardinality() {
        let g = graph(vec![column(false, true, true), column(false, false, false)]);
        assert!(g.is_one_to_one(&relation(vec![0])));
        assert!(g.is_optional(&relation(vec![0])));
        assert!(!g.is_one_to_one(&relation(vec![1])));
        assert!(!g.is_optional(&relation(vec![1])));
    }

    #[test]
    fn wrong_indexes_do_not_panic() {
        let g = graph(vec![column(false, false, false)]);
        let wrong = Relation {
            source: 9,
            source_columns: vec![4],
            ..Relation::default()
        };
        assert!(!g.is_valid(&wrong));
        assert!(!g.is_one_to_one(&wrong));
        assert!(!g.is_optional(&relation(vec![4])));
    }
}
