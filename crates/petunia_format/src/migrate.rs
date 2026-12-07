//! Schema version checks and the migration hook framework.
//!
//! Every file carries `schema_version`. On load:
//! * equal to current: parse directly;
//! * older: run the registered [`MigrationStep`]s (each lifts one version) on
//!   the generic `ron::Value`, then parse;
//! * newer: the project opens read-only (a newer editor wrote it); parsing is
//!   attempted best-effort so the user can still look at it.
//!
//! Only version 1 exists, so [`MIGRATIONS`] is empty. Rule 3 of design
//! section 10: a semantic change bumps the version and adds a step here.

use serde::Deserialize;
use serde::de::DeserializeOwned;

pub use petunia_core::doc::SCHEMA_VERSION as CURRENT_SCHEMA_VERSION;

/// Which kind of file a migration step is looking at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileKind {
    Project,
    Skeleton,
    Clip,
    Image,
}

/// Lifts one file from `from` to `from + 1`, editing the generic RON value.
#[derive(Clone, Copy)]
pub struct MigrationStep {
    pub from: u32,
    pub apply: fn(FileKind, &mut ron::Value) -> Result<(), String>,
}

/// Registered migrations, ascending by `from`. Empty while only v1 exists.
pub static MIGRATIONS: &[MigrationStep] = &[];

/// Result of comparing a file's version with the current one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VersionStatus {
    Current,
    Older(u32),
    Newer(u32),
}

pub fn version_status(found: u32, current: u32) -> VersionStatus {
    match found.cmp(&current) {
        std::cmp::Ordering::Equal => VersionStatus::Current,
        std::cmp::Ordering::Less => VersionStatus::Older(found),
        std::cmp::Ordering::Greater => VersionStatus::Newer(found),
    }
}

#[derive(Deserialize)]
struct Probe {
    schema_version: u32,
}

/// Read just `schema_version` from RON text.
pub fn probe_version(text: &str) -> Result<u32, String> {
    ron::de::from_str::<Probe>(text)
        .map(|p| p.schema_version)
        .map_err(|e| e.to_string())
}

/// A parsed file plus what happened on the way.
#[derive(Debug)]
pub struct Versioned<T> {
    pub value: T,
    /// `schema_version` found in the file.
    pub found: u32,
    pub migrated: bool,
    /// The file is from a newer editor; open read-only.
    pub newer: bool,
}

/// Parse `text` as `T`, migrating from older versions using `steps`.
pub fn parse_versioned<T: DeserializeOwned>(
    kind: FileKind,
    text: &str,
    current: u32,
    steps: &[MigrationStep],
) -> Result<Versioned<T>, String> {
    let found = probe_version(text)?;
    match version_status(found, current) {
        VersionStatus::Current => {
            let value = ron::de::from_str(text).map_err(|e| e.to_string())?;
            Ok(Versioned {
                value,
                found,
                migrated: false,
                newer: false,
            })
        }
        VersionStatus::Newer(_) => {
            let value = ron::de::from_str(text).map_err(|e| {
                format!("file is from a newer schema (v{found}) and could not be read: {e}")
            })?;
            Ok(Versioned {
                value,
                found,
                migrated: false,
                newer: true,
            })
        }
        VersionStatus::Older(_) => {
            let mut v: ron::Value = ron::de::from_str(text).map_err(|e| e.to_string())?;
            let mut ver = found;
            while ver < current {
                let step = steps.iter().find(|s| s.from == ver).ok_or_else(|| {
                    format!("no migration from schema v{ver} (current is v{current})")
                })?;
                (step.apply)(kind, &mut v)
                    .map_err(|e| format!("migration v{ver} -> v{}: {e}", ver + 1))?;
                ver += 1;
                set_version(&mut v, ver)?;
            }
            let value = v.into_rust().map_err(|e| format!("after migration: {e}"))?;
            Ok(Versioned {
                value,
                found,
                migrated: true,
                newer: false,
            })
        }
    }
}

fn set_version(v: &mut ron::Value, ver: u32) -> Result<(), String> {
    let ron::Value::Map(map) = v else {
        return Err("top level is not a struct".into());
    };
    let key = ron::Value::String("schema_version".into());
    map.insert(key, ron::Value::Number(ron::Number::from(i64::from(ver))));
    Ok(())
}
