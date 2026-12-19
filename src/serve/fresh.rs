//! Keeping the index current while the editor is open.
//!
//! Two mechanisms, sized to what changed:
//!
//! * **One file saved** — the file's facts are brought up to date in place,
//!   the same bounded refresh a CLI query does for the file it asks about
//!   (DEC-035). One hash, at most one parse, one transaction.
//! * **A checkout never indexed, or many files changed at once** (a branch
//!   switch, a pull) — a `trekr --index` child process, reported as progress.
//!
//! The child is an ordinary index run with a bounded lifetime, not a daemon:
//! it writes the same store any CLI invocation writes, through SQLite's own
//! locking, and exits when it is done. The server never waits on it — answers
//! come from whatever the store holds, and the tree is rebuilt on the next
//! question once the child's writes move the checkout's surface key (DEC-039).

use super::state::Session;
use crate::log::Log;
use lsp_server::{Message, Notification, Request, RequestId};
use std::collections::{HashSet, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};

/// How often a refresh that met a busy index is tried again.
const RETRY: std::time::Duration = std::time::Duration::from_millis(250);

/// How long the opens and saves that ask git while another file's answer is
/// out may wait for it, together: long enough for a git that answers at once
/// (a few ms on a large checkout), short enough that many files opened
/// behind a slow one cost a request little.
const BESIDE: std::time::Duration = std::time::Duration::from_millis(100);

/// `BESIDE`, or a test's multiple of it: "a git that answers at once" is a
/// race with this wait, which a loaded machine loses with a real git, so a
/// test of what lands within it widens it rather than racing it — scaled,
/// so a build that does not wait still waits for nothing.
fn beside() -> std::time::Duration {
    static WAIT: std::sync::OnceLock<std::time::Duration> = std::sync::OnceLock::new();
    *WAIT.get_or_init(|| {
        std::env::var("TREKR_TEST_BESIDE_TIMES")
            .ok()
            .and_then(|times| times.parse().ok())
            .map_or(BESIDE, |times| BESIDE * times)
    })
}

/// How long after an index outwaited another writer's lock it is run again.
/// The index itself waits for the lock as long as one writer's turn may take
/// (DEC-139), so this only spaces the attempts; it is never a tight loop.
const AGAIN: std::time::Duration = std::time::Duration::from_secs(2);

/// How a refresh ended.
enum Refreshed {
    /// Written, or nothing to write.
    Done,
    /// Another process holds the write lock: try again.
    Busy,
    /// The store was rebuilt for another schema since this server opened it.
    /// Writing would put this build's facts into a store that is not its
    /// format, so it stops until a restart or hot reload replaces it.
    Refused(String),
    /// git has yet to say whether the index walk reads the file: kept, and
    /// asked again.
    Asking,
    /// git could not say whether the index walk reads the file: not
    /// written, and why, for the log.
    Undecided(String),
}

/// Bring one saved file's facts up to date. A file the store does not map
/// is written once `admission` — started here when there is none — says the
/// index walk reads it, waiting up to `wait` for git.
///
/// Unconditional, unlike the CLI's probe-gated refresh: a save is the editor
/// telling us the file changed, so there is nothing to probe for.
fn refresh(
    session: &mut Session,
    path: &Path,
    admission: &mut Option<crate::scan::Admission>,
    wait: std::time::Duration,
) -> Refreshed {
    let Some(located) = session.locate(path) else {
        return Refreshed::Done;
    };
    let root = located.root.to_string_lossy().into_owned();
    if !session.store().has_checkout(&root).unwrap_or(false) {
        return Refreshed::Done;
    }
    // The index walk's rules, not the editor's: an ignored file written here
    // would answer for the checkout until the next index dropped it. Keyed
    // as the walk keys it, which may not be the editor's spelling.
    let relative = if session
        .store()
        .maps(&root, &located.relative)
        .unwrap_or(false)
    {
        located.relative.clone()
    } else {
        let admission = admission
            .get_or_insert_with(|| crate::scan::Admission::start(&located.root, &located.relative));
        match admission.answer(wait) {
            Some(Ok(Some(key))) => key,
            Some(Ok(None)) => return Refreshed::Done,
            Some(Err(why)) => return Refreshed::Undecided(why),
            None => return Refreshed::Asking,
        }
    };
    let Ok(bytes) = crate::scan::read_source(&located.absolute) else {
        return Refreshed::Done;
    };
    let oid = crate::scan::hash_blob(&bytes);
    // Most files are opened unchanged, and `store_mut` drops every stamp.
    if session
        .store()
        .mapped(&root, &relative)
        .ok()
        .flatten()
        .as_ref()
        == Some(&oid)
    {
        return Refreshed::Done;
    }
    let known = session.store().has_blob(&oid).unwrap_or(false);
    match save(session.store_mut(), &root, &relative, &bytes, known) {
        Err(error) if crate::store::is_busy(&error) => Refreshed::Busy,
        Err(error) if crate::store::is_schema_mismatch(&error) => {
            Refreshed::Refused(error.to_string())
        }
        Err(_) | Ok(_) => Refreshed::Done,
    }
}

/// Map `relative` to `bytes`. Parsed only when the store had not got them as
/// `known` said; the common save-after-undo is bytes it already has, which
/// costs one hash. Bytes a collection deleted since `known` was asked are
/// parsed after all, rather than the old version kept (DEC-651).
fn save(
    store: &mut crate::store::Store,
    root: &str,
    relative: &str,
    bytes: &[u8],
    known: bool,
) -> rusqlite::Result<bool> {
    let oid = crate::scan::hash_blob(bytes);
    let parse = || crate::extract::extract_file(relative, bytes);
    if !known {
        return store.refresh_file(root, relative, &oid, Some(&parse()));
    }
    // Without facts, a blob gone from the store leaves the map as it was.
    match store.refresh_file(root, relative, &oid, None)? {
        false if !store.has_blob(&oid)? => store.refresh_file(root, relative, &oid, Some(&parse())),
        written => Ok(written),
    }
}

/// Background `trekr --index` runs, one at a time.
pub(crate) struct Indexer {
    running: Option<Job>,
    queue: VecDeque<PathBuf>,
    /// Roots already indexed (or attempted) this session. A root whose index
    /// fails — a directory that is not a repository — is not retried on every
    /// question about it.
    done: HashSet<PathBuf>,
    /// Whether the client can show `$/progress`.
    progress: bool,
    /// Whether to index at all — a client can turn it off.
    enabled: bool,
    /// Saved files whose refresh met another process writing the index, or
    /// a git yet to say whether the index reads them. An index child scanned
    /// before the save, so its write will not carry the edit either: these
    /// are retried until they land (DEC-066).
    deferred: Vec<Deferred>,
    /// How much of `BESIDE` files asked about while another's answer was out
    /// have waited in vain, since none was.
    beside: std::time::Duration,
    retried: std::time::Instant,
    jobs: u32,
    /// The store was rebuilt for another schema: no more refreshes.
    refused: bool,
    /// Why, until `poll` logs it — once, not per save.
    unlogged: Option<String>,
    /// Files left unwritten because git did not say whether the index reads
    /// them, and why, until `poll` logs them.
    undecided: Vec<(PathBuf, String)>,
    /// Roots whose first index died mid-session and was started again: once
    /// each, so an index that dies every time is not run forever.
    resumed: HashSet<PathBuf>,
    /// Roots whose index outwaited another writer, and when to run it again.
    waiting: Vec<(PathBuf, std::time::Instant)>,
}

/// A refresh to try again, and git's answer on whether the index reads the
/// file, once asked.
struct Deferred {
    path: PathBuf,
    admission: Option<crate::scan::Admission>,
}

/// What background indexing is doing, as of the serve loop's last turn.
#[derive(Default)]
pub(crate) struct View {
    enabled: bool,
    waiting: HashSet<PathBuf>,
    /// Indexed this session, and not to be again unasked. One that succeeded
    /// is in the store, and never asked about here.
    failed: HashSet<PathBuf>,
    /// Running, queued, or to be run again.
    coming: HashSet<PathBuf>,
    /// The checkout a running first index fills.
    first: Option<PathBuf>,
}

impl View {
    /// Whether this session's index of `root` is running or will run.
    pub(crate) fn coming(&self, root: &Path) -> bool {
        self.coming.contains(root)
    }

    /// Whether this session's first index of `root` is still running. It
    /// clears its mark at its last commit and goes on to prepare the tree
    /// (DEC-192); in between, a cold session's answers still came back empty.
    pub(crate) fn first_running(&self, root: &Path) -> bool {
        self.first.as_deref() == Some(root)
    }

    /// Whether this session indexes at all.
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    /// What is under way for `root`, as a hover may say it.
    pub(crate) fn of(&self, root: &Path) -> Background {
        if !self.enabled || self.failed.contains(root) {
            Background::Off
        } else if self.waiting.contains(root) {
            Background::Waiting
        } else {
            Background::Indexing
        }
    }
}

/// What a background index of a checkout is doing, for a hover to say no
/// more than is true.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Background {
    /// Running, queued, or about to be: the request asking found it unindexed.
    Indexing,
    /// Outwaited another trekr writing the store; runs again after `AGAIN`.
    Waiting,
    /// Not coming: background indexing is off, or this session's index of it
    /// failed.
    Off,
}

struct Job {
    root: PathBuf,
    child: Child,
    /// Where the files the editor opens are sent, to be read first (DEC-322).
    hints: Option<ChildStdin>,
    token: String,
    started: std::time::Instant,
    /// Refilling a checkout an upgrade's rebuild of the store dropped.
    after_upgrade: bool,
    /// A first index (DEC-320): nothing whole of the checkout stood when it
    /// started, so a whole one standing at its end is its own.
    first: bool,
}

impl Indexer {
    pub(crate) fn new(progress: bool, enabled: bool) -> Indexer {
        Indexer {
            running: None,
            queue: VecDeque::new(),
            done: HashSet::new(),
            progress,
            enabled,
            deferred: Vec::new(),
            beside: std::time::Duration::ZERO,
            retried: std::time::Instant::now(),
            jobs: 0,
            refused: false,
            unlogged: None,
            undecided: Vec::new(),
            resumed: HashSet::new(),
            waiting: Vec::new(),
        }
    }

    /// Ask for a root to be (re)indexed. `again` forces a run for a root
    /// indexed earlier this session — a bulk change needs it, a first
    /// question does not.
    pub(crate) fn want(&mut self, root: PathBuf, again: bool) {
        if !self.enabled {
            return;
        }
        if again {
            self.done.remove(&root);
            self.waiting.retain(|(waiting, _)| *waiting != root);
        }
        let busy = self.running.as_ref().is_some_and(|job| job.root == root);
        let waiting = self.waiting.iter().any(|(waiting, _)| *waiting == root);
        if busy && !again || waiting || self.done.contains(&root) || self.queue.contains(&root) {
            return;
        }
        self.queue.push_back(root);
    }

    /// What is under way, for the session to say: a hover is answered
    /// where the indexer is out of reach.
    pub(crate) fn view(&self) -> View {
        let queued = |root: &PathBuf| {
            self.queue.contains(root) || self.running.as_ref().is_some_and(|job| job.root == *root)
        };
        View {
            enabled: self.enabled,
            waiting: self.waiting.iter().map(|(root, _)| root.clone()).collect(),
            failed: self
                .done
                .iter()
                .filter(|root| !queued(root))
                .cloned()
                .collect(),
            coming: self
                .queue
                .iter()
                .chain(self.running.as_ref().map(|job| &job.root))
                .chain(self.waiting.iter().map(|(root, _)| root))
                .cloned()
                .collect(),
            first: self
                .running
                .as_ref()
                .filter(|job| job.first)
                .map(|job| job.root.clone()),
        }
    }

    /// An index waits to be run again: the loop has to wake to run it.
    pub(crate) fn waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// A checkout's first index died before it finished: run it again, as the
    /// server does for one found cut short at start (DEC-320), once a session.
    pub(crate) fn resume(&mut self, root: PathBuf) {
        if self.resumed.insert(root.clone()) {
            self.want(root, true);
        }
    }

    /// The editor opened a file: if an index of its checkout is running,
    /// that index reads it next, if it still can (DEC-322). `true` when this
    /// server's own index was told.
    /// `false` when no index of this server's has it to read.
    pub(crate) fn opened(&mut self, path: &Path) -> bool {
        if let Some(job) = &mut self.running
            && path.starts_with(&job.root)
        {
            hint(job, path);
            return true;
        }
        false
    }

    /// The checkout being refilled after an upgrade dropped the store, and
    /// since when.
    pub(crate) fn after_upgrade(&self) -> Option<(PathBuf, std::time::Instant)> {
        self.running
            .as_ref()
            .filter(|job| job.after_upgrade)
            .map(|job| (job.root.clone(), job.started))
    }

    /// Work still in flight: an index running or queued, or a refresh that
    /// has yet to land.
    pub(crate) fn busy(&self) -> bool {
        self.running.is_some() || !self.queue.is_empty() || !self.deferred.is_empty()
    }

    /// Refresh one saved file now, or keep it for [`Indexer::retry`] if the
    /// index is being written or git has yet to place it. Never waits on the
    /// lock, and on git at most `wait`: once per file asked about, and while
    /// another file's answer is still out, only what is left of `BESIDE`
    /// among them all, so files opened together behind a slow git do not
    /// queue one wait each, while one git places at once still lands now.
    pub(crate) fn refresh(
        &mut self,
        session: &mut Session,
        path: &Path,
        wait: std::time::Duration,
    ) {
        if self.refused {
            return;
        }
        let asking = self.asking();
        if !asking {
            self.beside = std::time::Duration::ZERO;
        }
        let (mut admission, wait) = match self.deferred.iter().position(|d| d.path == path) {
            Some(at) => (
                self.deferred.swap_remove(at).admission,
                std::time::Duration::ZERO,
            ),
            None if asking => (None, beside().saturating_sub(self.beside)),
            None => (None, wait),
        };
        let started = std::time::Instant::now();
        let refreshed = refresh(session, path, &mut admission, wait);
        if asking && matches!(refreshed, Refreshed::Asking) {
            self.beside += started.elapsed();
        }
        self.settle(path.to_path_buf(), admission, refreshed);
    }

    /// git has yet to answer for some deferred file.
    fn asking(&self) -> bool {
        self.deferred
            .iter()
            .any(|d| d.admission.as_ref().is_some_and(|a| !a.answered()))
    }

    /// Keep, log or drop a refresh by how it ended.
    fn settle(
        &mut self,
        path: PathBuf,
        admission: Option<crate::scan::Admission>,
        refreshed: Refreshed,
    ) {
        match refreshed {
            Refreshed::Busy | Refreshed::Asking => self.deferred.push(Deferred { path, admission }),
            Refreshed::Refused(why) => self.refuse(why),
            Refreshed::Undecided(why) => self.undecided.push((path, why)),
            Refreshed::Done => {}
        }
    }

    /// The server reopened its store (DEC-300): writing is safe again, and
    /// every root is to be indexed afresh.
    pub(crate) fn reopened(&mut self) {
        self.refused = false;
        self.done.clear();
    }

    fn refuse(&mut self, why: String) {
        self.refused = true;
        self.unlogged = Some(why);
        self.deferred.clear();
    }

    /// Try the deferred refreshes again, at the pace the loop wakes for an
    /// index rather than before every request: each attempt re-reads, hashes
    /// and may parse the file. What lands is the file's latest bytes.
    pub(crate) fn retry(&mut self, session: &mut Session) {
        if self.deferred.is_empty() || self.retried.elapsed() < RETRY {
            return;
        }
        self.retried = std::time::Instant::now();
        for Deferred {
            path,
            mut admission,
        } in std::mem::take(&mut self.deferred)
        {
            if self.refused {
                break;
            }
            let refreshed = refresh(session, &path, &mut admission, std::time::Duration::ZERO);
            self.settle(path, admission, refreshed);
        }
    }

    /// Reap a finished run and start the next. Returns the messages to send —
    /// progress, and nothing else.
    pub(crate) fn poll(&mut self, log: &Log, session: &Session) -> Vec<Message> {
        let mut out = Vec::new();
        if let Some(why) = self.unlogged.take() {
            log.event("refresh_refused", serde_json::json!({ "error": why }));
        }
        for (path, why) in self.undecided.drain(..) {
            log.event(
                "refresh_skipped",
                serde_json::json!({ "path": path.to_string_lossy(), "error": why }),
            );
        }
        if let Some(job) = &mut self.running {
            let outcome = match job.child.try_wait() {
                Ok(None) => return out,
                Ok(Some(status)) => Exit {
                    ok: status.success(),
                    // `trekr --index` exits 2 only when it outwaited the lock:
                    // "no answer yet, ask again" (DEC-400).
                    outwaited: status.code() == Some(2),
                },
                Err(_) => Exit {
                    ok: false,
                    outwaited: false,
                },
            };
            let job = self.running.take().expect("just matched");
            log.event(
                "index",
                serde_json::json!({
                    "root": job.root.to_string_lossy(),
                    "ok": outcome.ok,
                    "outwaited": outcome.outwaited,
                    "ms": super::ms(job.started.elapsed()),
                }),
            );
            log.count(
                "index",
                String::new(),
                if outcome.ok {
                    crate::usage::Outcome::Hit
                } else {
                    crate::usage::Outcome::Error("index".into())
                },
                Some(job.started.elapsed()),
                false,
            );
            let key = job.root.to_string_lossy();
            let store = session.main_store();
            let cut_short = store.warming(&key).ok().flatten().filter(|w| w.interrupted);
            let ending = ending(
                outcome,
                cut_short.as_ref(),
                job.first && store.has_checkout(&key).unwrap_or(false),
                self.resumed.contains(&job.root),
                &crate::core::paths::pretty(&key),
            );
            if self.progress {
                // VS Code shows no `end` message, so the last `report` carries it.
                for kind in ["report", "end"] {
                    out.push(progress(
                        &job.token,
                        serde_json::json!({ "kind": kind, "message": ending.message }),
                    ));
                }
            }
            if ending.warn {
                out.push(Message::Notification(Notification::new(
                    "window/showMessage".into(),
                    serde_json::json!({ "type": 2, "message": format!("trekr: {}", ending.message) }),
                )));
            }
            match ending.then {
                Then::Retry => self
                    .waiting
                    .push((job.root, std::time::Instant::now() + AGAIN)),
                Then::Resume => {
                    self.done.insert(job.root.clone());
                    self.resume(job.root);
                }
                Then::Rest => {
                    self.done.insert(job.root);
                }
            }
        }
        let now = std::time::Instant::now();
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|(_, at)| *at <= now);
        self.waiting = later;
        if self.running.is_none() {
            self.queue.extend(due.into_iter().map(|(root, _)| root));
        } else {
            self.waiting.extend(due);
        }
        while let Some(root) = self.queue.pop_front() {
            // Asked before the child writes its first row: an empty store an
            // upgrade emptied, as the CLI tells it (`not_indexed_reason`).
            let store = session.store();
            let after_upgrade = store.roots().is_ok_and(|roots| roots.is_empty())
                && store.upgraded_from().ok().flatten().is_some();
            let key = root.to_string_lossy();
            let main = session.main_store();
            let first = !main.has_checkout(&key).unwrap_or(false)
                || main.warming(&key).ok().flatten().is_some();
            match spawn(&root) {
                Ok(mut child) => {
                    let hints = child.stdin.take();
                    self.jobs += 1;
                    let token = format!("trekr-index-{}", self.jobs);
                    log.event(
                        "index_start",
                        serde_json::json!({
                            "root": root.to_string_lossy(),
                            "after_upgrade": after_upgrade,
                        }),
                    );
                    if self.progress {
                        out.push(Message::Request(Request::new(
                            RequestId::from(token.clone()),
                            "window/workDoneProgress/create".into(),
                            serde_json::json!({ "token": token }),
                        )));
                        out.push(progress(
                            &token,
                            serde_json::json!({
                                "kind": "begin",
                                "title": "trekr",
                                "message": format!(
                                    "{} {}",
                                    if after_upgrade { "reindexing after an upgrade:" } else { "indexing" },
                                    crate::core::paths::pretty(&root.to_string_lossy())
                                ),
                                "cancellable": false,
                            }),
                        ));
                    }
                    let mut job = Job {
                        root,
                        child,
                        hints,
                        token,
                        started: std::time::Instant::now(),
                        after_upgrade,
                        first,
                    };
                    // What is open now goes first; what opens later follows.
                    for path in session.open_paths() {
                        if path.starts_with(&job.root) {
                            hint(&mut job, path);
                        }
                    }
                    self.running = Some(job);
                    break;
                }
                Err(error) => {
                    log.event(
                        "index",
                        serde_json::json!({ "root": root.to_string_lossy(), "ok": false, "error": error.to_string() }),
                    );
                    log.count(
                        "index",
                        String::new(),
                        crate::usage::Outcome::Error("spawn".into()),
                        None,
                        false,
                    );
                    self.done.insert(root);
                }
            }
        }
        out
    }
}

/// How an index child exited.
#[derive(Clone, Copy)]
struct Exit {
    ok: bool,
    /// It outwaited another writer's lock (exit 2).
    outwaited: bool,
}

/// What follows an index's end.
#[derive(Debug, PartialEq)]
enum Then {
    /// Nothing: it is done, or failed for good this session.
    Rest,
    /// Run it again once, as a first index found cut short is (DEC-320).
    Resume,
    /// Run it again after `AGAIN`, as often as it is outwaited.
    Retry,
}

/// What the editor is told when an index ends, and what follows.
#[derive(Debug, PartialEq)]
struct Ending {
    message: String,
    /// Said where a person sees it, once: the checkout is left partial or
    /// unindexed, and nothing will change that on its own.
    warn: bool,
    then: Then,
}

/// How an index's end reads. `cut_short` is the checkout's mark when the
/// index that left it is gone; `whole` that a first index left the checkout
/// whole — its last commit landed, whatever it died of after.
fn ending(
    exit: Exit,
    cut_short: Option<&crate::store::Warming>,
    whole: bool,
    resumed: bool,
    root: &str,
) -> Ending {
    let ending = |message: String, warn, then| Ending {
        message,
        warn,
        then,
    };
    match cut_short {
        _ if exit.outwaited => ending(
            format!(
                "waiting for another trekr writing the index{} — trying again once it is done",
                cut_short
                    .map(|w| format!(" ({})", w.how_far()))
                    .unwrap_or_default()
            ),
            false,
            Then::Retry,
        ),
        Some(w) if !resumed => ending(
            format!("index cut short ({}) — reading the rest", w.how_far()),
            false,
            Then::Resume,
        ),
        Some(w) => ending(
            format!(
                "index cut short ({}) — answers are partial until: trekr --index {root}",
                w.how_far()
            ),
            true,
            Then::Rest,
        ),
        None if exit.ok || whole => ending("indexed".into(), false, Then::Rest),
        None => ending(
            format!("index failed — see trekr --index {root}"),
            true,
            Then::Rest,
        ),
    }
}

/// `trekr --index ROOT`, from this very binary, silently. It inherits
/// `TREKR_DB`, so it writes the store this server reads, and is marked
/// [`crate::background::BACKGROUND`] so it steps out of the editor's way.
fn spawn(root: &Path) -> std::io::Result<Child> {
    let binary = std::env::current_exe()?;
    Command::new(binary)
        .arg("--index")
        .arg(root)
        .env(crate::background::BACKGROUND, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// Send the index child one path to read first. A child that has moved on or
/// gone just leaves it unread.
fn hint(job: &mut Job, path: &Path) {
    let sent = job
        .hints
        .as_mut()
        .map(|pipe| writeln!(pipe, "{}", path.to_string_lossy()));
    if matches!(sent, Some(Err(_))) {
        job.hints = None;
    }
}

fn progress(token: &str, value: serde_json::Value) -> Message {
    Message::Notification(Notification::new(
        "$/progress".into(),
        serde_json::json!({ "token": token, "value": value }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_whose_bytes_a_collection_deleted_is_parsed_after_all() {
        let mut store = crate::store::Store::open_in_memory().unwrap();
        let (v1, v2) = ("class Widget\nend\n", "class Widget\n  def go; end\nend\n");
        assert!(save(&mut store, "/app", "w.rb", v1.as_bytes(), false).is_ok());
        // `/app` has no checkout yet: index it, then save v2 and back.
        let oid = crate::scan::hash_blob(v1.as_bytes());
        let files = crate::scan::Files::from([("w.rb".to_string(), oid.clone())]);
        store
            .write(
                "/app",
                &files,
                vec![(oid.clone(), crate::extract::extract(v1.as_bytes()))],
                0,
            )
            .unwrap();
        assert!(save(&mut store, "/app", "w.rb", v2.as_bytes(), false).unwrap());
        // v1 was known when asked, and collected before the write.
        store.delete_blob_for_test(&oid);
        assert!(save(&mut store, "/app", "w.rb", v1.as_bytes(), true).unwrap());
        assert_eq!(
            store.file_map("/app").unwrap()["w.rb"],
            oid.0,
            "the save's bytes"
        );
    }

    fn mark(read: u64, of: u64, uncounted: bool) -> crate::store::Warming {
        crate::store::Warming {
            read,
            of,
            interrupted: true,
            pid: 1,
            uncounted,
            start: None,
        }
    }

    #[test]
    fn an_index_end_reads_as_what_the_store_holds() {
        let ok = Exit {
            ok: true,
            outwaited: false,
        };
        let killed = Exit {
            ok: false,
            outwaited: false,
        };
        let outwaited = Exit {
            ok: false,
            outwaited: true,
        };
        let part = mark(4091, 17322, false);
        let begun = mark(0, 3270, true);
        let at = |exit, mark, whole, resumed| ending(exit, mark, whole, resumed, "~/app");
        let read = "4091 of 17322 files read, counting its gems and Ruby's";
        let cases = [
            (
                at(ok, None, true, false),
                "indexed".into(),
                false,
                Then::Rest,
            ),
            // Killed after its last commit: the store is whole, so no alarm.
            (
                at(killed, None, true, true),
                "indexed".into(),
                false,
                Then::Rest,
            ),
            (
                at(killed, None, false, false),
                "index failed — see trekr --index ~/app".into(),
                true,
                Then::Rest,
            ),
            (
                at(outwaited, None, false, false),
                "waiting for another trekr writing the index — trying again once it is done".into(),
                false,
                Then::Retry,
            ),
            // Outwaited is "ask again" however often, resumed or not.
            (
                at(outwaited, Some(&part), false, true),
                format!(
                    "waiting for another trekr writing the index ({read}) — trying again once it is done"
                ),
                false,
                Then::Retry,
            ),
            (
                at(killed, Some(&part), false, false),
                format!("index cut short ({read}) — reading the rest"),
                false,
                Then::Resume,
            ),
            (
                at(killed, Some(&part), false, true),
                format!(
                    "index cut short ({read}) — answers are partial until: trekr --index ~/app"
                ),
                true,
                Then::Rest,
            ),
            // A count of the checkout's own files is not shown beside the tree's.
            (
                at(killed, Some(&begun), false, false),
                "index cut short (files not counted yet) — reading the rest".into(),
                false,
                Then::Resume,
            ),
        ];
        for (got, message, warn, then) in cases {
            assert_eq!(
                got,
                Ending {
                    message,
                    warn,
                    then
                }
            );
        }
    }

    #[test]
    fn a_hover_is_told_only_what_is_under_way() {
        let root = PathBuf::from("/app");
        let mut indexer = Indexer::new(true, true);
        assert_eq!(
            indexer.view().of(&root),
            Background::Indexing,
            "about to be asked for"
        );
        indexer
            .waiting
            .push((root.clone(), std::time::Instant::now() + AGAIN));
        assert_eq!(indexer.view().of(&root), Background::Waiting);
        indexer.want(root.clone(), false);
        assert!(indexer.queue.is_empty(), "a waiting index is not run early");
        indexer.waiting.clear();
        indexer.done.insert(root.clone());
        assert_eq!(
            indexer.view().of(&root),
            Background::Off,
            "failed this session"
        );
        assert_eq!(
            Indexer::new(true, false).view().of(&root),
            Background::Off,
            "turned off"
        );
    }
}
