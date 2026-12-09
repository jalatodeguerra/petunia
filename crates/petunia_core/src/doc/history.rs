//! Undo/redo history, drag transactions, cancel and coalescing.
//!
//! ## Journal observation
//!
//! Every mutation applied to the document through the history is also pushed
//! to an internal queue of [`HistoryEvent`]s, in application order. The
//! crash-recovery journal (another crate) drains the queue with
//! [`CommandHistory::take_journal_events`] after each call and appends the
//! events to `.petunia/journal.log`. Replaying the commands of the events, in
//! order, through [`Document::apply`] over the saved base reproduces the live
//! state exactly (IDs are minted at command build time). Events are:
//!
//! - `Execute(cmd)`: a command applied by `execute` or `push_to_transaction`.
//! - `Undo(inverse)`: the inverse applied by `undo`, and by `cancel_transaction`
//!   (one event per reverted op, newest first).
//! - `Redo(forward)`: the original forward command re-applied by `redo`.
//!
//! The queue grows until drained; call [`CommandHistory::set_journal_events`]
//! with `false` to turn recording off.

use super::{Command, CommandError, DirtySet, Document};

/// One applied mutation, for the crash-recovery journal.
#[derive(Clone, PartialEq, Debug)]
pub enum HistoryEvent {
    /// A command that was applied.
    Execute(Command),
    /// The inverse command that was applied by an undo (or a transaction cancel).
    Undo(Command),
    /// The forward command that was re-applied by a redo.
    Redo(Command),
}

impl HistoryEvent {
    /// The command to replay through `Document::apply`.
    pub fn command(&self) -> &Command {
        match self {
            HistoryEvent::Execute(c) | HistoryEvent::Undo(c) | HistoryEvent::Redo(c) => c,
        }
    }
}

#[derive(Clone, Debug)]
struct Entry {
    forward: Command,
    inverse: Command,
}

#[derive(Debug)]
struct OpenTx {
    label: String,
    depth: usize,
    /// (forward, inverse) per op, in application order.
    ops: Vec<Entry>,
    /// Coalescing key of the last op.
    last_key: Option<String>,
}

/// Undo stack over [`Document::apply`].
#[derive(Debug)]
pub struct CommandHistory {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    tx: Option<OpenTx>,
    /// Save point: number of undo entries at the saved state. `None` when unreachable.
    saved: Option<usize>,
    events: Vec<HistoryEvent>,
    record_events: bool,
}

impl Default for CommandHistory {
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            tx: None,
            saved: Some(0),
            events: Vec::new(),
            record_events: true,
        }
    }
}

/// Key under which consecutive set-commands merge inside an open transaction.
fn coalesce_key(cmd: &Command) -> Option<String> {
    use Command as C;
    Some(match cmd {
        C::SetProjectSettings { .. } => "project".into(),
        C::SetSkeletonSettings { skeleton, .. } => format!("sksettings {skeleton}"),
        C::SetBoneRest { skeleton, bone, .. } => format!("rest {skeleton} {bone}"),
        C::SetBoneLength { skeleton, bone, .. } => format!("length {skeleton} {bone}"),
        C::SetInheritMode { skeleton, bone, .. } => format!("inherit {skeleton} {bone}"),
        C::RenameBone { skeleton, bone, .. } => format!("rename {skeleton} {bone}"),
        C::SetBoneEditorColor { skeleton, bone, .. } => format!("bonecolor {skeleton} {bone}"),
        C::SetBoneCollections { skeleton, bone, .. } => format!("collections {skeleton} {bone}"),
        C::RenameSlot { skeleton, slot, .. } => format!("slotname {skeleton} {slot}"),
        C::SetSlotDefaultAttachment { skeleton, slot, .. } => {
            format!("slotdefault {skeleton} {slot}")
        }
        C::SetSlotColor { skeleton, slot, .. } => format!("slotcolor {skeleton} {slot}"),
        C::SetSlotBlendMode { skeleton, slot, .. } => format!("slotblend {skeleton} {slot}"),
        C::MoveLayerNode { skeleton, node, .. } => format!("move {skeleton} {node:?}"),
        C::SetLayerGroup {
            skeleton, group, ..
        } => format!("group {skeleton} {group}"),
        C::SetAttachment {
            skeleton,
            skin,
            slot,
            attachment,
            ..
        } => {
            format!("attachment {skeleton} {skin} {slot} {attachment}")
        }
        C::SetConstraint {
            skeleton,
            constraint,
            ..
        } => format!("constraint {skeleton} {constraint}"),
        C::SetConstraintOrder { skeleton, .. } => format!("order {skeleton}"),
        C::SetClipSettings { clip, .. } => format!("clipsettings {clip}"),
        C::SetKeyframe { clip, target, key } => format!("key {clip} {target:?} {}", key.time().0),
        _ => return None,
    })
}

impl CommandHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Turn journal event recording on (default) or off. Turning it off clears the queue.
    pub fn set_journal_events(&mut self, on: bool) {
        self.record_events = on;
        if !on {
            self.events.clear();
        }
    }

    /// Drain the applied-mutation events recorded since the last call.
    pub fn take_journal_events(&mut self) -> Vec<HistoryEvent> {
        std::mem::take(&mut self.events)
    }

    fn emit(&mut self, e: impl FnOnce() -> HistoryEvent) {
        if self.record_events {
            self.events.push(e());
        }
    }

    /// True while a drag transaction is open.
    pub fn in_transaction(&self) -> bool {
        self.tx.is_some()
    }

    /// Number of undo steps available (an open transaction does not count yet).
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn can_undo(&self) -> bool {
        self.tx.is_none() && !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        self.tx.is_none() && !self.redo.is_empty()
    }

    /// New work discards the redo branch; a save point inside it becomes unreachable.
    fn discard_redo(&mut self) {
        if !self.redo.is_empty() {
            self.redo.clear();
            if self.saved.is_some_and(|p| p > self.undo.len()) {
                self.saved = None;
            }
        }
    }

    /// Apply `cmd` as one undo step. Inside an open transaction it joins the transaction.
    pub fn execute(&mut self, doc: &mut Document, cmd: Command) -> Result<DirtySet, CommandError> {
        if self.tx.is_some() {
            return self.push_to_transaction(doc, cmd);
        }
        let applied = doc.apply(cmd.clone())?;
        self.discard_redo();
        self.emit(|| HistoryEvent::Execute(cmd.clone()));
        self.undo.push(Entry {
            forward: cmd,
            inverse: applied.inverse,
        });
        Ok(applied.dirty)
    }

    /// Open a drag transaction. Calls nest; only the outermost `commit_transaction` commits.
    pub fn begin_transaction(&mut self, label: impl Into<String>) {
        match &mut self.tx {
            Some(tx) => tx.depth += 1,
            None => {
                self.tx = Some(OpenTx {
                    label: label.into(),
                    depth: 1,
                    ops: Vec::new(),
                    last_key: None,
                })
            }
        }
    }

    /// Apply `cmd` live inside the open transaction (opens an unnamed one if none is open).
    /// A consecutive set-command on the same target merges with the previous op: the first
    /// inverse and the last forward value are kept.
    pub fn push_to_transaction(
        &mut self,
        doc: &mut Document,
        cmd: Command,
    ) -> Result<DirtySet, CommandError> {
        if self.tx.is_none() {
            self.begin_transaction("Edit");
        }
        let applied = doc.apply(cmd.clone())?;
        self.emit(|| HistoryEvent::Execute(cmd.clone()));
        let key = coalesce_key(&cmd);
        let tx = self.tx.as_mut().expect("open");
        match (&key, &tx.last_key, tx.ops.last_mut()) {
            (Some(k), Some(last), Some(op)) if k == last => op.forward = cmd,
            _ => tx.ops.push(Entry {
                forward: cmd,
                inverse: applied.inverse,
            }),
        }
        tx.last_key = key;
        Ok(applied.dirty)
    }

    /// Close the transaction and push its ops as one undo step. An empty transaction is dropped.
    pub fn commit_transaction(&mut self) {
        let Some(tx) = &mut self.tx else { return };
        tx.depth -= 1;
        if tx.depth > 0 {
            return;
        }
        let tx = self.tx.take().expect("open");
        if tx.ops.is_empty() {
            return;
        }
        self.discard_redo();
        let forward = Command::Transaction {
            label: tx.label.clone(),
            ops: tx.ops.iter().map(|e| e.forward.clone()).collect(),
        };
        let inverse = Command::Transaction {
            label: tx.label,
            ops: tx.ops.into_iter().rev().map(|e| e.inverse).collect(),
        };
        self.undo.push(Entry { forward, inverse });
    }

    /// How many calls to `commit_transaction` are still needed to close the open transaction
    /// (0 when none is open).
    pub fn transaction_depth(&self) -> u32 {
        self.tx.as_ref().map_or(0, |t| t.depth as u32)
    }

    /// Number of ops recorded in the open transaction so far (0 when none is open).
    pub fn transaction_len(&self) -> usize {
        self.tx.as_ref().map_or(0, |t| t.ops.len())
    }

    /// Remember where the open transaction stands, for [`Self::rollback_transaction_to`]. The
    /// next op never merges with an earlier one, so the mark stays exact.
    pub fn transaction_mark(&mut self) -> usize {
        match &mut self.tx {
            Some(tx) => {
                tx.last_key = None;
                tx.ops.len()
            }
            None => 0,
        }
    }

    /// Revert only the ops pushed after `mark` and keep the transaction open.
    pub fn rollback_transaction_to(
        &mut self,
        doc: &mut Document,
        mark: usize,
    ) -> Result<DirtySet, CommandError> {
        let mut dirty = DirtySet::default();
        let Some(tx) = self.tx.as_mut() else {
            return Ok(dirty);
        };
        tx.last_key = None;
        while tx.ops.len() > mark {
            let op = tx.ops.pop().expect("longer than mark");
            match doc.apply(op.inverse.clone()) {
                Ok(a) => {
                    dirty.merge(a.dirty);
                    if self.record_events {
                        self.events.push(HistoryEvent::Undo(op.inverse));
                    }
                }
                Err(e) => return Err(CommandError::RollbackFailed(format!("rollback: {e}"))),
            }
        }
        Ok(dirty)
    }

    /// Revert the open transaction's ops without touching the undo history.
    ///
    /// Inverses are raw restores, so this cannot fail on a state produced by the
    /// transaction's own ops. If one does fail anyway, reverting stops and
    /// `RollbackFailed` is returned (the document may be partly reverted).
    /// The `Undo` journal event of an op is emitted only after its revert succeeded.
    pub fn cancel_transaction(&mut self, doc: &mut Document) -> Result<DirtySet, CommandError> {
        let mut dirty = DirtySet::default();
        let Some(tx) = self.tx.take() else {
            return Ok(dirty);
        };
        for op in tx.ops.into_iter().rev() {
            match doc.apply(op.inverse.clone()) {
                Ok(a) => {
                    self.emit(|| HistoryEvent::Undo(op.inverse.clone()));
                    dirty.merge(a.dirty);
                }
                Err(e) => return Err(CommandError::RollbackFailed(format!("cancel: {e}"))),
            }
        }
        Ok(dirty)
    }

    /// Undo the last step. `None` if there is nothing to undo or a transaction is open.
    pub fn undo(&mut self, doc: &mut Document) -> Option<DirtySet> {
        if self.tx.is_some() {
            return None;
        }
        let entry = self.undo.pop()?;
        match doc.apply(entry.inverse.clone()) {
            Ok(a) => {
                self.emit(|| HistoryEvent::Undo(entry.inverse.clone()));
                self.redo.push(entry);
                Some(a.dirty)
            }
            Err(_) => {
                self.undo.push(entry);
                None
            }
        }
    }

    /// Re-apply the original forward command of the last undone step.
    pub fn redo(&mut self, doc: &mut Document) -> Option<DirtySet> {
        if self.tx.is_some() {
            return None;
        }
        let entry = self.redo.pop()?;
        match doc.apply(entry.forward.clone()) {
            Ok(a) => {
                self.emit(|| HistoryEvent::Redo(entry.forward.clone()));
                self.undo.push(entry);
                Some(a.dirty)
            }
            Err(_) => {
                self.redo.push(entry);
                None
            }
        }
    }

    /// True unless the current position is the save point.
    pub fn is_dirty(&self) -> bool {
        self.tx.as_ref().is_some_and(|t| !t.ops.is_empty()) || self.saved != Some(self.undo.len())
    }

    /// Forget the save point: the document differs from the files on disk (after recovery).
    pub fn mark_unsaved(&mut self) {
        self.saved = None;
    }

    /// Remember the current position as the saved state.
    pub fn mark_saved(&mut self) {
        // Uncommitted drag ops are part of the saved bytes but not of any stack position.
        self.saved = if self.tx.as_ref().is_some_and(|t| !t.ops.is_empty()) {
            None
        } else {
            Some(self.undo.len())
        };
    }
}

/// Facade for scripts and plugins (P3). The `Command` enum is not a stable script API.
pub trait CommandHost {
    fn document(&self) -> &Document;
    fn execute(&mut self, cmd: Command) -> Result<DirtySet, CommandError>;
}
