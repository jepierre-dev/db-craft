use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use dbcraft_diagram::{DiagramScene, Point};

use super::source::{match_tables, DiagramSource, TableKey};

/// Wakes up the UI from another thread.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// A drawing and, for each of its tables, which one of the database it is.
pub struct Arranged {
    pub scene: DiagramScene,
    pub keys: Vec<TableKey>,
    /// The tables stay where they were, so the camera should too.
    pub in_place: bool,
    /// Tables that cover each other and nobody may move but the user.
    pub covered: Vec<(usize, usize)>,
}

/// What the new drawing starts from.
pub enum Start {
    /// Automatic layout, except for these tables.
    Fresh(Vec<(TableKey, Point)>),
    /// The drawing in view, which only changes where the database did.
    InPlace {
        scene: Box<DiagramScene>,
        keys: Vec<TableKey>,
        /// Tables that stay where they are no matter what.
        by_hand: Vec<TableKey>,
        /// Where to put a new table.
        wanted: Vec<(TableKey, Point)>,
    },
}

/// Arranges some tables on another thread, which wakes up the UI at the end even if it panics.
pub fn spawn(
    source: Arc<DiagramSource>,
    tables: Vec<usize>,
    start: Start,
    wake: Wake,
) -> std::io::Result<Receiver<Arranged>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("dbcraft-diagram".into())
        .spawn(move || {
            let _wake = WakeOnDrop(wake);
            // Moved here so that the channel closes before the UI wakes up.
            let sender = sender;
            let _ = sender.send(arrange(&source, &tables, start));
        })?;
    Ok(receiver)
}

fn arrange(source: &DiagramSource, tables: &[usize], start: Start) -> Arranged {
    let mut graph = source.graph.subset(tables);
    // The same schema in every header says nothing.
    if graph.tables.windows(2).all(|w| w[0].schema == w[1].schema) {
        graph.tables.iter_mut().for_each(|t| t.schema.clear());
    }
    let keys: Vec<TableKey> = tables.iter().map(|&i| source.keys[i].clone()).collect();
    let in_place = matches!(start, Start::InPlace { .. });
    let (scene, covered) = match start {
        Start::Fresh(saved) => {
            let (known, corners): (Vec<_>, Vec<_>) = saved.into_iter().unzip();
            let found = match_tables(&known, &keys);
            let corners: Vec<_> = found.into_iter().map(|i| Some(corners[i?])).collect();
            (DiagramScene::build_at(graph, &corners), Vec::new())
        }
        Start::InPlace {
            scene,
            keys: old,
            by_hand,
            wanted,
        } => {
            let by_hand = match_tables(&by_hand, &keys);
            let by_hand: Vec<bool> = by_hand.iter().map(Option::is_some).collect();
            let (known, corners): (Vec<_>, Vec<_>) = wanted.into_iter().unzip();
            let wanted = match_tables(&known, &keys);
            let wanted: Vec<_> = wanted.into_iter().map(|i| Some(corners[i?])).collect();
            let previous = match_tables(&old, &keys);
            let updated = scene.updated(graph, &previous, &by_hand, &wanted);
            (updated.scene, updated.covered)
        }
    };
    Arranged {
        scene,
        keys,
        in_place,
        covered,
    }
}

/// Wakes up the UI at the end of a thread, even if it panics.
pub struct WakeOnDrop(pub Wake);

impl Drop for WakeOnDrop {
    fn drop(&mut self) {
        (self.0)();
    }
}
