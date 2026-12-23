//! Diagrams that already have an arrangement worth keeping: positions chosen by the user, or a
//! drawing whose schema has changed.

use std::collections::HashMap;

use crate::geometry::{Point, Rect};
use crate::graph::DiagramGraph;
use crate::layout::{layout, Layout, TABLE_GAP};
use crate::scene::{pieces, DiagramScene, CELL};
use crate::spatial::GridIndex;
use crate::spread::spread;
use crate::{metrics, route};

/// Room for the lines between a new table and the one it is placed next to.
const SIDE_GAP: f32 = 96.0;
/// Attempts above and below, before trying one column further.
const ROWS: i32 = 12;
const COLUMNS: i32 = 6;
const MIN_ROW: f32 = 1_600.0;

/// A drawing brought up to date.
pub struct Updated {
    pub scene: DiagramScene,
    /// Pairs of tables placed by hand where the first one has grown over the second one, which has
    /// had to make room.
    pub pushed: Vec<(usize, usize)>,
}

/// Where a table was left, and the size that it had then if it is known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub corner: Point,
    pub size: Option<(f32, f32)>,
    /// Another table was left there while this one was not: if they meet, this one makes room.
    pub gives_way: bool,
}

impl From<Rect> for Place {
    fn from(rect: Rect) -> Self {
        Self {
            corner: rect.min,
            size: Some((rect.width(), rect.height())),
            gives_way: false,
        }
    }
}

impl DiagramScene {
    /// Automatic layout, except for the tables with a place of their own. Two of those can only
    /// be one over the other if they were left like that.
    pub fn build_at(graph: DiagramGraph, places: &[Option<Place>]) -> Updated {
        let mut scene = Self::build(graph);
        if places.iter().all(Option::is_none) {
            let pushed = Vec::new();
            return Updated { scene, pushed };
        }
        let mut before = vec![None; scene.table_rects().len()];
        let mut now = before.clone();
        let sized = places.iter().zip(scene.table_rects()).enumerate();
        for (table, (place, rect)) in sized {
            if let Some(Place { corner, size, .. }) = *place {
                let current = (rect.width(), rect.height());
                let at = |(width, height)| Some(Rect::new(corner.x, corner.y, width, height));
                [before[table], now[table]] = [size.unwrap_or(current), current].map(at);
            }
        }
        let gives_way = |table: usize| {
            let (rect, others) = (before[table], before.iter().enumerate());
            let mut others = others.filter(|&(other, _)| other != table);
            places[table].is_some_and(|p| p.gives_way)
                && others.any(|(_, r)| r.zip(rect).is_some_and(|(a, b)| a.overlaps(&b)))
        };
        let fixed: Vec<bool> = (0..before.len()).map(|t| !gives_way(t)).collect();
        // Nobody left it over the other one, so it does not count as having been there.
        for (place, fixed) in before.iter_mut().zip(&fixed) {
            *place = place.filter(|_| *fixed);
        }
        let pushed = spread(&before, &mut now, &fixed);
        for (table, rect) in now.iter().enumerate() {
            if let Some(rect) = rect {
                scene.move_table(table, rect.min);
            }
        }
        scene.uncover(&now);
        scene.settle_all();
        Updated { scene, pushed }
    }

    /// The database may have grown since those positions were chosen, and the automatic layout
    /// knows nothing about them: whatever ended up under one of those tables goes next to it.
    fn uncover(&mut self, places: &[Option<Rect>]) {
        let is_fixed = |table: usize| places[table].is_some();
        let covered: Vec<usize> = (0..self.table_rects().len())
            .filter(|&table| !is_fixed(table))
            .filter(|&table| {
                let rect = self.table_rects()[table];
                let mut over = self.tables_in(rect).into_iter().filter(|&t| is_fixed(t));
                over.any(|other| self.table_rects()[other].overlaps(&rect))
            })
            .collect();
        let mut room = Room::default();
        for (table, rect) in self.table_rects().iter().enumerate() {
            if !covered.contains(&table) {
                room.take(*rect);
            }
        }
        for table in covered {
            let rect = self.table_rects()[table];
            let free = room.place(rect, Some(Side::Here(rect)));
            self.move_table(table, free.min);
        }
    }

    /// The same diagram with another version of its graph. `previous` says which table of this
    /// scene each new one was, if any: those stay where they are, and the others go to free room
    /// next to what they are related to. If one has grown over another, whichever is not in
    /// `by_hand` makes room, or the one that has not grown if both are. A new table with a `wanted` corner goes as close to it as it fits.
    pub fn updated(
        &self,
        graph: DiagramGraph,
        previous: &[Option<usize>],
        by_hand: &[bool],
        wanted: &[Option<Point>],
    ) -> Updated {
        if previous.iter().all(Option::is_none) {
            return Updated {
                scene: Self::build(graph),
                pushed: Vec::new(),
            };
        }
        let before: Vec<Option<Rect>> = previous
            .iter()
            .map(|old| Some(self.table_rects()[(*old)?]))
            .collect();
        let mut tables: Vec<Option<Rect>> = graph
            .tables
            .iter()
            .zip(&before)
            .map(|(table, old)| {
                let corner = (*old)?.min;
                let (width, height) = metrics::table_size(table);
                Some(Rect::new(corner.x, corner.y, width, height))
            })
            .collect();
        let pushed = spread(&before, &mut tables, by_hand);
        let kept = self.kept_routes(&graph, previous, &tables);

        let mut room = Room::default();
        tables.iter().flatten().for_each(|rect| room.take(*rect));
        for area in kept.iter().flatten().flat_map(|route| pieces(route)) {
            room.block(area);
        }
        let mut new = new_tables(&graph, &tables);
        while !new.is_empty() {
            let before = new.len();
            // The ones related to something in place first, since each may bring others along.
            new.retain(|&(table, rect)| {
                let corner = wanted.get(table).copied().flatten();
                let near = corner
                    .map(|c| Side::Here(rect.translated(c.x - rect.min.x, c.y - rect.min.y)))
                    .or_else(|| neighbour(&graph, table, &tables));
                if near.is_some() {
                    tables[table] = Some(room.place(rect, near));
                }
                near.is_none()
            });
            if new.len() == before {
                let (table, rect) = new.remove(0);
                tables[table] = Some(room.place(rect, None));
            }
        }

        let tables: Vec<Rect> = tables.into_iter().flatten().collect();
        let routes = graph.relations.iter().zip(kept).map(|(relation, kept)| {
            kept.unwrap_or_else(|| match graph.is_valid(relation) {
                true => route::direct(&graph, relation, &tables),
                false => Vec::new(),
            })
        });
        let routes = routes.collect();
        let mut scene = Self::from_layout(graph, Layout { tables, routes });
        scene.settle_all();
        Updated { scene, pushed }
    }

    /// The drawing that will be left once everything that is going away is gone.
    pub fn without_removed(&self) -> Self {
        let (graph, kept) = self.graph().without_removed();
        let previous: Vec<Option<usize>> = kept.into_iter().map(Some).collect();
        let by_hand = vec![true; previous.len()];
        self.updated(graph, &previous, &by_hand, &[]).scene
    }

    /// Lines that are still right: same tables, and both ends at the same column.
    fn kept_routes(
        &self,
        graph: &DiagramGraph,
        previous: &[Option<usize>],
        tables: &[Option<Rect>],
    ) -> Vec<Option<Vec<Point>>> {
        let mut old: HashMap<(usize, usize, &str), usize> = HashMap::new();
        for (i, relation) in self.graph().relations.iter().enumerate() {
            old.insert((relation.source, relation.target, &relation.name), i);
        }
        let keep = |relation: &crate::Relation| {
            let ends = (previous[relation.source]?, previous[relation.target]?);
            let route = self.route(*old.get(&(ends.0, ends.1, relation.name.as_str()))?);
            let (from, to) = route::anchor_offsets(graph, relation);
            let touches = |point: Point, table: usize, offset: f32| {
                tables[table].is_some_and(|rect| {
                    let side = point.x == rect.min.x || point.x == rect.max.x;
                    side && (point.y - rect.min.y - offset).abs() < 0.5
                })
            };
            let attached = touches(*route.first()?, relation.source, from)
                && touches(*route.last()?, relation.target, to);
            attached.then(|| route.to_vec())
        };
        let relations = graph.relations.iter();
        relations
            .map(|r| graph.is_valid(r).then(|| keep(r)).flatten())
            .collect()
    }
}

/// Tables without a place, referenced ones first.
fn new_tables(graph: &DiagramGraph, tables: &[Option<Rect>]) -> Vec<(usize, Rect)> {
    let new: Vec<usize> = (0..tables.len()).filter(|&i| tables[i].is_none()).collect();
    // The automatic layout already goes from the referenced tables to the others.
    let rects = layout(&graph.subset(&new)).tables;
    let mut new: Vec<(usize, Rect)> = new.into_iter().zip(rects).collect();
    new.sort_by(|(_, a), (_, b)| {
        a.min
            .x
            .total_cmp(&b.min.x)
            .then(a.min.y.total_cmp(&b.min.y))
    });
    new
}

#[derive(Clone, Copy)]
enum Side {
    /// Of a table that it references.
    Right(Rect),
    /// Of a table that references it.
    Left(Rect),
    /// As close as possible to where it is.
    Here(Rect),
}

fn neighbour(graph: &DiagramGraph, table: usize, tables: &[Option<Rect>]) -> Option<Side> {
    let related = graph.relations.iter().filter(|r| graph.is_valid(r));
    let mut left = None;
    for relation in related {
        if relation.source == table {
            if let Some(rect) = tables[relation.target] {
                return Some(Side::Right(rect));
            }
        } else if relation.target == table && left.is_none() {
            left = tables[relation.source].map(Side::Left);
        }
    }
    left
}

/// What is taken, to find where a new table fits.
struct Room {
    index: GridIndex,
    taken: Vec<Rect>,
    bounds: Option<Rect>,
    /// Where the next table without neighbours goes.
    row: Option<(f32, f32)>,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            index: GridIndex::new(CELL),
            taken: Vec::new(),
            bounds: None,
            row: None,
        }
    }
}

impl Room {
    fn take(&mut self, table: Rect) {
        self.block(table.expanded(TABLE_GAP * 0.5));
    }

    fn block(&mut self, area: Rect) {
        self.index.insert(self.taken.len() as u32, area);
        self.taken.push(area);
        self.bounds = Some(self.bounds.map_or(area, |b| b.union(&area)));
    }

    fn is_free(&self, table: Rect) -> bool {
        let area = table.expanded(TABLE_GAP * 0.5);
        let near = self.index.query(area);
        !near.iter().any(|&i| self.taken[i as usize].touches(&area))
    }

    fn place(&mut self, table: Rect, near: Option<Side>) -> Rect {
        let rect = self.find(table, near);
        self.take(rect);
        rect
    }

    fn find(&mut self, table: Rect, near: Option<Side>) -> Rect {
        let (width, height) = (table.width(), table.height());
        let at = |x: f32, y: f32| Rect::new(x.round(), y.round(), width, height);
        if let Some(side) = near {
            let (start, top, step) = match side {
                Side::Right(r) => (r.max.x + SIDE_GAP, r.min.y, width + SIDE_GAP),
                Side::Here(r) => (r.min.x, r.min.y, width + SIDE_GAP),
                Side::Left(r) => (r.min.x - SIDE_GAP - width, r.min.y, -width - SIDE_GAP),
            };
            for column in 0..COLUMNS {
                let x = start + step * column as f32;
                for row in 0..ROWS {
                    let drop = (height + TABLE_GAP) * 0.5 * row as f32;
                    let tried = [at(x, top + drop), at(x, top - drop)];
                    if let Some(free) = tried.into_iter().find(|r| self.is_free(*r)) {
                        return free;
                    }
                }
            }
        }
        self.under_everything(width, height)
    }

    /// There is always room there. In rows as wide as the diagram, not in one endless column.
    fn under_everything(&mut self, width: f32, height: f32) -> Rect {
        let bounds = self.bounds.unwrap_or_default();
        let right = bounds.max.x.max(bounds.min.x + MIN_ROW);
        let (mut x, mut y) = self.row.unwrap_or((bounds.min.x, bounds.max.y + TABLE_GAP));
        loop {
            if x > bounds.min.x && x + width > right {
                (x, y) = (bounds.min.x, bounds.max.y + TABLE_GAP);
            }
            let rect = Rect::new(x.round(), y.round(), width, height);
            if self.is_free(rect) {
                self.row = Some((x + width + TABLE_GAP, y));
                return rect;
            }
            x += width + TABLE_GAP;
        }
    }
}
