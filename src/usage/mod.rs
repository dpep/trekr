//! Which features get used, by whom, how often they come back empty, and how
//! slow — counted, never logged (DEC-063).
//!
//! One row per day × surface × feature × flags × caller × outcome × latency
//! bucket × trekr version × what answered, holding a count. No query text, no paths, no repository names: the
//! table answers "is `--explain` used" and "how often does `--refs` come back
//! empty for agents", and nothing about what anyone was looking at.
//!
//! Its own small database, `trekr.usage.db` beside the store, and not a table
//! in it: the store is a cache that a VERSION bump drops (DEC-009), and this is
//! the one thing trekr keeps that cannot be rebuilt. `$TREKR_USAGE` points it
//! elsewhere, or `off` turns it off.
//!
//! A count must never cost the caller an answer: every failure here is
//! swallowed, and callers record only after their output is written.

pub(crate) mod origin;
pub(crate) mod report;

use rusqlite::{Connection, params};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

/// Daily rows older than this are pruned on write. Long enough to see a
/// feature's adoption across a few releases, short enough that the file stays
/// a few hundred KB whatever the traffic.
pub(crate) const RETENTION_DAYS: u32 = 90;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS usage_daily (
  day     TEXT    NOT NULL,   -- local date, YYYY-MM-DD
  surface TEXT    NOT NULL,   -- cli | lsp
  feature TEXT    NOT NULL,   -- refs, def, definition, completion, reload, …
  flags   TEXT    NOT NULL,   -- canonical comma list of knobs, '' for none
  origin  TEXT    NOT NULL,   -- claude-code, human, piped, an editor, …
  outcome TEXT    NOT NULL,   -- hit | uncertain | empty | not-indexed | cancelled | error:<kind>
  latency TEXT    NOT NULL,   -- a bucket from `bucket`, '' when not timed
  cold    INTEGER NOT NULL,   -- 1 for an LSP session's first request
  version TEXT    NOT NULL,   -- the counting trekr's, `+dev` from a cargo build; '' before it was kept
  count   INTEGER NOT NULL,
  PRIMARY KEY (day, surface, feature, flags, origin, outcome, latency, cold, version)
) WITHOUT ROWID;
-- How much of a usage_daily row's count each answer made: the row's key, then
-- what answered. A table of its own, so the row's shape and key stay what
-- every older trekr upserts against, and it keeps counting (DEC-932).
CREATE TABLE IF NOT EXISTS usage_answered (
  day     TEXT    NOT NULL,
  surface TEXT    NOT NULL,
  feature TEXT    NOT NULL,
  flags   TEXT    NOT NULL,
  origin  TEXT    NOT NULL,
  outcome TEXT    NOT NULL,
  latency TEXT    NOT NULL,
  cold    INTEGER NOT NULL,
  version TEXT    NOT NULL,
  kind    TEXT    NOT NULL,   -- the resolver that answered (`resolved_via`), '' for none
  files   TEXT    NOT NULL,   -- a bucket from `files_bucket` of the answering checkout, '' for none
  count   INTEGER NOT NULL,
  PRIMARY KEY (day, surface, feature, flags, origin, outcome, latency, cold, version, kind, files)
) WITHOUT ROWID;
";

/// A table written before `version` was kept is rebuilt with it, its rows
/// marked ''. A rebuild, not `ALTER TABLE ADD COLUMN`: the column joins the
/// primary key, which SQLite cannot alter in place.
fn migrate(conn: &mut Connection) -> rusqlite::Result<()> {
    let has_version = |conn: &Connection| -> rusqlite::Result<bool> {
        conn.prepare("SELECT 1 FROM pragma_table_info('usage_daily') WHERE name = 'version'")?
            .exists([])
    };
    if has_version(conn)? {
        return Ok(());
    }
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    // Another process may have migrated while this one waited for the lock.
    if has_version(&tx)? {
        return Ok(());
    }
    tx.execute_batch("ALTER TABLE usage_daily RENAME TO usage_daily_unversioned;")?;
    tx.execute_batch(SCHEMA)?;
    tx.execute_batch(
        "INSERT INTO usage_daily
           SELECT day, surface, feature, flags, origin, outcome, latency, cold, '', count
             FROM usage_daily_unversioned;
         DROP TABLE usage_daily_unversioned;",
    )?;
    tx.commit()
}

/// This build's version as a row records it: `+dev` when the binary runs from
/// a cargo `target/` directory, so a dev build's counts never pass for a
/// release's.
fn this_version() -> String {
    let dev = std::env::current_exe()
        .ok()
        .is_some_and(|exe| exe.components().any(|c| c.as_os_str() == "target"));
    format!(
        "{}{}",
        env!("CARGO_PKG_VERSION"),
        if dev { "+dev" } else { "" }
    )
}

/// How an operation ended. `Uncertain` is an answer with competitors or a low
/// confidence — answered, but not with the certainty the product promises.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Outcome {
    Hit,
    Uncertain,
    Empty,
    NotIndexed,
    Cancelled,
    Error(Cow<'static, str>),
}

impl Outcome {
    /// An outcome as a row stores it (`label`); `None` for a label no
    /// trekr writes.
    pub(crate) fn parse(label: &str) -> Option<Outcome> {
        Some(match label {
            "hit" => Outcome::Hit,
            "uncertain" => Outcome::Uncertain,
            "empty" => Outcome::Empty,
            "not-indexed" => Outcome::NotIndexed,
            "cancelled" => Outcome::Cancelled,
            _ => Outcome::Error(label.strip_prefix("error:")?.to_string().into()),
        })
    }

    /// Turned the call away before any work: the command line, or a path
    /// it named, was wrong — the failures that exit 64 or 66. Not a use of
    /// the feature, so `--usage` shows them apart (DEC-931).
    pub(crate) fn rejected(&self) -> bool {
        use crate::failure::Failure;
        matches!(self, Outcome::Error(kind)
            if [Failure::Usage, Failure::NotFound, Failure::NotARepo]
                .iter()
                .any(|f| f.as_str() == kind))
    }

    pub(crate) fn label(&self) -> String {
        match self {
            Outcome::Hit => "hit".into(),
            Outcome::Uncertain => "uncertain".into(),
            Outcome::Empty => "empty".into(),
            Outcome::NotIndexed => "not-indexed".into(),
            Outcome::Cancelled => "cancelled".into(),
            Outcome::Error(kind) => format!("error:{kind}"),
        }
    }
}

/// Below this, a resolved answer counts as `Uncertain`: it is the point where
/// half the evidence disagrees (DEC-063).
pub(crate) const LOW_CONFIDENCE: f64 = 0.5;

/// A coarse latency bucket. Decades, because the question is "interactive or
/// not", and a finer timing of one invocation is noise, not evidence.
pub(crate) fn bucket(elapsed: Duration) -> &'static str {
    match elapsed.as_secs_f64() * 1000.0 {
        ms if ms < 1.0 => "<1ms",
        ms if ms < 10.0 => "<10ms",
        ms if ms < 100.0 => "<100ms",
        ms if ms < 1000.0 => "<1s",
        ms if ms < 10_000.0 => "<10s",
        _ => "10s+",
    }
}

/// The order of the buckets, fastest first.
pub(crate) const BUCKETS: [&str; 6] = ["<1ms", "<10ms", "<100ms", "<1s", "<10s", "10s+"];

/// One counted thing.
pub(crate) struct Tally<'a> {
    pub(crate) surface: &'static str,
    pub(crate) feature: &'a str,
    pub(crate) flags: String,
    pub(crate) origin: &'a str,
    pub(crate) outcome: Outcome,
    pub(crate) latency: Option<Duration>,
    pub(crate) cold: bool,
    pub(crate) answered: Answered,
}

/// What only the answer knows about itself (DEC-932).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Answered {
    /// The resolver that answered: the answer's `resolved_via`, '' for none.
    pub(crate) kind: String,
    /// Files in the checkout whose tree answered, the largest when several
    /// did; `None` when none was built.
    pub(crate) files: Option<u64>,
}

// ----- what the operation itself noticed -----
//
// The dispatcher knows the command and the clock; only the handler knows that
// the cursor was snapped, the answer was ambiguous, or the list was cut. A
// per-thread note carries that back without threading a parameter through
// every handler: both fronts run an operation start to finish on one thread.

#[derive(Default)]
pub(crate) struct Note {
    pub(crate) feature: Option<&'static str>,
    pub(crate) flags: BTreeSet<&'static str>,
    pub(crate) outcome: Option<Outcome>,
    pub(crate) answered: Answered,
}

thread_local! {
    static NOTE: RefCell<Note> = RefCell::new(Note::default());
}

/// A knob or variant worth counting: `bare`, `snapped`, `cut`, `require`.
pub(crate) fn flag(name: &'static str) {
    NOTE.with(|n| n.borrow_mut().flags.insert(name));
}

/// Flags noticed on a thread the operation handed work to — a worker that
/// builds a shared index — which `take` folds into the dispatcher's note.
/// Process-wide, so it holds while each front runs one operation at a time;
/// a build the front runs beside its operations keeps its own (`apart`).
/// `begin` leaves it, so a build made ahead of an operation — the language
/// server's warm-up — counts with the operation that uses it.
static HANDED_BACK: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());

thread_local! {
    /// What a build run through `apart` on this thread noticed.
    static APART: RefCell<Option<BTreeSet<&'static str>>> = const { RefCell::new(None) };
}

/// `flag`, from whichever thread notices it: what a build paid for.
pub(crate) fn flag_from_any_thread(name: &'static str) {
    let kept_apart = APART.with(|apart| apart.borrow_mut().as_mut().map(|set| set.insert(name)));
    if kept_apart.is_some() {
        return;
    }
    // A unit-test process runs many operations at once.
    if cfg!(test) {
        return flag(name);
    }
    let mut flags = HANDED_BACK.lock().unwrap_or_else(|e| e.into_inner());
    flags.insert(name);
}

/// What a build run beside the front's operations paid for, held until its
/// result is put to use.
#[must_use = "hand it over where the build's result is used"]
#[derive(Debug, Default)]
pub(crate) struct Apart(BTreeSet<&'static str>);

impl Apart {
    /// Count it with the operation that uses the build, or failing that the
    /// next one taken.
    pub(crate) fn hand_over(self) {
        self.0.into_iter().for_each(flag_from_any_thread);
    }
}

/// Run `build` on this thread beside whatever operation runs meanwhile: what
/// it pays for is returned, not counted with that operation.
pub(crate) fn apart<T>(build: impl FnOnce() -> T) -> (T, Apart) {
    APART.with(|apart| *apart.borrow_mut() = Some(BTreeSet::new()));
    let built = build();
    let flags = APART.with(|apart| apart.borrow_mut().take().unwrap_or_default());
    (built, Apart(flags))
}

/// The outcome, when the exit code alone would say less.
pub(crate) fn outcome(outcome: Outcome) {
    NOTE.with(|n| n.borrow_mut().outcome = Some(outcome));
}

/// Every `resolved_via` trekr answers with: paths through the engine.
const KINDS: &[&str] = &[
    "ancestor",
    "chain",
    "chain:name",
    "const",
    "controller",
    "definition",
    "delegate",
    "delegate_missing_to",
    "described_class",
    "example_group",
    "finder",
    "flow",
    "implicit_subject",
    "includer",
    "let",
    "lexical",
    "literal",
    "local:new",
    "local:rescue",
    "main",
    "object",
    "on_load",
    "path",
    "predicate_matcher",
    "rabl",
    "rabl:object",
    "rbi_dsl",
    "receiver_name",
    "relation",
    "render",
    "require",
    "root",
    "route",
    "scope",
    "self",
    "sidecar",
    "sig",
    "sig:param",
    "sig:step",
    "super",
    "symbol",
    "view",
];

/// The resolver that answered. Stored only as a known `resolved_via`, and
/// anything else as `other`, so the column can never hold code (DEC-063).
pub(crate) fn kind(resolved_via: &str) {
    let known = KINDS.iter().find(|k| **k == resolved_via).copied();
    NOTE.with(|n| n.borrow_mut().answered.kind = known.unwrap_or("other").to_string());
}

/// The size of a checkout whose tree the operation used.
pub(crate) fn checkout_files(count: u64) {
    NOTE.with(|n| {
        let files = &mut n.borrow_mut().answered.files;
        *files = Some(files.map_or(count, |seen| seen.max(count)));
    });
}

/// A checkout's file count as a decade: small repo or monolith, and never
/// which one.
pub(crate) fn files_bucket(count: u64) -> &'static str {
    match count {
        0..100 => "<100",
        100..1_000 => "<1k",
        1_000..10_000 => "<10k",
        10_000..100_000 => "<100k",
        _ => "100k+",
    }
}

/// The order of the file buckets, smallest first.
pub(crate) const FILES_BUCKETS: [&str; 5] = ["<100", "<1k", "<10k", "<100k", "100k+"];

/// Which feature answered, when the dispatcher could not tell in advance.
pub(crate) fn feature(name: &'static str) {
    NOTE.with(|n| n.borrow_mut().feature = Some(name));
}

/// An operation starts: what an earlier one noted on this thread and nobody
/// took is not its own. What a build paid for ahead of it is.
pub(crate) fn begin() {
    NOTE.with(|n| *n.borrow_mut() = Note::default());
}

/// Take and clear the note, so the next operation starts from nothing.
pub(crate) fn take() -> Note {
    let mut note = NOTE.with(|n| std::mem::take(&mut *n.borrow_mut()));
    let mut handed = HANDED_BACK.lock().unwrap_or_else(|e| e.into_inner());
    note.flags.append(&mut handed);
    note
}

/// Flags as a canonical string: sorted, comma-joined, so one call shape is one
/// row however it was spelled.
pub(crate) fn join(flags: &BTreeSet<&'static str>) -> String {
    flags.iter().copied().collect::<Vec<_>>().join(",")
}

// ----- storage -----

/// `$TREKR_USAGE`: a path, or `off`. Default is `<db>.usage.db` beside the
/// store, so an isolated `$TREKR_DB` gets isolated counts too.
pub(crate) fn path() -> Option<PathBuf> {
    match std::env::var("TREKR_USAGE").as_deref() {
        Ok("off") => None,
        Ok(path) => Some(PathBuf::from(path)),
        Err(_) => Some(
            crate::store::default_path()
                .ok()?
                .with_extension("usage.db"),
        ),
    }
}

/// A counter that is never an error. `None` inside when counting is off or
/// the file could not be opened.
pub(crate) struct Recorder {
    conn: Option<Mutex<Connection>>,
    version: String,
}

impl Recorder {
    pub(crate) fn open() -> Recorder {
        Recorder {
            conn: path().and_then(|p| open(&p).ok()).map(Mutex::new),
            version: this_version(),
        }
    }

    #[cfg(test)]
    pub(crate) fn off() -> Recorder {
        Recorder {
            conn: None,
            version: String::new(),
        }
    }

    pub(crate) fn record(&self, tally: &Tally) {
        let Some(conn) = &self.conn else { return };
        if let Ok(mut conn) = conn.lock() {
            let _ = write(&mut conn, tally, &self.version);
        }
    }
}

fn open(path: &std::path::Path) -> rusqlite::Result<Connection> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut conn = Connection::open(path)?;
    // A short wait: two processes counting at once is normal, and losing one
    // count beats making a caller wait on another's write.
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=200;",
    )?;
    conn.execute_batch(SCHEMA)?;
    migrate(&mut conn)?;
    Ok(conn)
}

fn write(conn: &mut Connection, tally: &Tally, version: &str) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    let latency = tally.latency.map(bucket).unwrap_or("");
    let key = params![
        tally.surface,
        tally.feature,
        tally.flags,
        tally.origin,
        tally.outcome.label(),
        latency,
        tally.cold,
        version,
    ];
    // Local date, as rq's `usage_daily`: an evening's work filed under
    // tomorrow makes a per-day report quietly wrong.
    tx.execute(
        "INSERT INTO usage_daily (day, surface, feature, flags, origin, outcome, latency, cold, version, count)
         VALUES (date('now', 'localtime'), ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1)
         ON CONFLICT(day, surface, feature, flags, origin, outcome, latency, cold, version)
         DO UPDATE SET count = count + 1",
        key,
    )?;
    let files = tally.answered.files.map(files_bucket).unwrap_or("");
    if !tally.answered.kind.is_empty() || !files.is_empty() {
        tx.execute(
            "INSERT INTO usage_answered (day, surface, feature, flags, origin, outcome, latency, cold, version, kind, files, count)
             VALUES (date('now', 'localtime'), ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1)
             ON CONFLICT(day, surface, feature, flags, origin, outcome, latency, cold, version, kind, files)
             DO UPDATE SET count = count + 1",
            params![
                tally.surface,
                tally.feature,
                tally.flags,
                tally.origin,
                tally.outcome.label(),
                latency,
                tally.cold,
                version,
                tally.answered.kind,
                files,
            ],
        )?;
    }
    for table in ["usage_daily", "usage_answered"] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE day < date('now', 'localtime', ?1)"),
            params![format!("-{RETENTION_DAYS} days")],
        )?;
    }
    tx.commit()
}

/// One stored row, as `--usage --json` emits it.
#[derive(serde::Serialize, Clone)]
pub(crate) struct Row {
    pub(crate) day: String,
    pub(crate) surface: String,
    pub(crate) feature: String,
    pub(crate) flags: String,
    pub(crate) origin: String,
    pub(crate) outcome: String,
    /// The outcome is a rejection (`rejected`); derived, not stored.
    pub(crate) rejected: bool,
    pub(crate) latency: String,
    pub(crate) cold: bool,
    /// The trekr that counted it; '' for a row from before versions were kept.
    pub(crate) version: String,
    /// The resolver that answered; '' for none, or a row from before it was kept.
    pub(crate) kind: String,
    /// The answering checkout's size, a bucket; '' for none, or an older row.
    pub(crate) files: String,
    pub(crate) count: i64,
}

/// Rows from the last `days` days (all retained when `None`), newest first.
/// A file that does not exist yet is no rows, not an error.
///
/// Read as the file is, never migrated: a read that rebuilt the table would
/// change it under whatever older trekr still counts into it. A
/// `usage_daily` row is split by `usage_answered` into what answered it,
/// and the rest of its count, from a trekr that did not say, is `''`.
pub(crate) fn read(path: &std::path::Path, days: Option<u32>) -> rusqlite::Result<Vec<Row>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let conn = Connection::open(path)?;
    conn.execute_batch("PRAGMA busy_timeout=200;")?;
    let columns = |table: &str| -> rusqlite::Result<BTreeSet<String>> {
        conn.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?
            .query_map([], |r| r.get(0))?
            .collect()
    };
    let daily = columns("usage_daily")?;
    if daily.is_empty() {
        return Ok(Vec::new());
    }
    let version = if daily.contains("version") {
        "version"
    } else {
        "''"
    };
    let since = format!("-{} days", days.unwrap_or(RETENTION_DAYS).saturating_sub(1));
    let key = "day, surface, feature, flags, origin, outcome, latency, cold";
    let mut answered: std::collections::HashMap<[String; 9], Vec<(String, String, i64)>> =
        std::collections::HashMap::new();
    if !columns("usage_answered")?.is_empty() {
        let mut stmt = conn.prepare(&format!(
            "SELECT {key}, version, kind, files, count FROM usage_answered
              WHERE day >= date('now', 'localtime', ?1)"
        ))?;
        let rows = stmt.query_map(params![since], |r| {
            let cold: bool = r.get(7)?;
            Ok((
                [
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    cold.to_string(),
                    r.get(8)?,
                ],
                (r.get(9)?, r.get(10)?, r.get(11)?),
            ))
        })?;
        for row in rows {
            let (key, split) = row?;
            answered.entry(key).or_default().push(split);
        }
    }
    let mut stmt = conn.prepare(&format!(
        "SELECT {key}, {version}, count FROM usage_daily WHERE day >= date('now', 'localtime', ?1)"
    ))?;
    let daily = stmt.query_map(params![since], |r| {
        let outcome: String = r.get(5)?;
        Ok(Row {
            day: r.get(0)?,
            surface: r.get(1)?,
            feature: r.get(2)?,
            flags: r.get(3)?,
            origin: r.get(4)?,
            rejected: Outcome::parse(&outcome).is_some_and(|o| o.rejected()),
            outcome,
            latency: r.get(6)?,
            cold: r.get(7)?,
            version: r.get(8)?,
            kind: String::new(),
            files: String::new(),
            count: r.get(9)?,
        })
    })?;
    let mut rows = Vec::new();
    for row in daily {
        let row = row?;
        let key = [
            row.day.clone(),
            row.surface.clone(),
            row.feature.clone(),
            row.flags.clone(),
            row.origin.clone(),
            row.outcome.clone(),
            row.latency.clone(),
            row.cold.to_string(),
            row.version.clone(),
        ];
        let mut left = row.count;
        for (kind, files, count) in answered.remove(&key).unwrap_or_default() {
            // Never more than the row holds: an older trekr's prune may have
            // taken the row and left its split.
            let count = count.min(left);
            if count > 0 {
                left -= count;
                rows.push(Row {
                    kind,
                    files,
                    count,
                    ..row.clone()
                });
            }
        }
        if left > 0 {
            rows.push(Row { count: left, ..row });
        }
    }
    rows.sort_by(|a, b| {
        (b.day.as_str(), a.surface.as_str(), b.count)
            .cmp(&(a.day.as_str(), b.surface.as_str(), a.count))
            .then_with(|| {
                (
                    &a.feature, &a.flags, &a.origin, &a.outcome, &a.latency, a.cold,
                )
                    .cmp(&(
                        &b.feature, &b.flags, &b.origin, &b.outcome, &b.latency, b.cold,
                    ))
            })
            .then_with(|| (&a.version, &a.kind, &a.files).cmp(&(&b.version, &b.kind, &b.files)))
    });
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tally(feature: &str, outcome: Outcome) -> Tally<'_> {
        Tally {
            surface: "cli",
            feature,
            flags: String::new(),
            origin: "human",
            outcome,
            latency: Some(Duration::from_millis(40)),
            cold: false,
            answered: Answered::default(),
        }
    }

    #[test]
    fn a_repeated_call_is_one_row_with_a_count() {
        let dir = std::env::temp_dir().join(format!("trekr-usage-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("u.db");
        let mut conn = open(&path).unwrap();
        write(&mut conn, &tally("refs", Outcome::Hit), "1.0.0").unwrap();
        write(&mut conn, &tally("refs", Outcome::Hit), "1.0.0").unwrap();
        write(&mut conn, &tally("refs", Outcome::Empty), "1.0.0").unwrap();
        let rows = read(&path, None).unwrap();
        assert_eq!(rows.len(), 2, "one row per distinct outcome");
        assert_eq!(rows[0].count, 2, "most counted first within a day");
        assert_eq!(rows[0].latency, "<100ms");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prunes_rows_past_retention_on_write() {
        let dir = std::env::temp_dir().join(format!("trekr-usage-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("u.db");
        let mut conn = open(&path).unwrap();
        conn.execute(
            "INSERT INTO usage_daily VALUES (date('now', 'localtime', '-200 days'), 'cli', 'def', '', 'human', 'hit', '', 0, '', 5)",
            [],
        )
        .unwrap();
        write(&mut conn, &tally("def", Outcome::Hit), "1.0.0").unwrap();
        let total: i64 = conn
            .query_row("SELECT SUM(count) FROM usage_daily", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 1, "the 200-day-old row is gone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_version_counts_apart() {
        let dir = std::env::temp_dir().join(format!("trekr-usage-ver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("u.db");
        let mut conn = open(&path).unwrap();
        write(&mut conn, &tally("refs", Outcome::Hit), "1.0.0").unwrap();
        write(&mut conn, &tally("refs", Outcome::Hit), "1.1.0").unwrap();
        let mut versions: Vec<String> = read(&path, None)
            .unwrap()
            .into_iter()
            .map(|r| r.version)
            .collect();
        versions.sort();
        assert_eq!(versions, ["1.0.0", "1.1.0"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_table_from_before_versions_keeps_its_rows_unversioned() {
        let dir = std::env::temp_dir().join(format!("trekr-usage-mig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("u.db");
        // The schema as 0.10.2 wrote it.
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE usage_daily (
                   day TEXT NOT NULL, surface TEXT NOT NULL, feature TEXT NOT NULL,
                   flags TEXT NOT NULL, origin TEXT NOT NULL, outcome TEXT NOT NULL,
                   latency TEXT NOT NULL, cold INTEGER NOT NULL, count INTEGER NOT NULL,
                   PRIMARY KEY (day, surface, feature, flags, origin, outcome, latency, cold)
                 ) WITHOUT ROWID;
                 INSERT INTO usage_daily VALUES
                   (date('now', 'localtime'), 'cli', 'refs', '', 'human', 'hit', '<100ms', 0, 3);",
            )
            .unwrap();
        let rows = read(&path, None).unwrap();
        assert_eq!(
            (
                rows.len(),
                rows[0].version.as_str(),
                rows[0].kind.as_str(),
                rows[0].count
            ),
            (1, "", "", 3)
        );
        let columns = |path: &std::path::Path| -> Vec<String> {
            Connection::open(path)
                .unwrap()
                .prepare("SELECT name FROM pragma_table_info('usage_daily')")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        assert!(
            !columns(&path).contains(&"version".to_string()),
            "a read changes nothing"
        );
        let mut conn = open(&path).unwrap();
        write(&mut conn, &tally("refs", Outcome::Hit), "1.0.0").unwrap();
        let rows = read(&path, None).unwrap();
        assert_eq!(rows.len(), 2, "a versioned count is a row of its own");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wrong_command_or_path_is_rejected_and_a_failure_of_trekrs_is_not() {
        let rejected = |label: &str| Outcome::parse(label).is_some_and(|o| o.rejected());
        for kind in ["usage", "not_found", "not_a_repo"] {
            assert!(rejected(&format!("error:{kind}")), "{kind}");
        }
        for outcome in [
            "error:internal",
            "error:git",
            "hit",
            "empty",
            "error:params",
        ] {
            assert!(!rejected(outcome), "{outcome}");
        }
    }

    /// What a row stores reads back as the outcome that wrote it.
    #[test]
    fn an_outcome_reads_back_from_its_label() {
        for outcome in [
            Outcome::Hit,
            Outcome::Uncertain,
            Outcome::Empty,
            Outcome::NotIndexed,
            Outcome::Cancelled,
            Outcome::Error("not_a_repo".into()),
        ] {
            assert_eq!(Outcome::parse(&outcome.label()), Some(outcome));
        }
        assert_eq!(Outcome::parse("error:"), Some(Outcome::Error("".into())));
        assert_eq!(Outcome::parse("missed"), None);
    }

    /// An older trekr — the editor's, another machine's — keeps counting
    /// into a file this one has opened and written to: its upsert's table
    /// and key are untouched, and what answered lives beside them.
    #[test]
    fn an_older_trekr_keeps_counting_after_this_one_wrote_the_file() {
        let dir = std::env::temp_dir().join(format!("trekr-usage-old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("u.db");
        // 0.12.0's schema and upsert, verbatim.
        let old_schema = "CREATE TABLE IF NOT EXISTS usage_daily (
               day TEXT NOT NULL, surface TEXT NOT NULL, feature TEXT NOT NULL,
               flags TEXT NOT NULL, origin TEXT NOT NULL, outcome TEXT NOT NULL,
               latency TEXT NOT NULL, cold INTEGER NOT NULL, version TEXT NOT NULL,
               count INTEGER NOT NULL,
               PRIMARY KEY (day, surface, feature, flags, origin, outcome, latency, cold, version)
             ) WITHOUT ROWID;";
        let old_write = |conn: &Connection| {
            conn.execute_batch(old_schema)?;
            conn.execute(
                "INSERT INTO usage_daily (day, surface, feature, flags, origin, outcome, latency, cold, version, count)
                 VALUES (date('now', 'localtime'), 'cli', 'def', '', 'human', 'hit', '<100ms', 0, '0.12.0', 1)
                 ON CONFLICT(day, surface, feature, flags, origin, outcome, latency, cold, version)
                 DO UPDATE SET count = count + 1",
                [],
            )
        };
        old_write(&Connection::open(&path).unwrap()).unwrap();

        let mut conn = open(&path).unwrap();
        let mut routed = tally("def", Outcome::Hit);
        routed.answered = Answered {
            kind: "route".into(),
            files: Some(5_000),
        };
        write(&mut conn, &routed, "0.12.0").unwrap();
        write(&mut conn, &routed, "0.12.0").unwrap();
        drop(conn);
        read(&path, None).unwrap();

        old_write(&Connection::open(&path).unwrap()).expect("the old upsert still lands");
        let rows: Vec<(String, String, String, i64)> = read(&path, None)
            .unwrap()
            .into_iter()
            .map(|r| (r.version, r.kind, r.files, r.count))
            .collect();
        assert!(
            rows.contains(&("0.12.0".into(), "route".into(), "<10k".into(), 2)),
            "{rows:?}"
        );
        assert!(
            rows.contains(&("0.12.0".into(), String::new(), String::new(), 2)),
            "both old counts, nothing answered: {rows:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The kinds are a closed vocabulary: every `resolved_via` the testbed
    /// sees is one, and anything else is stored as `other`, never as itself.
    #[test]
    fn only_a_known_resolver_is_stored_as_a_kind() {
        let golden = include_str!("../../tests/json-shapes.golden");
        let line = golden
            .lines()
            .find(|l| l.starts_with("--def $.resolved_via:"))
            .expect("the golden pins --def's resolved_via");
        let vocabulary = line.split('{').nth(1).unwrap().trim_end_matches('}');
        for via in vocabulary.split(',') {
            assert!(KINDS.contains(&via), "`{via}` is missing from KINDS");
        }
        kind("route");
        assert_eq!(take().answered.kind, "route");
        kind("Widget#save");
        assert_eq!(take().answered.kind, "other");
    }

    #[test]
    fn the_largest_checkout_an_operation_used_is_its_size() {
        assert_eq!(files_bucket(99), "<100");
        assert_eq!(files_bucket(1_000), "<10k", "edges round up");
        assert_eq!(files_bucket(250_000), "100k+");
        checkout_files(40);
        checkout_files(4_000);
        checkout_files(400);
        assert_eq!(take().answered.files, Some(4_000));
        assert_eq!(take().answered.files, None);
    }

    #[test]
    fn buckets_are_decades() {
        assert_eq!(bucket(Duration::from_micros(300)), "<1ms");
        assert_eq!(
            bucket(Duration::from_millis(10)),
            "<100ms",
            "edges round up"
        );
        assert_eq!(bucket(Duration::from_secs(12)), "10s+");
    }

    /// A build beside the operations keeps what it paid for until its
    /// result is used.
    #[test]
    fn a_build_apart_is_counted_where_its_result_is_used() {
        let ((), apart) = apart(|| flag_from_any_thread("tree-built"));
        assert!(take().flags.is_empty(), "not the running operation's");
        apart.hand_over();
        assert_eq!(join(&take().flags), "tree-built");
    }

    #[test]
    fn the_note_is_taken_whole_and_cleared() {
        flag("snapped");
        flag("bare");
        outcome(Outcome::Uncertain);
        let note = take();
        assert_eq!(join(&note.flags), "bare,snapped");
        assert_eq!(note.outcome, Some(Outcome::Uncertain));
        assert!(take().flags.is_empty());
    }
}
