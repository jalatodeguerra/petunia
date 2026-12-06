//! Undo/redo history, drag transactions, cancel and coalescing.

use super::{Command, CommandError, DirtySet, Document};

/// Undo stack over [`Document::apply`].
#[derive(Debug, Default)]
pub struct CommandHistory {
    // doc agent: fill in.
}

impl CommandHistory {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn execute(&mut self, doc: &mut Document, cmd: Command) -> Result<DirtySet, CommandError> {
        todo!("doc agent {doc:?} {cmd:?}")
    }
    pub fn begin_transaction(&mut self, label: impl Into<String>) {
        let _ = label.into();
        todo!("doc agent")
    }
    pub fn push_to_transaction(&mut self, doc: &mut Document, cmd: Command) -> Result<DirtySet, CommandError> {
        todo!("doc agent {doc:?} {cmd:?}")
    }
    pub fn commit_transaction(&mut self) {
        todo!("doc agent")
    }
    pub fn cancel_transaction(&mut self, doc: &mut Document) -> DirtySet {
        todo!("doc agent {doc:?}")
    }
    pub fn undo(&mut self, doc: &mut Document) -> Option<DirtySet> {
        todo!("doc agent {doc:?}")
    }
    pub fn redo(&mut self, doc: &mut Document) -> Option<DirtySet> {
        todo!("doc agent {doc:?}")
    }
    /// True unless the current position is the save point.
    pub fn is_dirty(&self) -> bool {
        todo!("doc agent")
    }
    pub fn mark_saved(&mut self) {
        todo!("doc agent")
    }
}

/// Facade for scripts and plugins (P3). The `Command` enum is not a stable script API.
pub trait CommandHost {
    fn document(&self) -> &Document;
    fn execute(&mut self, cmd: Command) -> Result<DirtySet, CommandError>;
}
