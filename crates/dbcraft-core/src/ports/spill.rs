use std::io;

/// Creates the temporary files that hold the part of a result that does not fit in memory.
///
/// They contain the user's data, so an adapter must keep them private to the current user and
/// make sure that they disappear even if the program is killed.
pub trait SpillStorage: Send + Sync {
    fn create(&self) -> io::Result<Box<dyn SpillFile>>;
}

/// Append-only temporary file. Dropping it deletes it.
pub trait SpillFile: Send + Sync {
    /// Writes `data` at the end and returns where it starts.
    fn append(&self, data: &[u8]) -> io::Result<u64>;

    /// Fills `buffer` with what was written at `offset`.
    fn read(&self, offset: u64, buffer: &mut [u8]) -> io::Result<()>;
}
