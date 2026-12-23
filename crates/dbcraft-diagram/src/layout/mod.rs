//! Layered automatic layout. Referenced tables go to the left and the ones that reference them
//! to the right, so relations read in one direction.
//!
//! 1. Split the graph into groups with no relation between them ([`components`]).
//! 2. Assign a layer to each table, ignoring the direction of what closes a cycle ([`layers`]).
//! 3. Reserve lanes for the relations that cross layers ([`slots`]) and order each layer to
//!    reduce crossings ([`order`]).
//! 4. Give coordinates to tables and lines ([`place`]) and pack the groups ([`pack`]).
//!
//! It is deterministic: nothing depends on hashing, time or randomness.

mod components;
mod layers;
mod order;
mod pack;
mod place;
mod slots;

use crate::geometry::{Point, Rect};
use crate::graph::DiagramGraph;
use crate::{metrics, route};

/// Free space around a table.
pub(crate) const TABLE_GAP: f32 = 36.0;
/// Free space between unrelated groups.
const GROUP_GAP: f32 = 72.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// One per table, in the same order.
    pub tables: Vec<Rect>,
    /// One per relation, from the source column to the target column. Empty if it is not valid.
    pub routes: Vec<Vec<Point>>,
}

/// Relation between two different tables of a group.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Link {
    pub relation: usize,
    /// Table with the foreign key.
    pub child: usize,
    /// Referenced table.
    pub parent: usize,
    pub child_offset: f32,
    pub parent_offset: f32,
}

pub fn layout(graph: &DiagramGraph) -> Layout {
    let sizes: Vec<(f32, f32)> = graph.tables.iter().map(metrics::table_size).collect();
    let mut tables: Vec<Rect> = sizes
        .iter()
        .map(|&(w, h)| Rect::new(0.0, 0.0, w, h))
        .collect();
    let mut routes = vec![Vec::new(); graph.relations.len()];

    let links: Vec<Link> = graph
        .relations
        .iter()
        .enumerate()
        .filter(|(_, r)| graph.is_valid(r) && r.source != r.target)
        .map(|(relation, r)| {
            let (child_offset, parent_offset) = route::anchor_offsets(graph, r);
            Link {
                relation,
                child: r.source,
                parent: r.target,
                child_offset,
                parent_offset,
            }
        })
        .collect();

    let mut groups = Vec::new();
    for group in components::split(sizes.len(), &links) {
        let placed = place_group(&group, &sizes);
        for &(table, position) in &placed.tables {
            let (w, h) = sizes[table];
            tables[table] = Rect::new(position.x, position.y, w, h);
        }
        for (relation, points) in placed.routes {
            routes[relation] = points;
        }
        groups.push((group, placed.width, placed.height));
    }

    let boxes: Vec<(f32, f32)> = groups.iter().map(|&(_, w, h)| (w, h)).collect();
    for ((group, _, _), origin) in groups.iter().zip(pack::pack(&boxes, GROUP_GAP)) {
        for &table in &group.tables {
            tables[table] = tables[table].translated(origin.x, origin.y);
        }
        for link in &group.links {
            for point in &mut routes[link.relation] {
                point.x += origin.x;
                point.y += origin.y;
            }
        }
    }

    for (i, relation) in graph.relations.iter().enumerate() {
        if graph.is_valid(relation) && relation.source == relation.target {
            routes[i] = route::direct(graph, relation, &tables);
        }
    }
    Layout { tables, routes }
}

fn place_group(group: &components::Group, sizes: &[(f32, f32)]) -> place::Placed {
    let ranks = layers::assign(group);
    let mut grid = slots::Slots::build(group, sizes, &ranks);
    order::reduce_crossings(&mut grid);

    // A table referenced by hundreds would make an endless column: fold it into several.
    let folded = layers::fold_tall(&grid, group, sizes);
    if folded != ranks {
        grid = slots::Slots::build(group, sizes, &folded);
        order::reduce_crossings(&mut grid);
    }
    place::place(&grid, group, sizes)
}
