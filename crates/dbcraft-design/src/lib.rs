//! Changes to a schema before applying them: the schema as it was read, plus everything done to
//! it since, with undo and redo. Pure data: it knows nothing about databases or `egui`.

mod design;
mod dragged;
mod edit;
mod edits;
mod losses;
mod names;
mod patch;
mod problems;
mod removed;
mod status;
mod types;

pub use design::{Applied, Design};
pub use edit::{Edit, EditError};
pub use losses::{loss_counts, LossCount, LossUnit};
pub use names::free_name;
pub use status::Status;
pub use types::{canonical_type, common_types};
