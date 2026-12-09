//! `petunia_format`: deterministic RON project folders, schema migrations,
//! per-user view state and the crash-recovery journal.
//! See design doc sections 7 and 9.
//!
//! * [`project`]: `save_project` / `load_project` for the folder layout.
//! * [`migrate`]: schema version checks and migration hooks.
//! * [`view_state`]: per-user `.petunia/view.ron`.
//! * [`journal`]: `.petunia/journal.log`, blobs and crash recovery.

pub mod error;
pub mod hash;
pub mod image_png;
pub mod journal;
pub mod migrate;
pub mod project;
pub mod ron_io;
pub mod view_state;

pub use error::{FormatError, RecoveryError};
pub use journal::{
    Journal, JournalHeader, JournalRead, JournalRecord, RecordKind, Recovered, discard_journal,
    read_journal, recover, recover_with,
};
pub use project::{
    LoadIssue, LoadIssueKind, LoadOptions, LoadReport, LoadedProject, SaveReport,
    discard_duplicate_file, hash_project_files, load_project, load_project_raw, load_project_with,
    normalize_asset_path, render_images, save_project, slugify,
};
pub use view_state::{
    ExportSettings, ImportOrigin, Selection, SourceLink, ViewState, load_view_state,
    save_view_state,
};
