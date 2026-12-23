//! Compact storage of result rows: columns are packed in immutable blocks that live in memory
//! until the budget runs out, and in a private temporary file from then on.
mod block;
mod builder;
mod column;
mod encoding;
mod pool;
mod store;

pub use builder::RowStoreBuilder;
pub use pool::{RowPool, RowSpace};
pub use store::{PendingRows, RowAccess, RowStore, RowView};

pub(crate) use encoding::decode_items;
