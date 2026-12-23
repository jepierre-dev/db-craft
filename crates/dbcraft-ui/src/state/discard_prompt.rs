/// Question before giving up the saved consoles whose key is lost.
pub struct DiscardPrompt {
    /// How many will be lost: exactly what the user agrees to.
    pub consoles: usize,
    pub copy: CopyState,
}

/// The copy of the encrypted consoles that is offered first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyState {
    NotAsked,
    Saving,
    Saved(String),
    Failed(String),
}
