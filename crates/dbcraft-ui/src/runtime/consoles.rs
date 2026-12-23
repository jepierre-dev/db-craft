use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

use dbcraft_storage::{ConsoleBatch, ConsoleNotice, ConsoleSource, ConsoleStore, RestoredConsoles};
use uuid::Uuid;

/// How long closing the app may wait for the last save.
const EXIT_WAIT: Duration = Duration::from_secs(3);

pub enum ConsoleEvent {
    /// Answer to the start. With an error, nothing will be saved.
    Restored(Result<RestoredConsoles, String>),
    Saved {
        notices: Vec<ConsoleNotice>,
        /// Consoles whose current text is only in memory.
        withheld: Vec<Uuid>,
    },
    SaveFailed(String),
}

/// Thread that reads and writes the consoles, so neither the vault nor the disk can ever stop
/// the UI. It has its own connection to the local database.
pub struct ConsoleSaver {
    tx: Sender<ConsoleBatch>,
    events: Receiver<ConsoleEvent>,
}

impl ConsoleSaver {
    pub fn start(source: ConsoleSource, ctx: egui::Context) -> std::io::Result<Self> {
        let (tx, batches) = channel();
        let (event_tx, events) = channel();
        std::thread::Builder::new()
            .name("dbcraft-consoles".to_string())
            .spawn(move || {
                run(&source, &batches, &|event| {
                    let _ = event_tx.send(event);
                    ctx.request_repaint();
                });
            })?;
        Ok(Self { tx, events })
    }

    pub fn save(&self, batch: ConsoleBatch) {
        let _ = self.tx.send(batch);
    }

    pub fn drain_events(&self) -> Vec<ConsoleEvent> {
        self.events.try_iter().collect()
    }

    /// Waits until everything sent is on disk.
    pub fn finish(self) {
        drop(self.tx);
        let deadline = std::time::Instant::now() + EXIT_WAIT;
        // The channel closes when the thread ends.
        while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
            if self.events.recv_timeout(left).is_err() {
                break;
            }
        }
    }
}

fn run(source: &ConsoleSource, batches: &Receiver<ConsoleBatch>, emit: &dyn Fn(ConsoleEvent)) {
    let opened = ConsoleStore::open(source).and_then(|mut store| {
        let restored = store.restore()?;
        Ok((store, restored))
    });
    let mut store = match opened {
        Ok((store, restored)) => {
            emit(ConsoleEvent::Restored(Ok(restored)));
            store
        }
        Err(err) => {
            emit(ConsoleEvent::Restored(Err(err.to_string())));
            return;
        }
    };
    // Closed consoles whose deletion failed. The changed ones are sent again by the UI.
    let mut closed = Vec::new();
    while let Ok(mut batch) = batches.recv() {
        batch.closed.append(&mut closed);
        match store.save(&batch) {
            Ok(notices) => emit(ConsoleEvent::Saved {
                notices,
                withheld: store.withheld(),
            }),
            Err(err) => {
                closed = batch.closed;
                emit(ConsoleEvent::SaveFailed(err.to_string()));
            }
        }
    }
}
