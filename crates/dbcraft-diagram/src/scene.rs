use crate::detour::{around, End, MAX_OBSTACLES};
use crate::geometry::{Point, Rect};
use crate::graph::{DiagramGraph, Relation};
use crate::layout::{layout, Layout};
use crate::route;
use crate::spatial::GridIndex;

pub(crate) const CELL: f32 = 400.0;

/// A diagram ready to be drawn: every table and line has its place and can be found by area.
#[derive(Clone, Debug)]
pub struct DiagramScene {
    graph: DiagramGraph,
    tables: Vec<Rect>,
    routes: Vec<Vec<Point>>,
    /// Relations of each table, ascending.
    relations_of: Vec<Vec<usize>>,
    table_index: GridIndex,
    route_index: GridIndex,
    bounds: Rect,
}

impl DiagramScene {
    /// Runs the automatic layout. Keep it out of the UI thread.
    pub fn build(graph: DiagramGraph) -> Self {
        let arranged = layout(&graph);
        Self::from_layout(graph, arranged)
    }

    pub(crate) fn from_layout(graph: DiagramGraph, arranged: Layout) -> Self {
        let Layout { tables, routes } = arranged;
        let mut table_index = GridIndex::new(CELL);
        for (i, rect) in tables.iter().enumerate() {
            table_index.insert(i as u32, *rect);
        }
        let mut route_index = GridIndex::new(CELL);
        for (i, points) in routes.iter().enumerate() {
            for area in pieces(points) {
                route_index.insert(i as u32, area);
            }
        }
        let mut relations_of = vec![Vec::new(); tables.len()];
        for (i, relation) in graph.relations.iter().enumerate() {
            if graph.is_valid(relation) {
                relations_of[relation.source].push(i);
                if relation.source != relation.target {
                    relations_of[relation.target].push(i);
                }
            }
        }

        let mut scene = Self {
            graph,
            tables,
            routes,
            relations_of,
            table_index,
            route_index,
            bounds: Rect::default(),
        };
        scene.update_bounds();
        scene
    }

    pub fn graph(&self) -> &DiagramGraph {
        &self.graph
    }

    /// Area with all the tables and lines.
    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    pub fn table_rects(&self) -> &[Rect] {
        &self.tables
    }

    /// Corners of the line of a relation, from the source column to the target one.
    pub fn route(&self, relation: usize) -> &[Point] {
        &self.routes[relation]
    }

    pub fn relations_of(&self, table: usize) -> impl Iterator<Item = (usize, &Relation)> {
        self.relations_of[table]
            .iter()
            .map(|&i| (i, &self.graph.relations[i]))
    }

    /// Tables in the area. The last one goes on top.
    pub fn tables_in(&self, area: Rect) -> Vec<usize> {
        self.table_index
            .query(area)
            .into_iter()
            .map(|i| i as usize)
            .filter(|&i| self.tables[i].touches(&area))
            .collect()
    }

    pub fn relations_in(&self, area: Rect) -> Vec<usize> {
        self.route_index
            .query(area)
            .into_iter()
            .map(|i| i as usize)
            .filter(|&i| pieces(&self.routes[i]).any(|p| p.touches(&area)))
            .collect()
    }

    pub fn table_at(&self, point: Point) -> Option<usize> {
        let area = Rect::from_corners(point, point);
        self.tables_in(area).pop()
    }

    /// The closest table towards a side, given as `(-1, 0)`, `(1, 0)`, `(0, -1)` or `(0, 1)`.
    pub fn next_table(&self, from: usize, (dx, dy): (f32, f32)) -> Option<usize> {
        let start = self.tables.get(from)?.center();
        let distance = |rect: &Rect| {
            let to = rect.center();
            let (x, y) = (to.x - start.x, to.y - start.y);
            let ahead = x * dx + y * dy;
            // Being to one side matters more than being a bit further away.
            let aside = (x * dy).abs() + (y * dx).abs();
            (ahead > 1.0).then_some(ahead + aside * 2.5)
        };
        let others = self.tables.iter().enumerate();
        let others = others.filter_map(|(i, rect)| Some((i, distance(rect)?)));
        others.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
    }

    /// Moves a table and redraws only its own lines, the simplest way: it is for every frame of
    /// a drag. [`Self::settle`] comes at the end.
    pub fn move_table(&mut self, table: usize, corner: Point) {
        let old = self.tables[table];
        let new = old.translated(corner.x - old.min.x, corner.y - old.min.y);
        self.table_index.remove(table as u32, old);
        self.table_index.insert(table as u32, new);
        self.tables[table] = new;

        for i in self.relations_of[table].clone() {
            let route = route::direct(&self.graph, &self.graph.relations[i], &self.tables);
            self.replace_route(i, route);
        }
        self.update_bounds();
    }

    /// Once a table is where it stays, its lines and the ones that it has covered go around
    /// whatever is in their way.
    pub fn settle(&mut self, table: usize) {
        let mut relations = self.relations_in(self.tables[table]);
        relations.extend(&self.relations_of[table]);
        relations.sort_unstable();
        relations.dedup();
        self.clear_ways(relations.into_iter());
    }

    /// The same for the whole diagram.
    pub(crate) fn settle_all(&mut self) {
        self.clear_ways(0..self.routes.len());
    }

    fn clear_ways(&mut self, relations: impl Iterator<Item = usize>) {
        for i in relations {
            if !self.is_covered(&self.routes[i]) {
                continue;
            }
            if let Some(route) = self.way_around(i) {
                self.replace_route(i, route);
            }
        }
        self.update_bounds();
    }

    /// Whether a line runs over a table, even one of its own.
    fn is_covered(&self, route: &[Point]) -> bool {
        pieces(route).any(|piece| {
            let mut tables = self.tables_in(piece).into_iter();
            tables.any(|t| piece.touches(&self.tables[t].expanded(-1.0)))
        })
    }

    fn way_around(&self, relation: usize) -> Option<Vec<Point>> {
        let ends = &self.graph.relations[relation];
        if ends.source == ends.target {
            return None;
        }
        let (source, target) = (self.tables[ends.source], self.tables[ends.target]);
        let (from, to) = route::anchor_offsets(&self.graph, ends);
        let from = End {
            table: source,
            y: source.min.y + from,
        };
        let to = End {
            table: target,
            y: target.min.y + to,
        };
        // Close first: most of the times there is room, and it is much faster.
        [CELL * 0.5, CELL * 2.0].into_iter().find_map(|margin| {
            let near = self.tables_in(source.union(&target).expanded(margin));
            if near.len() > MAX_OBSTACLES {
                return None;
            }
            let obstacles: Vec<Rect> = near.into_iter().map(|t| self.tables[t]).collect();
            let route = around(from, to, &obstacles, relation)?;
            // It may have gone out of the area looked at.
            (!self.is_covered(&route)).then_some(route)
        })
    }

    fn replace_route(&mut self, relation: usize, route: Vec<Point>) {
        let old = std::mem::replace(&mut self.routes[relation], route);
        for area in pieces(&old) {
            self.route_index.remove(relation as u32, area);
        }
        for area in pieces(&self.routes[relation]) {
            self.route_index.insert(relation as u32, area);
        }
    }

    fn update_bounds(&mut self) {
        let tables = self.tables.iter().copied();
        let routes = self.routes.iter().flat_map(|r| pieces(r));
        self.bounds = tables
            .chain(routes)
            .reduce(|a, b| a.union(&b))
            .unwrap_or_default();
    }
}

/// Rectangles, without area, of each straight stretch.
pub(crate) fn pieces(points: &[Point]) -> impl Iterator<Item = Rect> + '_ {
    points.windows(2).map(|w| Rect::from_corners(w[0], w[1]))
}
