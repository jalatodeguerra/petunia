//! `watch`: hot-reload loop. Whenever a project file or a linked source changes, refresh the
//! linked sources and re-export.
//!
//! Two pure pieces carry the logic and are unit tested without a file system watcher:
//!
//! * [`is_relevant`] decides which event paths matter (not our own output, not editor temp files,
//!   not the per-user `.petunia` folder);
//! * [`ChangeTracker`] debounces a burst of events into one run, and compares a content
//!   fingerprint to the one after the last run, so a save we made ourselves (reimport rewrites
//!   project files) or a touch without changes does not trigger another export.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use clap::Args;
use notify::{Event, EventKind, RecursiveMode, Watcher};
use petunia_core::id::IdGen;
use petunia_format::hash::Fnv64;
use petunia_format::{load_view_state, save_view_state};

use crate::export::{ExportOpts, export_doc};
use crate::project;
use crate::sources::{self, Outcome};
use crate::{CliError, Ctx, EXIT_ERROR, EXIT_INVALID, EXIT_OK, Result};

/// Quiet time after the last event before a run.
pub const DEFAULT_DEBOUNCE_MS: u64 = 300;

#[derive(Args, Debug)]
pub struct WatchArgs {
    /// Project folder.
    pub project: PathBuf,
    /// Output folder (created if missing).
    #[arg(long)]
    pub out: PathBuf,
    #[command(flatten)]
    pub opts: ExportOpts,
    /// Milliseconds of quiet after the last change before re-exporting.
    #[arg(long, default_value_t = DEFAULT_DEBOUNCE_MS)]
    pub debounce: u64,
    /// Run one refresh-and-export cycle and exit (no watching). Exits 1 when the project does not
    /// validate and 2 when the cycle failed.
    #[arg(long)]
    pub once: bool,
    /// Refresh linked sources (which saves the project) even when the editor has it open.
    #[arg(long)]
    pub force: bool,
}

/// What the watcher listens to.
#[derive(Clone, Debug)]
pub struct Scope {
    /// Canonical project folder.
    pub project: PathBuf,
    /// Canonical output folder; changes inside it are our own.
    pub out: PathBuf,
    /// Linked source files outside the project folder.
    pub external: BTreeSet<PathBuf>,
}

fn is_temp_name(name: &str) -> bool {
    name.starts_with('.') && (name.ends_with(".swp") || name.ends_with(".swx"))
        || name.ends_with('~')
        || name.ends_with(".tmp")
        || name.starts_with(".#")
        || name.starts_with("#") && name.ends_with('#')
}

/// Does a change at `path` need a re-export?
pub fn is_relevant(path: &Path, scope: &Scope) -> bool {
    if scope.external.contains(path) {
        return true;
    }
    if path.starts_with(&scope.out) && !scope.out.starts_with(path) {
        return false;
    }
    let Ok(rel) = path.strip_prefix(&scope.project) else {
        return false;
    };
    let mut comps = rel.components();
    match comps.next() {
        None => return false,
        Some(c) if c.as_os_str() == ".petunia" || c.as_os_str() == ".git" => return false,
        Some(_) => {}
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    !is_temp_name(&name)
}

/// Debounce plus change detection. Time is a caller-supplied millisecond counter.
#[derive(Clone, Debug)]
pub struct ChangeTracker {
    delay_ms: u64,
    last_event: Option<u64>,
    done: Option<u64>,
}

impl ChangeTracker {
    pub fn new(delay_ms: u64) -> Self {
        Self {
            delay_ms,
            last_event: None,
            done: None,
        }
    }

    /// Something happened at `now_ms`; later events push the deadline back.
    pub fn event(&mut self, now_ms: u64) {
        self.last_event = Some(self.last_event.map_or(now_ms, |t| t.max(now_ms)));
    }

    /// The fingerprint after the run that just finished (also the first one, at start).
    pub fn mark_done(&mut self, fingerprint: u64) {
        self.done = Some(fingerprint);
        self.last_event = None;
    }

    /// Events are waiting for their quiet time.
    pub fn pending(&self) -> bool {
        self.last_event.is_some()
    }

    /// True when a run is due: events arrived, they went quiet for the delay, and the content
    /// really differs from the last run. `fingerprint` is only computed when the quiet time is
    /// over. A burst that changed nothing is dropped.
    pub fn poll(&mut self, now_ms: u64, fingerprint: impl FnOnce() -> u64) -> bool {
        self.due(now_ms, fingerprint).is_some()
    }

    /// Like [`poll`](Self::poll), but returns the fingerprint a due run starts from.
    pub fn due(&mut self, now_ms: u64, fingerprint: impl FnOnce() -> u64) -> Option<u64> {
        let t = self.last_event?;
        if now_ms < t.saturating_add(self.delay_ms) {
            return None;
        }
        self.last_event = None;
        let fp = fingerprint();
        (Some(fp) != self.done).then_some(fp)
    }

    /// The run failed: forget the recorded fingerprint so the next trigger runs again.
    pub fn mark_failed(&mut self) {
        self.done = None;
        self.last_event = None;
    }
}

/// Hash of every file under `dir` except the per-user and output folders, plus `extra` files.
pub fn fingerprint(dir: &Path, skip: &[&Path], extra: &BTreeSet<PathBuf>) -> u64 {
    fn walk(base: &Path, cur: &Path, skip: &[&Path], h: &mut Fnv64) {
        let Ok(rd) = std::fs::read_dir(cur) else {
            return;
        };
        let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name == ".petunia" || name == ".git" || is_temp_name(&name) {
                continue;
            }
            if skip.iter().any(|s| p.starts_with(s)) {
                continue;
            }
            if p.is_dir() {
                walk(base, &p, skip, h);
            } else if let Ok(bytes) = std::fs::read(&p) {
                let rel = p.strip_prefix(base).unwrap_or(&p);
                h.update(rel.to_string_lossy().as_bytes());
                h.update(&[0]);
                h.update(&(bytes.len() as u64).to_le_bytes());
                h.update(&bytes);
            }
        }
    }
    let mut h = Fnv64::new();
    walk(dir, dir, skip, &mut h);
    for f in extra {
        h.update(f.to_string_lossy().as_bytes());
        h.update(&[1]);
        if let Ok(b) = std::fs::read(f) {
            h.update(&b);
        }
    }
    h.finish()
}

/// How a cycle ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    /// Refreshed and exported.
    Ok,
    /// The project does not validate; nothing was exported.
    Invalid,
    /// Something failed (unreadable or half-written file, failed save or export): worth retrying.
    Error,
}

impl Status {
    /// The exit code `watch --once` reports.
    pub fn exit_code(self) -> u8 {
        match self {
            Status::Ok => EXIT_OK,
            Status::Invalid => EXIT_INVALID,
            Status::Error => EXIT_ERROR,
        }
    }
}

/// What a cycle did.
pub struct CycleResult {
    /// The external sources the project is linked to (to watch them).
    pub external: BTreeSet<PathBuf>,
    pub status: Status,
}

/// State kept across cycles.
#[derive(Default)]
pub struct CycleState {
    journal_warned: bool,
}

/// One refresh-and-export cycle. Problems are reported, never fatal: a half-saved file must not
/// end the watch.
fn cycle(ctx: &mut Ctx, args: &WatchArgs, state: &mut CycleState, first: bool) -> CycleResult {
    let mut external = BTreeSet::new();
    let mut status = Status::Ok;
    let mut loaded = match project::open(&args.project) {
        Ok(l) => l,
        Err(e) => {
            ctx.error(format!("error: {e}"));
            return CycleResult {
                external,
                status: Status::Error,
            };
        }
    };
    let (mut view, _) = load_view_state(&args.project);
    let rels = sources::linked_sources(&loaded.doc, &view);
    // A reimport saves the project, which would discard the editor's crash-recovery journal (and
    // overwrite its work). While one exists, only export what is on disk.
    let blocked = if args.force {
        None
    } else {
        project::unsafe_to_save(&loaded, &args.project)
    };
    if let Some(why) = &blocked
        && !state.journal_warned
    {
        state.journal_warned = true;
        ctx.warn(format!(
            "not refreshing linked sources, exporting the project as it is on disk: {why}"
        ));
    }
    if loaded.report.read_only.is_none() && blocked.is_none() {
        let mut ids = IdGen::from_entropy();
        let mut changed = false;
        for rel in &rels {
            match sources::reload(
                &args.project,
                &mut loaded.doc,
                &mut view,
                &mut ids,
                rel,
                false,
            ) {
                Ok(Outcome::Updated(d)) => {
                    changed = true;
                    ctx.info(format!("reimported {rel}: {d}"));
                }
                Ok(_) => {}
                Err(e) => {
                    status = Status::Error;
                    ctx.error(format!("error: {rel}: {e}"));
                }
            }
        }
        if changed {
            match loaded.save(&args.project) {
                Ok(_) => {
                    let _ = save_view_state(&args.project, &view);
                }
                Err(e) => {
                    status = Status::Error;
                    ctx.error(format!("error: cannot save the project: {e}"));
                }
            }
        } else if first {
            // Remember hashes so later cycles can skip unchanged sources.
            let _ = save_view_state(&args.project, &view);
        }
    }
    for rel in &rels {
        let f = sources::source_file(&args.project, &view, rel);
        if !f.starts_with(&args.project)
            && !f.starts_with(args.project.canonicalize().unwrap_or_default())
        {
            external.insert(f.canonicalize().unwrap_or(f));
        }
    }
    if project::gate(ctx, &loaded, &args.project).is_some() {
        ctx.error("export skipped until the project validates");
        let status = if status == Status::Error {
            Status::Error
        } else {
            Status::Invalid
        };
        return CycleResult { external, status };
    }
    match export_doc(&loaded.doc, &args.project, &args.out, &args.opts) {
        Ok(files) => ctx.info(format!(
            "exported {} file(s) to {}",
            files.len(),
            args.out.display()
        )),
        Err(e) => {
            status = Status::Error;
            ctx.error(format!("error: export failed: {e}"));
        }
    }
    CycleResult { external, status }
}

/// Wait this long before retrying a failed cycle.
const RETRY_MS: u64 = 2000;

/// Bookkeeping after a cycle that started when the content fingerprint was `before`.
///
/// `before` is recorded as done, not a fingerprint taken afterwards: an edit that landed during
/// the cycle (or our own save) then still differs from it, so one more cycle runs; that cycle
/// writes nothing, so it settles. A failed cycle leaves nothing recorded and is retried.
fn settle(tracker: &mut ChangeTracker, before: u64, status: Status, now_ms: u64) {
    match status {
        Status::Ok | Status::Invalid => tracker.mark_done(before),
        Status::Error => {
            tracker.mark_failed();
            tracker.event(now_ms.saturating_add(RETRY_MS));
        }
    }
}

enum Msg {
    Path(PathBuf),
    /// The watcher failed or lost events: assume something changed.
    Rescan,
}

pub fn run(ctx: &mut Ctx, args: &WatchArgs) -> Result<u8> {
    if !args.project.is_dir() {
        return Err(CliError::new(format!(
            "{} is not a project folder",
            args.project.display()
        )));
    }
    if args.opts.format == crate::export::Format::Bin {
        return Err(CliError::new(
            "--format bin is not yet supported; use --format json",
        ));
    }
    project::check_out(&args.project, &args.out)?;
    std::fs::create_dir_all(&args.out)
        .map_err(|e| CliError::new(format!("cannot create {}: {e}", args.out.display())))?;
    let scope_base = Scope {
        project: project::canonical(&args.project)?,
        out: project::canonical(&args.out)?,
        external: BTreeSet::new(),
    };
    let skip = [scope_base.out.as_path()];
    let mut state = CycleState::default();
    if args.once {
        return Ok(cycle(ctx, args, &mut state, true).status.exit_code());
    }
    let print_fp = |scope: &Scope| fingerprint(&scope.project, &skip, &scope.external);
    let before = print_fp(&scope_base);
    let first = cycle(ctx, args, &mut state, true);
    let mut scope = Scope {
        external: first.external,
        ..scope_base.clone()
    };

    let (tx, rx) = channel::<Msg>();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        let ev = match res {
            Ok(ev) => ev,
            Err(_) => {
                let _ = tx.send(Msg::Rescan);
                return;
            }
        };
        if matches!(ev.kind, EventKind::Access(_)) {
            return;
        }
        if ev.need_rescan() {
            let _ = tx.send(Msg::Rescan);
        }
        for p in ev.paths {
            let _ = tx.send(Msg::Path(p));
        }
    })
    .map_err(|e| CliError::new(format!("cannot start the file watcher: {e}")))?;
    watcher
        .watch(&scope.project, RecursiveMode::Recursive)
        .map_err(|e| CliError::new(format!("cannot watch {}: {e}", scope.project.display())))?;
    let mut watched: BTreeSet<PathBuf> = BTreeSet::new();
    let mut watch_externals = |scope: &Scope, w: &mut notify::RecommendedWatcher, ctx: &mut Ctx| {
        for f in &scope.external {
            let Some(parent) = f.parent() else { continue };
            if watched.insert(parent.to_path_buf())
                && let Err(e) = w.watch(parent, RecursiveMode::NonRecursive)
            {
                ctx.warn(format!("cannot watch {}: {e}", parent.display()));
            }
        }
    };
    watch_externals(&scope, &mut watcher, ctx);

    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = Arc::clone(&stop);
        // Fails when a handler is already installed (second run in one process): harmless.
        let _ = ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst));
    }
    let start = Instant::now();
    let now_ms = || start.elapsed().as_millis() as u64;
    let mut tracker = ChangeTracker::new(args.debounce);
    settle(&mut tracker, before, first.status, now_ms());
    ctx.info(format!(
        "watching {} (Ctrl+C to stop)",
        args.project.display()
    ));
    while !stop.load(Ordering::SeqCst) {
        let mut on_msg = |m: Msg, ctx: &mut Ctx, scope: &Scope| match m {
            Msg::Path(p) => {
                if is_relevant(&p, scope) {
                    ctx.detail(format!("changed: {}", p.display()));
                    tracker.event(now_ms());
                }
            }
            Msg::Rescan => {
                ctx.detail("the file watcher lost track of changes; rechecking");
                tracker.event(now_ms());
            }
        };
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(m) => {
                on_msg(m, ctx, &scope);
                while let Ok(m) = rx.try_recv() {
                    on_msg(m, ctx, &scope);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if let Some(before) = tracker.due(now_ms(), || print_fp(&scope)) {
            let res = cycle(ctx, args, &mut state, false);
            scope.external = res.external;
            watch_externals(&scope, &mut watcher, ctx);
            settle(&mut tracker, before, res.status, now_ms());
        }
    }
    ctx.info("stopped");
    Ok(EXIT_OK)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Scope {
        Scope {
            project: "/p".into(),
            out: "/p/build".into(),
            external: ["/art/hero.aseprite".into()].into(),
        }
    }

    #[test]
    fn relevance_filters_output_temp_files_and_user_state() {
        let s = scope();
        assert!(is_relevant(Path::new("/p/skeletons/hero-1.ron"), &s));
        assert!(is_relevant(Path::new("/p/assets/hero.aseprite"), &s));
        assert!(is_relevant(Path::new("/art/hero.aseprite"), &s));
        assert!(!is_relevant(Path::new("/art/other.aseprite"), &s));
        assert!(
            !is_relevant(Path::new("/p/build/hero.json"), &s),
            "our output"
        );
        assert!(!is_relevant(Path::new("/p/.petunia/view.ron"), &s));
        assert!(!is_relevant(Path::new("/p/.git/index"), &s));
        assert!(!is_relevant(Path::new("/p/clips/.a.ron.swp"), &s));
        assert!(!is_relevant(Path::new("/p/clips/a.ron~"), &s));
        assert!(!is_relevant(Path::new("/p/clips/a.ron.tmp"), &s));
        assert!(!is_relevant(Path::new("/elsewhere/x.ron"), &s));
        assert!(!is_relevant(Path::new("/p"), &s), "the folder itself");
    }

    #[test]
    fn a_burst_of_events_runs_once_after_the_quiet_time() {
        let mut t = ChangeTracker::new(300);
        t.mark_done(1);
        t.event(1000);
        t.event(1100);
        t.event(1250);
        assert!(!t.poll(1400, || 2), "150 ms after the last event");
        assert!(!t.poll(1549, || 2));
        assert!(t.poll(1550, || 2));
        assert!(!t.poll(9999, || 2), "consumed");
        assert!(!t.pending());
    }

    #[test]
    fn unchanged_content_does_not_rerun() {
        let mut t = ChangeTracker::new(100);
        t.mark_done(7);
        t.event(0);
        assert!(!t.poll(100, || 7), "touched, not changed");
        t.event(200);
        assert!(t.poll(300, || 8), "changed");
        t.mark_done(8);
        t.event(400);
        assert!(!t.poll(500, || 8), "our own save after the run");
    }

    #[test]
    fn fingerprint_is_only_computed_when_the_quiet_time_is_over() {
        let mut t = ChangeTracker::new(100);
        t.mark_done(1);
        t.event(0);
        assert!(!t.poll(50, || panic!("too early")));
        assert!(!t.poll(10_000, || 1));
        assert!(!t.poll(20_000, || panic!("nothing pending")));
    }

    #[test]
    fn an_edit_during_a_cycle_is_not_marked_done() {
        let mut t = ChangeTracker::new(100);
        t.mark_done(1);
        t.event(0);
        let before = t.due(100, || 2).expect("changed");
        // The cycle runs; meanwhile the content moves on to 3 and an event arrives.
        t.event(150);
        settle(&mut t, before, Status::Ok, 160);
        // `mark_done` clears events, but the next event finds 3 != 2.
        t.event(170);
        assert_eq!(t.due(300, || 3), Some(3), "runs again");
    }

    #[test]
    fn a_failed_cycle_is_retried_even_without_a_new_change() {
        let mut t = ChangeTracker::new(100);
        t.mark_done(1);
        t.event(0);
        let before = t.due(100, || 2).unwrap();
        settle(&mut t, before, Status::Error, 100);
        assert!(t.pending(), "retry scheduled");
        assert_eq!(t.due(100 + 100, || 2), None, "not before the retry delay");
        assert_eq!(
            t.due(100 + RETRY_MS + 100, || 2),
            Some(2),
            "same content, retried"
        );
        // A good run settles it.
        settle(&mut t, 2, Status::Ok, 5000);
        t.event(5000);
        assert_eq!(t.due(6000, || 2), None);
    }

    #[test]
    fn status_maps_to_exit_codes() {
        assert_eq!(Status::Ok.exit_code(), 0);
        assert_eq!(Status::Invalid.exit_code(), 1);
        assert_eq!(Status::Error.exit_code(), 2);
    }

    #[test]
    fn fingerprint_follows_content_and_skips_output() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("build")).unwrap();
        std::fs::create_dir_all(root.join(".petunia")).unwrap();
        std::fs::write(root.join("project.ron"), "a").unwrap();
        let none = BTreeSet::new();
        let out = root.join("build");
        let a = fingerprint(root, &[&out], &none);
        std::fs::write(root.join("build/x.json"), "out").unwrap();
        std::fs::write(root.join(".petunia/view.ron"), "view").unwrap();
        assert_eq!(a, fingerprint(root, &[&out], &none));
        std::fs::write(root.join("project.ron"), "b").unwrap();
        assert_ne!(a, fingerprint(root, &[&out], &none));
    }
}
