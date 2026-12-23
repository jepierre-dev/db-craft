use std::time::Duration;

use dbcraft_schema_diagram::DiagramSource;

/// What comes back when a database is asked for its diagram.
pub enum DiagramRead {
    /// What was already known of it, and since when. The real answer comes later.
    Kept {
        source: DiagramSource,
        age: Duration,
    },
    /// It is still as the diagram knows it.
    Unchanged,
    Changed(DiagramSource),
}
