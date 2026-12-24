use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

use dbcraft_storage::{ConsoleBatch, ConsoleNotice, ConsoleSource, ConsoleStore, RestoredConsoles};
use uuid::Uuid;

/// How long closing the app may wait for the last save.
pub const EXIT_WAIT: Duration = Duration::from_secs(3);

pub enum ConsoleRequest {
    Save(ConsoleBatch),
    /// Writes the unreadable consoles, still encrypted, to a file.
    CopyUnreadable(PathBuf),
    /// Deletes the unreadable consoles. `expected` is how many the user agreed to lose.
    DiscardUnreadable {
        expected: usize,
    },
}

pub enum ConsoleEvent {
    /// Answer to the start. With an error, nothing will be saved.
    Restored(Result<RestoredConsoles, String>),
    Saved {
        notices: Vec<ConsoleNotice>,
        /// Consoles whose current text is only in memory.
        withheld: Vec<Uuid>,
        /// Consoles that could be given up because their key is lost.
        discardable: usize,
    },
    SaveFailed(String),
    Copied {
        path: PathBuf,
        result: Result<(), String>,
    },
    Discarded {
        result: Result<usize, String>,
        discardable: usize,
    },
}

/// Thread that reads and writes the consoles, so neither the vault nor the disk can ever stop
/// the UI. It has its own connection to the local database.
pub struct ConsoleSaver {
    tx: Sender<ConsoleRequest>,
    events: Receiver<ConsoleEvent>,
}

impl ConsoleSaver {
    pub fn start(source: ConsoleSource, ctx: egui::Context) -> std::io::Result<Self> {
        let (tx, requests) = channel();
        let (event_tx, events) = channel();
        std::thread::Builder::new()
            .name("dbcraft-consoles".to_string())
            .spawn(move || {
                run(&source, &requests, &|event| {
                    let _ = event_tx.send(event);
                    ctx.request_repaint();
                });
            })?;
        Ok(Self { tx, events })
    }

    pub fn send(&self, request: ConsoleRequest) {
        let _ = self.tx.send(request);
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

fn run(source: &ConsoleSource, requests: &Receiver<ConsoleRequest>, emit: &dyn Fn(ConsoleEvent)) {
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
    while let Ok(request) = requests.recv() {
        let mut batch = match request {
            ConsoleRequest::Save(batch) => batch,
            ConsoleRequest::CopyUnreadable(path) => {
                let result = store.copy_unreadable(&path).map_err(|e| e.to_string());
                emit(ConsoleEvent::Copied { path, result });
                continue;
            }
            ConsoleRequest::DiscardUnreadable { expected } => {
                let result = store.discard_unreadable(expected);
                emit(ConsoleEvent::Discarded {
                    result: result.map_err(|e| e.to_string()),
                    discardable: store.discardable(),
                });
                continue;
            }
        };
        batch.closed.append(&mut closed);
        match store.save(&batch) {
            Ok(notices) => emit(ConsoleEvent::Saved {
                notices,
                withheld: store.withheld(),
                discardable: store.discardable(),
            }),
            Err(err) => {
                closed = batch.closed;
                emit(ConsoleEvent::SaveFailed(err.to_string()));
            }
        }
    }
}
