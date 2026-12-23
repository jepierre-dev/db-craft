//! Parts of a graph that can be drawn on their own.

use crate::graph::{DiagramGraph, Mark, Relation};

impl DiagramGraph {
    /// The table and the ones up to `levels` relations away, whoever references whom. Ascending.
    pub fn around(&self, table: usize, levels: usize) -> Vec<usize> {
        let count = self.tables.len();
        if table >= count {
            return Vec::new();
        }
        let mut near = vec![Vec::new(); count];
        for relation in self.relations.iter().filter(|r| self.is_valid(r)) {
            near[relation.source].push(relation.target);
            near[relation.target].push(relation.source);
        }
        let mut reached = vec![false; count];
        reached[table] = true;
        let mut edge = vec![table];
        for _ in 0..levels {
            let mut next = Vec::new();
            for other in edge.into_iter().flat_map(|t| &near[t]) {
                if !std::mem::replace(&mut reached[*other], true) {
                    next.push(*other);
                }
            }
            edge = next;
        }
        (0..count).filter(|&i| reached[i]).collect()
    }

    /// Only these tables, in this order, with the relations between them.
    pub fn subset(&self, tables: &[usize]) -> DiagramGraph {
        let mut place = vec![None; self.tables.len()];
        for (new, &old) in tables.iter().enumerate() {
            place[old] = Some(new);
        }
        let find = |table: usize| place.get(table).copied().flatten();
        DiagramGraph {
            tables: tables.iter().map(|&i| self.tables[i].clone()).collect(),
            relations: self
                .relations
                .iter()
                .filter_map(|relation| {
                    Some(Relation {
                        source: find(relation.source)?,
                        target: find(relation.target)?,
                        ..relation.clone()
                    })
                })
                .collect(),
        }
    }

    /// As it will be once everything that is going away is gone, and which table each one was.
    pub(crate) fn without_removed(&self) -> (DiagramGraph, Vec<usize>) {
        let stays = |mark: Mark| mark != Mark::Removed;
        let kept: Vec<usize> = (0..self.tables.len())
            .filter(|&i| stays(self.tables[i].mark))
            .collect();
        let mut graph = self.subset(&kept);
        for relation in graph.relations.iter().filter(|r| !stays(r.mark)) {
            for &column in &relation.source_columns {
                let still = graph.relations.iter().any(|r| {
                    let same = r.source == relation.source && r.source_columns.contains(&column);
                    same && stays(r.mark)
                });
                let columns = &mut graph.tables[relation.source].columns;
                if let Some(column) = columns.get_mut(column) {
                    column.foreign_key &= still;
                }
            }
        }
        graph.relations.retain(|r| stays(r.mark));
        // Columns that go away are not at the end, so the others change of place.
        let places: Vec<Vec<Option<usize>>> = graph
            .tables
            .iter()
            .map(|table| {
                let mut next = 0..;
                let columns = table.columns.iter();
                columns
                    .map(|c| stays(c.mark).then(|| next.next()).flatten())
                    .collect()
            })
            .collect();
        for relation in &mut graph.relations {
            for (table, columns) in [
                (relation.source, &mut relation.source_columns),
                (relation.target, &mut relation.target_columns),
            ] {
                let place = |c: &usize| places[table].get(*c).copied().flatten();
                *columns = columns.iter().filter_map(place).collect();
            }
        }
        for table in &mut graph.tables {
            table.columns.retain(|c| stays(c.mark));
        }
        (graph, kept)
    }
}
