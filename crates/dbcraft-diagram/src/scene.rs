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

    /// Moves a table and redraws only its own lines.
    pub fn move_table(&mut self, table: usize, corner: Point) {
        let old = self.tables[table];
        let new = old.translated(corner.x - old.min.x, corner.y - old.min.y);
        self.table_index.remove(table as u32, old);
        self.table_index.insert(table as u32, new);
        self.tables[table] = new;

        for &i in &self.relations_of[table] {
            for area in pieces(&self.routes[i]) {
                self.route_index.remove(i as u32, area);
            }
            self.routes[i] = route::direct(&self.graph, &self.graph.relations[i], &self.tables);
            for area in pieces(&self.routes[i]) {
                self.route_index.insert(i as u32, area);
            }
        }
        self.update_bounds();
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
