//! Changes to a schema before applying them: the schema as it was read, plus everything done to
//! it since, with undo and redo. Pure data: it knows nothing about databases or `egui`.

mod design;
mod edit;
mod edits;
mod names;
mod patch;
mod problems;
mod removed;
mod status;
mod types;

pub use design::{Applied, Design};
pub use edit::{Edit, EditError};
pub use names::free_name;
pub use status::Status;
pub use types::{canonical_type, common_types};
