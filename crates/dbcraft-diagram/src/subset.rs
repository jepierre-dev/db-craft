//! Parts of a graph that can be drawn on their own.

use crate::graph::{DiagramGraph, Relation};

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
}
