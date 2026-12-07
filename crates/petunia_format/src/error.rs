//! Error types.

use std::fmt;
use std::path::{Path, PathBuf};

use petunia_core::doc::CommandError;

/// Hard failures. Loading a project that merely has damaged *content* never
/// returns this; damage is reported in [`crate::LoadReport`].
#[derive(Debug)]
pub enum FormatError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The project folder does not exist or is not a directory.
    NotAProject(PathBuf),
    /// Saving refused (e.g. the document has an unsupported schema version).
    Refused(String),
    Serialize(String),
}

impl FormatError {
    pub(crate) fn io(path: &Path, source: std::io::Error) -> Self {
        FormatError::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::Io { path, source } => write!(f, "{}: {source}", path.display()),
            FormatError::NotAProject(p) => write!(f, "{} is not a project folder", p.display()),
            FormatError::Refused(m) => write!(f, "refused: {m}"),
            FormatError::Serialize(m) => write!(f, "serialization failed: {m}"),
        }
    }
}

impl std::error::Error for FormatError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FormatError::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Why crash recovery did not produce a document.
#[derive(Debug)]
pub enum RecoveryError {
    /// There is no journal to recover from.
    NoJournal,
    /// The journal header is unreadable.
    BadHeader(String),
    /// The saved files changed since the journal was started; replaying
    /// would build on a different base.
    HashMismatch {
        journal: u64,
        current: u64,
    },
    Format(FormatError),
    /// A record failed to apply.
    Replay {
        seq: u64,
        error: CommandError,
    },
}

impl fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecoveryError::NoJournal => write!(f, "no journal to recover"),
            RecoveryError::BadHeader(m) => write!(f, "journal header unreadable: {m}"),
            RecoveryError::HashMismatch { journal, current } => write!(
                f,
                "journal was written against different project files (journal {journal:016x}, current {current:016x})"
            ),
            RecoveryError::Format(e) => write!(f, "{e}"),
            RecoveryError::Replay { seq, error } => {
                write!(f, "journal record {seq} failed to apply: {error}")
            }
        }
    }
}

impl std::error::Error for RecoveryError {}

impl From<FormatError> for RecoveryError {
    fn from(e: FormatError) -> Self {
        RecoveryError::Format(e)
    }
}
