//! Crash-recovery journal: `.petunia/journal.log` (design section 7).
//!
//! ```text
//! header (32 bytes): magic "PTNJRNL\0" | u32 journal_version | u32 schema_version
//!                    | u64 base_hash | u64 fnv(first 24 bytes)         (little endian)
//! record:            u32 body_len | body | u64 fnv(body_len bytes ++ body)
//! body:              u64 seq | u8 kind (0 Execute, 1 Undo, 2 Redo) | RON payload
//! payload:           (command: <Command>, blobs: ["<hash16>", ...])
//! ```
//!
//! `base_hash` fingerprints the saved project files the journal builds on
//! (see [`crate::project::hash_project_files`]). Tile pixels never go into
//! the log: each `TileData` in a `SetTiles` / `SetImage` / `RestoreTiles` / `RestoreImage` payload is stored
//! once under `.petunia/blobs/<fnv64 hex>`, the command carries an empty
//! placeholder, and `blobs` lists the hashes in traversal order.
//!
//! Records are flushed to the OS on append but not fsynced (a power cut can
//! lose the tail; a torn tail is dropped on read).

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use petunia_core::doc::{Command, CommandError, Document, SCHEMA_VERSION, TileData};
use serde::{Deserialize, Serialize};

use crate::error::{FormatError, RecoveryError};
use crate::hash::fnv1a64;
use crate::project::{LOCAL_DIR, LoadOptions, LoadReport, hash_project_files, load_project_with};

pub const JOURNAL_FILE: &str = "journal.log";
pub const BLOB_DIR: &str = "blobs";
pub const JOURNAL_FORMAT_VERSION: u32 = 1;
const MAGIC: &[u8; 8] = b"PTNJRNL\0";
const HEADER_LEN: usize = 32;
/// Sanity cap on one record body so a corrupt length cannot allocate wildly.
const MAX_BODY: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RecordKind {
    Execute,
    /// The stored command is the inverse that undo applied.
    Undo,
    Redo,
}

impl RecordKind {
    fn to_byte(self) -> u8 {
        match self {
            RecordKind::Execute => 0,
            RecordKind::Undo => 1,
            RecordKind::Redo => 2,
        }
    }
    fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(RecordKind::Execute),
            1 => Some(RecordKind::Undo),
            2 => Some(RecordKind::Redo),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct JournalHeader {
    pub journal_version: u32,
    pub schema_version: u32,
    pub base_hash: u64,
}

impl JournalHeader {
    fn encode(&self) -> [u8; HEADER_LEN] {
        let mut b = [0u8; HEADER_LEN];
        b[..8].copy_from_slice(MAGIC);
        b[8..12].copy_from_slice(&self.journal_version.to_le_bytes());
        b[12..16].copy_from_slice(&self.schema_version.to_le_bytes());
        b[16..24].copy_from_slice(&self.base_hash.to_le_bytes());
        let c = fnv1a64(&b[..24]);
        b[24..].copy_from_slice(&c.to_le_bytes());
        b
    }

    fn decode(b: &[u8]) -> Result<Self, String> {
        if b.len() < HEADER_LEN {
            return Err("journal is shorter than its header".into());
        }
        if &b[..8] != MAGIC {
            return Err("bad magic".into());
        }
        if fnv1a64(&b[..24]).to_le_bytes() != b[24..HEADER_LEN] {
            return Err("header checksum mismatch".into());
        }
        let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().expect("4 bytes"));
        Ok(Self {
            journal_version: u32_at(8),
            schema_version: u32_at(12),
            base_hash: u64::from_le_bytes(b[16..24].try_into().expect("8 bytes")),
        })
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct JournalRecord {
    pub seq: u64,
    pub kind: RecordKind,
    pub command: Command,
}

#[derive(Serialize, Deserialize)]
struct Payload {
    command: Command,
    blobs: Vec<String>,
}

fn journal_path(dir: &Path) -> PathBuf {
    dir.join(LOCAL_DIR).join(JOURNAL_FILE)
}
fn blob_dir(dir: &Path) -> PathBuf {
    dir.join(LOCAL_DIR).join(BLOB_DIR)
}

/// Remove the journal and its blobs (what saving does).
pub(crate) fn discard_journal_files(dir: &Path) -> Result<(), FormatError> {
    let p = journal_path(dir);
    match fs::remove_file(&p) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(FormatError::io(&p, e)),
    }
    let b = blob_dir(dir);
    match fs::remove_dir_all(&b) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(FormatError::io(&b, e)),
    }
}

/// Delete the journal and its blobs (the user chose to discard unsaved changes).
pub fn discard_journal(project_dir: &Path) -> Result<(), FormatError> {
    discard_journal_files(project_dir)
}

/// Visit every `TileData` carried by a command, in a fixed order.
fn visit_tiles(cmd: &mut Command, mut f: &mut dyn FnMut(&mut TileData) -> bool) -> bool {
    match cmd {
        Command::Transaction { ops, .. } => ops.iter_mut().all(|op| visit_tiles(op, f)),
        Command::SetTiles { tiles, .. } | Command::RestoreTiles { tiles, .. } => {
            tiles.iter_mut().filter_map(|(_, d)| d.as_mut()).all(&mut f)
        }
        Command::SetImage {
            payload: Some(img), ..
        }
        | Command::RestoreImage {
            payload: Some(img), ..
        } => img.tiles.values_mut().all(f),
        _ => true,
    }
}

/// Append-only journal writer, bound to one project folder.
#[derive(Debug)]
pub struct Journal {
    dir: PathBuf,
    header: JournalHeader,
    next_seq: u64,
}

impl Journal {
    /// Start a fresh journal on top of the project's current saved files,
    /// replacing any existing journal (recover first if you want it).
    pub fn create(project_dir: &Path) -> Result<Journal, FormatError> {
        let base_hash = hash_project_files(project_dir)?;
        Self::create_with_header(
            project_dir,
            JournalHeader {
                journal_version: JOURNAL_FORMAT_VERSION,
                schema_version: SCHEMA_VERSION,
                base_hash,
            },
        )
    }

    /// Like [`Journal::create`] with an explicit header (used by tests and tools).
    pub fn create_with_header(
        project_dir: &Path,
        header: JournalHeader,
    ) -> Result<Journal, FormatError> {
        let local = project_dir.join(LOCAL_DIR);
        fs::create_dir_all(&local).map_err(|e| FormatError::io(&local, e))?;
        let _ = fs::remove_dir_all(blob_dir(project_dir));
        let path = journal_path(project_dir);
        let mut file = File::create(&path).map_err(|e| FormatError::io(&path, e))?;
        file.write_all(&header.encode())
            .map_err(|e| FormatError::io(&path, e))?;
        file.flush().map_err(|e| FormatError::io(&path, e))?;
        Ok(Journal {
            dir: project_dir.to_path_buf(),
            header,
            next_seq: 1,
        })
    }

    pub fn header(&self) -> JournalHeader {
        self.header
    }

    /// Sequence number the next appended record will get.
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// Truncate after a save: restart on the project's now-current files.
    pub fn reset(&mut self) -> Result<(), FormatError> {
        let fresh = Journal::create(&self.dir)?;
        *self = fresh;
        Ok(())
    }

    /// Append one record and flush it. Returns its sequence number.
    pub fn append(&mut self, kind: RecordKind, command: &Command) -> Result<u64, FormatError> {
        let path = journal_path(&self.dir);
        let mut cmd = command.clone();
        let mut blobs = Vec::new();
        let mut blob_err: Option<FormatError> = None;
        let bdir = blob_dir(&self.dir);
        visit_tiles(&mut cmd, &mut |tile| {
            let bytes = std::mem::take(&mut tile.0);
            let name = format!("{:016x}", fnv1a64(&bytes));
            let p = bdir.join(&name);
            if !p.exists() {
                if let Err(e) = fs::create_dir_all(&bdir).and_then(|()| fs::write(&p, &bytes)) {
                    blob_err = Some(FormatError::io(&p, e));
                    return false;
                }
            }
            blobs.push(name);
            true
        });
        if let Some(e) = blob_err {
            return Err(e);
        }
        let payload = ron::ser::to_string(&Payload {
            command: cmd,
            blobs,
        })
        .map_err(|e| FormatError::Serialize(e.to_string()))?;
        let seq = self.next_seq;
        let mut body = Vec::with_capacity(9 + payload.len());
        body.extend_from_slice(&seq.to_le_bytes());
        body.push(kind.to_byte());
        body.extend_from_slice(payload.as_bytes());
        let len = u32::try_from(body.len())
            .map_err(|_| FormatError::Serialize("journal record too large".into()))?;
        let mut rec = Vec::with_capacity(body.len() + 12);
        rec.extend_from_slice(&len.to_le_bytes());
        rec.extend_from_slice(&body);
        let sum = fnv1a64(&rec);
        rec.extend_from_slice(&sum.to_le_bytes());
        // One write call per record keeps tears confined to the tail.
        let mut f = OpenOptions::new()
            .append(true)
            .open(&path)
            .map_err(|e| FormatError::io(&path, e))?;
        f.write_all(&rec).map_err(|e| FormatError::io(&path, e))?;
        f.flush().map_err(|e| FormatError::io(&path, e))?;
        self.next_seq += 1;
        Ok(seq)
    }
}

/// What [`read_journal`] found.
#[derive(Debug)]
pub struct JournalRead {
    pub header: JournalHeader,
    pub records: Vec<JournalRecord>,
    /// Set when a torn or corrupt tail was dropped.
    pub dropped_tail: Option<String>,
}

fn decode_record(dir: &Path, body: &[u8]) -> Result<JournalRecord, String> {
    if body.len() < 9 {
        return Err("record body too short".into());
    }
    let seq = u64::from_le_bytes(body[..8].try_into().expect("8 bytes"));
    let kind = RecordKind::from_byte(body[8]).ok_or("unknown record kind")?;
    let text = std::str::from_utf8(&body[9..]).map_err(|_| "payload is not UTF-8")?;
    let mut payload: Payload = ron::de::from_str(text).map_err(|e| format!("payload: {e}"))?;
    let mut blobs = payload.blobs.iter();
    let ok = visit_tiles(&mut payload.command, &mut |tile| {
        let Some(name) = blobs.next() else {
            return false;
        };
        match fs::read(blob_dir(dir).join(name)) {
            Ok(bytes) if format!("{:016x}", fnv1a64(&bytes)) == *name => {
                tile.0 = bytes;
                true
            }
            _ => false,
        }
    });
    if !ok || blobs.next().is_some() {
        return Err("tile blob missing, corrupt or unreferenced".into());
    }
    Ok(JournalRecord {
        seq,
        kind,
        command: payload.command,
    })
}

/// Read the journal. `Ok(None)` when there is none. A torn or corrupt tail
/// is dropped (reading stops at the first bad record) and reported in
/// `dropped_tail`. Only an unreadable header is an error.
pub fn read_journal(project_dir: &Path) -> Result<Option<JournalRead>, RecoveryError> {
    let path = journal_path(project_dir);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(FormatError::io(&path, e).into()),
    };
    let header = JournalHeader::decode(&bytes).map_err(RecoveryError::BadHeader)?;
    let mut records = Vec::new();
    let mut dropped_tail = None;
    let mut pos = HEADER_LEN;
    while pos < bytes.len() {
        let rest = &bytes[pos..];
        let fail = |why: &str| {
            format!(
                "dropped {} trailing byte(s) at offset {pos}: {why}",
                rest.len()
            )
        };
        if rest.len() < 4 {
            dropped_tail = Some(fail("torn length prefix"));
            break;
        }
        let len = u32::from_le_bytes(rest[..4].try_into().expect("4 bytes")) as usize;
        if len > MAX_BODY || rest.len() < 4 + len + 8 {
            dropped_tail = Some(fail("torn record"));
            break;
        }
        let stored = u64::from_le_bytes(rest[4 + len..4 + len + 8].try_into().expect("8 bytes"));
        if fnv1a64(&rest[..4 + len]) != stored {
            dropped_tail = Some(fail("checksum mismatch"));
            break;
        }
        match decode_record(project_dir, &rest[4..4 + len]) {
            Ok(r) => records.push(r),
            Err(e) => {
                dropped_tail = Some(fail(&e));
                break;
            }
        }
        pos += 4 + len + 8;
    }
    Ok(Some(JournalRead {
        header,
        records,
        dropped_tail,
    }))
}

/// Result of a successful [`recover`].
#[derive(Debug)]
pub struct Recovered {
    /// Saved files with the journal replayed on top (or just the saved files
    /// when the journal was discarded).
    pub doc: Document,
    pub load_report: LoadReport,
    /// Number of records replayed.
    pub replayed: usize,
    /// Highest sequence number replayed, if any.
    pub last_seq: Option<u64>,
    /// The journal was from another schema or journal-format version and was ignored.
    pub discarded: bool,
    pub warnings: Vec<String>,
}

/// Recover from `.petunia/journal.log`, validating the loaded base.
pub fn recover(project_dir: &Path) -> Result<Recovered, RecoveryError> {
    recover_with(project_dir, LoadOptions::default())
}

/// [`recover`] with explicit load options.
///
/// Loads the saved files, checks the header hash (refusing on mismatch),
/// ignores a journal from another schema/format version with a warning, and
/// replays the records in sequence order through `Document::apply`.
pub fn recover_with(project_dir: &Path, opts: LoadOptions) -> Result<Recovered, RecoveryError> {
    let Some(journal) = read_journal(project_dir)? else {
        return Err(RecoveryError::NoJournal);
    };
    let loaded = load_project_with(project_dir, opts)?;
    let mut warnings = Vec::new();
    if let Some(t) = &journal.dropped_tail {
        warnings.push(format!("journal tail dropped: {t}"));
    }
    let h = journal.header;
    if h.schema_version != SCHEMA_VERSION || h.journal_version != JOURNAL_FORMAT_VERSION {
        warnings.push(format!(
            "journal discarded: written with schema v{} / journal format v{}, this build uses schema v{SCHEMA_VERSION} / journal format v{JOURNAL_FORMAT_VERSION}",
            h.schema_version, h.journal_version
        ));
        return Ok(Recovered {
            doc: loaded.doc,
            load_report: loaded.report,
            replayed: 0,
            last_seq: None,
            discarded: true,
            warnings,
        });
    }
    let current = hash_project_files(project_dir)?;
    if current != h.base_hash {
        return Err(RecoveryError::HashMismatch {
            journal: h.base_hash,
            current,
        });
    }
    let mut records = journal.records;
    records.sort_by_key(|r| r.seq);
    let mut doc = loaded.doc;
    let mut last_seq = None;
    let replayed = records.len();
    for r in records {
        doc.apply(r.command)
            .map_err(|error: CommandError| RecoveryError::Replay { seq: r.seq, error })?;
        last_seq = Some(r.seq);
    }
    Ok(Recovered {
        doc,
        load_report: loaded.report,
        replayed,
        last_seq,
        discarded: false,
        warnings,
    })
}
