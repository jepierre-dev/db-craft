use std::collections::HashMap;

use dbcraft_diagram::DiagramGraph;

/// Leaves only the columns of the keys, which are all that the relations need.
pub fn only_keys(graph: &mut DiagramGraph) {
    let mut moved = Vec::new();
    for table in &mut graph.tables {
        let mut places = HashMap::new();
        let mut kept = Vec::new();
        for (old, column) in std::mem::take(&mut table.columns).into_iter().enumerate() {
            if column.primary_key || column.foreign_key || column.unique {
                places.insert(old, kept.len());
                kept.push(column);
            }
        }
        table.columns = kept;
        moved.push(places);
    }
    for relation in &mut graph.relations {
        // As in `DiagramSource`, a column that is not there still counts.
        let find = |table: usize, columns: &[usize]| {
            let places = &moved[table];
            let place = |c| places.get(c).copied().unwrap_or(usize::MAX);
            columns.iter().map(place).collect()
        };
        relation.source_columns = find(relation.source, &relation.source_columns);
        relation.target_columns = find(relation.target, &relation.target_columns);
    }
}

#[cfg(test)]
mod tests {
    use dbcraft_diagram::sample;

    use super::*;

    #[test]
    fn relations_keep_their_columns() {
        let whole = sample::workshop();
        let mut graph = whole.clone();
        only_keys(&mut graph);
        let columns = |g: &DiagramGraph| g.tables.iter().map(|t| t.columns.len()).sum::<usize>();
        assert!(columns(&graph) < columns(&whole));
        for (new, old) in graph.relations.iter().zip(&whole.relations) {
            let names = |g: &DiagramGraph, table: usize, columns: &[usize]| -> Vec<String> {
                let table = &g.tables[table];
                columns
                    .iter()
                    .map(|&c| table.columns[c].name.clone())
                    .collect()
            };
            for (a, b) in [
                (
                    names(&graph, new.source, &new.source_columns),
                    names(&whole, old.source, &old.source_columns),
                ),
                (
                    names(&graph, new.target, &new.target_columns),
                    names(&whole, old.target, &old.target_columns),
                ),
            ] {
                assert_eq!(a, b);
            }
        }
    }
}
