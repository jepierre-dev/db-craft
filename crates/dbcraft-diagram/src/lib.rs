//! Entity-relationship diagrams without a UI: model, automatic layout, routes, spatial index and
//! exporters. It knows nothing about databases or `egui`, so everything here can run on any
//! thread and be tested on its own.

mod detour;
pub mod export;
mod geometry;
mod graph;
mod layout;
pub mod metrics;
mod route;
pub mod sample;
mod scene;
mod spatial;
mod spread;
mod subset;
mod update;

pub use export::{to_mermaid, to_svg, SvgTheme};
pub use geometry::{Point, Rect};
pub use graph::{Column, DiagramGraph, Mark, Relation, Table};
pub use layout::{layout, Layout};
pub use scene::DiagramScene;
pub use spatial::GridIndex;
pub use update::{Place, Updated};
