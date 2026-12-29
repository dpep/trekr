//! Where tree snapshots live on disk, and when one is replaced (DEC-060,
//! DEC-065).
//!
//! One file per checkout and key, beside the store, never written in place:
//! a new snapshot is written to a temporary name, synced, and renamed over
//! its final one. A process that already mapped a file keeps reading it
//! after it is replaced or unlinked — that is POSIX, not something this code
//! arranges — and moves to a new one when the checkout's key moves, as the
//! LSP already did for its trees.
//!
//! A file derived from a snapshot (`Derived`) — who holds each module
//! (DEC-922), where macro mixins and markers land (DEC-942) — is named from
//! the snapshot's key, so it lives and is collected with it. Every key holds
//! the code's digest (`SOURCES`), through the snapshot's.
//!
//! Every file is kept only while a `Witness` taken before its key was read
//! still holds: no other connection has committed since, and no read behind
//! it failed. `write`, the one writer, checks it; `Beside` and `publish` go
//! through it.

use super::frame::{Bytes, Invalid, Key};
use super::snapshot::{self, Snapshot};
use crate::store::{Roots, Store};
use sha1::{Digest, Sha1};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const SUFFIX: &str = ".tree";
const TEMP: &str = ".tmp";
/// A temporary file older than this was left by a writer that died; a live
/// one takes seconds.
const ABANDONED: std::time::Duration = std::time::Duration::from_secs(3600);

/// The directory beside the store: `trekr.db` keeps its trees in
/// `trekr.trees/`. `None` for an in-memory store.
pub(super) fn dir(store: &Store) -> Option<PathBuf> {
    store.path().map(|db| db.with_extension("trees"))
}

/// Everything a tree is assembled from, folded into one key.
///
/// Each root's surface key, in tree order, is what the store contributes;
/// the paths themselves, because sites are absolute; the stdlib files the app
/// does not see (DEC-180); the signatures core is stubbed from (DEC-240); and
/// the code, by its own source text (`SOURCES`). The last is what keeps a
/// rebuilt binary — a release, or a dev build between two — from reading a
/// file an older build produced under the same format number.
pub(super) fn key(store: &Store, roots: &Roots) -> anyhow::Result<Key> {
    let mut hash = Sha1::new();
    let mut eat = |bytes: &[u8]| {
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    };
    eat(code());
    eat(&store.schema_version()?.to_le_bytes());
    // The namespace keys, not the surface keys: a snapshot holds no method,
    // so a method edit must not rebuild it (DEC-194).
    for (root, namespace) in roots.list.iter().zip(store.namespace_keys(&roots.list)?) {
        eat(root.as_bytes());
        eat(&namespace.to_le_bytes());
    }
    let mut hidden: Vec<&String> = roots.hidden.iter().collect();
    hidden.sort();
    for path in hidden {
        eat(path.as_bytes());
    }
    // Core's classes come from the Ruby's signatures (DEC-240).
    if let Some(stdlib) = &roots.stdlib
        && let Some(rbs) = store.rbs_about(stdlib)?
    {
        eat(rbs.key.as_bytes());
    }
    Ok(hash.finalize().into())
}

/// Everything a whole tree answers from: the snapshot's key and each root's
/// surface key, which moves with any definition, methods included. A
/// resident tree is rebuilt when this moves, and maps the snapshot again
/// unless the key moved too.
pub(super) fn stamp(store: &Store, roots: &Roots) -> anyhow::Result<Key> {
    stamped(store, roots, &key(store, roots)?)
}

/// `stamp`, given the snapshot's key.
pub(super) fn stamped(store: &Store, roots: &Roots, key: &Key) -> anyhow::Result<Key> {
    let mut hash = Sha1::new();
    hash.update(key);
    for surface in store.surface_keys(&roots.list)? {
        hash.update(surface.to_le_bytes());
    }
    Ok(hash.finalize().into())
}

/// The code every kept file is a function of: every source of the tree and
/// of core, which is where assembly, lookups, chains, memos, placing and the
/// layouts live; the store's reads, its overlays' included; and what the
/// tree calls outside them. A test holds the list to the directories and
/// those files, so a new source joins every key.
const SOURCES: &[(&str, &str)] = &[
    ("tree/activerecord.rb", include_str!("activerecord.rb")),
    ("tree/corelib.rs", include_str!("corelib.rs")),
    ("tree/dump.rs", include_str!("dump.rs")),
    ("tree/files.rs", include_str!("files.rs")),
    ("tree/frame.rs", include_str!("frame.rs")),
    ("tree/holders.rs", include_str!("holders.rs")),
    ("tree/memo.rs", include_str!("memo.rs")),
    ("tree/mod.rs", include_str!("mod.rs")),
    ("tree/placed.rs", include_str!("placed.rs")),
    ("tree/rspec.rb", include_str!("rspec.rb")),
    ("tree/snapshot.rs", include_str!("snapshot.rs")),
    ("tree/variants.rs", include_str!("variants.rs")),
    ("tree/views.rs", include_str!("views.rs")),
    ("core/mod.rs", include_str!("../core/mod.rs")),
    ("core/ruby.rs", include_str!("../core/ruby.rs")),
    ("core/text.rs", include_str!("../core/text.rs")),
    ("store/mod.rs", include_str!("../store/mod.rs")),
    ("store/overlay.rs", include_str!("../store/overlay.rs")),
    ("extract/macros.rs", include_str!("../extract/macros.rs")),
    ("inflect.rs", include_str!("../inflect.rs")),
    ("scan/mod.rs", include_str!("../scan/mod.rs")),
    ("scan/near.rs", include_str!("../scan/near.rs")),
];

/// This binary's code, as a digest: the part of every key that never
/// changes while the process runs. Each kept file's key holds it, through
/// the snapshot's.
fn code() -> &'static [u8] {
    static CODE: std::sync::OnceLock<Key> = std::sync::OnceLock::new();
    CODE.get_or_init(|| {
        let mut hash = Sha1::new();
        hash.update(b"trekr tree snapshot");
        hash.update(snapshot::FORMAT.to_le_bytes());
        hash.update(env!("CARGO_PKG_VERSION"));
        for (path, source) in SOURCES {
            for part in [path.as_bytes(), source.as_bytes()] {
                hash.update((part.len() as u64).to_le_bytes());
                hash.update(part);
            }
        }
        hash.finalize().into()
    })
}

/// Which of a checkout's two snapshots: the namespace its index holds, or
/// the one a query's overlay moved it to (DEC-035). Each retires only its
/// own, so a query over edits and one without never undo each other.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Slot {
    Indexed,
    Overlay,
}

/// `<checkout>-<key>.tree`, or `+` for an overlay's. The checkout part is
/// what lets a new snapshot retire the slot's previous one without reading
/// anything.
pub(super) fn name(root: &str, key: &Key, slot: Slot) -> String {
    format!("{}{SUFFIX}", stem(root, key, slot))
}

/// `<checkout>-<key>`: what a snapshot's name and every file derived from
/// it start with.
fn stem(root: &str, key: &Key, slot: Slot) -> String {
    format!("{}{}", prefix(root, slot), hex(key))
}

/// The part of a file's name that says which snapshot it belongs to.
fn stem_of(file: &str) -> &str {
    file.split_once('.').map_or(file, |(stem, _)| stem)
}

fn prefix(root: &str, slot: Slot) -> String {
    let sep = match slot {
        Slot::Indexed => '-',
        Slot::Overlay => '+',
    };
    format!("{}{sep}", tag(root))
}

fn tag(root: &str) -> String {
    hex(&Sha1::digest(root.as_bytes())[..8])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Why no usable snapshot was found — reported under `--profile`.
#[derive(Debug)]
pub(super) enum Miss {
    Absent,
    Unreadable(std::io::Error),
    Invalid(Invalid),
}

impl std::fmt::Display for Miss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Miss::Absent => write!(f, "none for this key"),
            Miss::Unreadable(e) => write!(f, "unreadable: {e}"),
            Miss::Invalid(why) => write!(f, "refused: {why:?}"),
        }
    }
}

/// Map a snapshot and check it answers to `key`.
pub(super) fn open(path: &Path, key: &Key) -> Result<Snapshot, Miss> {
    Snapshot::parse(map(path)?, key).map_err(Miss::Invalid)
}

fn map(path: &Path) -> Result<Bytes, Miss> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Miss::Absent),
        Err(e) => return Err(Miss::Unreadable(e)),
    };
    // SAFETY: a mapped file's bytes must not change underneath the mapping.
    // No snapshot is ever written in place: a new one is renamed over the
    // name and an old one unlinked, and both leave an existing mapping's
    // pages as they were. What remains is someone truncating the file by
    // hand, which is outside the contract exactly as it is for the store's
    // own mapping (DEC-051).
    let map = unsafe { memmap2::Mmap::map(&file) }.map_err(Miss::Unreadable)?;
    Ok(Bytes::Mapped(map))
}

/// Write a snapshot under its final name and retire the checkout's older
/// ones; its path, or `None` when it could not be written or the witness no
/// longer holds.
pub(super) fn publish(
    witness: &Witness,
    dir: &Path,
    root: &str,
    key: &Key,
    slot: Slot,
    bytes: &[u8],
) -> Option<PathBuf> {
    let stem = stem(root, key, slot);
    let path = dir.join(format!("{stem}{SUFFIX}"));
    write(witness, dir, &path, bytes).ok()?;
    // What was derived from this key stays; it answers for this snapshot.
    retire(dir, &prefix(root, slot), |file| stem_of(file) == stem);
    Some(path)
}

/// Whether what was read since a key was read answers to that key
/// (DEC-942). A key is read on one connection and the facts behind a file on
/// others, each in its own autocommit read, so an index committing in between
/// would have a file hold one state under another's key. The witness is a
/// connection of its own and the data version it saw before the key was
/// read: while that has not moved, no other connection has committed, and
/// every read since saw the state the key was read from.
pub(super) struct Witness {
    conn: Mutex<Store>,
    version: i64,
    failed: AtomicBool,
}

impl Witness {
    /// Taken before any key is read. `None` for an in-memory store, which
    /// keeps no file.
    pub(super) fn of(store: &Store) -> anyhow::Result<Option<Arc<Witness>>> {
        let Some(conn) = store.reopen()? else {
            return Ok(None);
        };
        let version = conn.data_version()?;
        Ok(Some(Arc::new(Witness {
            conn: Mutex::new(conn),
            version,
            failed: AtomicBool::new(false),
        })))
    }

    /// A read behind a file went wrong: what was built from it may answer
    /// this query, and is kept for no other.
    pub(super) fn failed(&self) {
        self.failed.store(true, Ordering::Relaxed);
    }

    /// Whether every read since the key answers to it.
    pub(super) fn holds(&self) -> bool {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        !self.failed.load(Ordering::Relaxed) && conn.data_version().ok() == Some(self.version)
    }
}

/// Every kind of file derived from a snapshot. A new kind is a variant here,
/// so its name and usage flag are decided once.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Derived {
    /// Who holds each module on its instance side (DEC-922).
    Includers,
    /// … and on its class side.
    Extenders,
    /// Where macro mixins land (DEC-942).
    Mixins,
    /// Every marker, and where each landed (DEC-942).
    Markers,
}

impl Derived {
    /// What its file's name ends with, after a dot; part of its key too.
    pub(super) fn name(self) -> &'static str {
        match self {
            Derived::Includers => "includers",
            Derived::Extenders => "extenders",
            Derived::Mixins => "mixins",
            Derived::Markers => "markers",
        }
    }

    /// The usage flag a query that builds one counts (DEC-922).
    fn built(self) -> Option<&'static str> {
        match self {
            Derived::Includers | Derived::Extenders => Some("holders-built"),
            Derived::Markers => Some("placed-built"),
            Derived::Mixins => None,
        }
    }
}

/// Where the files derived from one tree's snapshot live: beside it, each
/// named `<checkout>-<snapshot key>.<its own key>.<kind>`. Every file is
/// written only while the witness holds.
pub(super) struct Beside {
    dir: PathBuf,
    root: String,
    slot: Slot,
    tree: Key,
    stamp: Key,
    witness: Arc<Witness>,
}

impl Beside {
    pub(super) fn new(
        dir: PathBuf,
        root: &str,
        slot: Slot,
        (tree, stamp): (Key, Key),
        witness: Arc<Witness>,
    ) -> Beside {
        Beside {
            dir,
            root: root.to_string(),
            slot,
            tree,
            stamp,
            witness,
        }
    }

    /// Write the snapshot under its final name, retire the checkout's older
    /// ones, and hand it back mapped.
    ///
    /// Best effort: a snapshot that cannot be written (a read-only
    /// directory, a full disk, a store that moved while it was read) or
    /// mapped once written is still this query's tree, held on the heap.
    pub(super) fn save(&self, bytes: Vec<u8>) -> Snapshot {
        let key = &self.tree;
        if let Some(path) = publish(&self.witness, &self.dir, &self.root, key, self.slot, &bytes)
            && let Ok(mapped) = open(&path, key)
        {
            return mapped;
        }
        Snapshot::parse(Bytes::Owned(bytes), key).expect("a namespace just encoded parses")
    }

    /// The snapshot's key.
    pub(super) fn tree(&self) -> &Key {
        &self.tree
    }

    /// The whole tree's stamp: the snapshot's key and each root's surface.
    pub(super) fn stamp(&self) -> &Key {
        &self.stamp
    }

    /// The `kind` file under `key`, mapped when one checks out; otherwise
    /// built, kept, and mapped, with the build counted in the query's usage.
    /// Best effort, as a snapshot is: one that cannot be written is held on
    /// the heap.
    pub(super) fn derived<T>(
        &self,
        kind: Derived,
        key: &Key,
        parse: fn(Bytes, &Key) -> Result<T, Invalid>,
        build: impl FnOnce() -> anyhow::Result<Vec<u8>>,
    ) -> anyhow::Result<T> {
        if let Some(found) = self.mapped(kind, key, parse) {
            return Ok(found);
        }
        let started = std::time::Instant::now();
        let bytes = build()?;
        note_built(kind, started);
        if self.keep(kind, key, &bytes)
            && let Some(found) = self.mapped(kind, key, parse)
        {
            return Ok(found);
        }
        Ok(parse(Bytes::Owned(bytes), key).expect("a file just encoded parses"))
    }

    /// The `kind` file under `key`, when one checks out.
    pub(super) fn mapped<T>(
        &self,
        kind: Derived,
        key: &Key,
        parse: fn(Bytes, &Key) -> Result<T, Invalid>,
    ) -> Option<T> {
        parse(map(&self.dir.join(self.name(kind, key))).ok()?, key).ok()
    }

    /// Write the `kind` file under `key`, and retire the checkout's older
    /// ones of its kind but the newest: two processes under one snapshot
    /// with different keys — a query over unindexed edits and one without —
    /// then each keep their own. Whether it was written.
    pub(super) fn keep(&self, kind: Derived, key: &Key, bytes: &[u8]) -> bool {
        let name = self.name(kind, key);
        if write(&self.witness, &self.dir, &self.dir.join(&name), bytes).is_err() {
            return false;
        }
        let kind = format!(".{}", kind.name());
        let prefix = prefix(&self.root, self.slot);
        let newest = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let file = entry.file_name().into_string().ok()?;
                let other = file.starts_with(&prefix) && file.ends_with(&kind) && file != name;
                other.then_some(())?;
                Some((entry.metadata().ok()?.modified().ok()?, file))
            })
            .max()
            .map(|(_, file)| file);
        retire(&self.dir, &prefix, |file| {
            file == name || Some(file) == newest.as_deref() || !file.ends_with(&kind)
        });
        true
    }

    fn name(&self, kind: Derived, key: &Key) -> String {
        format!(
            "{}.{}.{}",
            stem(&self.root, &self.tree, self.slot),
            hex(key),
            kind.name()
        )
    }
}

/// How often a query pays for a derived file: the evidence for building it
/// in `--index` instead (DEC-922). Often a worker thread's build.
pub(super) fn note_built(kind: Derived, started: std::time::Instant) {
    if let Some(built) = kind.built() {
        crate::usage::flag_from_any_thread(built);
    }
    if super::profiling() {
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        eprintln!("{}: built {ms:.0}ms", kind.name());
    }
}

/// Temporary name, sync, rename — while the witness holds, so no file is
/// kept under a key the store has moved on from. Two writers racing on one
/// key write the same bytes, so whichever rename lands second changes
/// nothing.
fn write(witness: &Witness, dir: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if !witness.holds() {
        return Err(std::io::Error::other(
            "the store moved since the key was read",
        ));
    }
    std::fs::create_dir_all(dir)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let temp = path.with_extension(format!("{}.{nanos}{TEMP}", std::process::id()));
    let written = std::fs::File::create_new(&temp).and_then(|mut file| {
        file.write_all(bytes)?;
        sync(&file)
    });
    let renamed = written.and_then(|()| std::fs::rename(&temp, path));
    if renamed.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    renamed
}

/// To the disk, unless a suite runs this (`TREKR_TEST_NO_SYNC` for the
/// binary): no test cuts the power, and macOS's full flush of the drive makes
/// parallel tests queue for it.
fn sync(file: &std::fs::File) -> std::io::Result<()> {
    if cfg!(test) || std::env::var_os("TREKR_TEST_NO_SYNC").is_some() {
        return Ok(());
    }
    file.sync_all()
}

/// Remove the files named from `prefix` that `keep` refuses, and any
/// temporary file of theirs that a dead writer left. Only this checkout's:
/// another checkout's current snapshot is not this one's to judge.
fn retire(dir: &Path, prefix: &str, keep: impl Fn(&str) -> bool) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(prefix) {
            continue;
        }
        let gone = match name.ends_with(TEMP) {
            true => abandoned(&entry),
            false => !keep(name),
        };
        if gone {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Remove every snapshot of this checkout, and what was derived from each,
/// for `--drop`.
///
/// A snapshot's key is a function of what the store says, so a store that once
/// said something wrong keeps its wrong tree under a key a correct reindex
/// reproduces. Dropping the checkout is how that is repaired, and has to reach
/// the tree too.
pub(crate) fn forget(store: &Store, root: &str) {
    if let Some(dir) = dir(store) {
        retire(&dir, &tag(root), |_| false);
    }
}

/// What `--gc` removed from the snapshot directory, or — on a dry run —
/// would have.
#[derive(Debug, Default, Clone, Copy, serde::Serialize)]
pub(crate) struct Swept {
    pub(crate) files: usize,
    pub(crate) bytes: u64,
}

/// Whether a sweep takes the trees queries built over their checkouts'
/// edits (DEC-035). Their key holds the edits, which only that query knows,
/// so a sweep cannot tell a live one from a stale one.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Overlays {
    /// `--gc`: asked for, so every one goes; the next query writes its own.
    Sweep,
    /// The background cleanup: a live query's tree is not its to take.
    Keep,
}

/// Remove every snapshot no checkout's current key names, with what was
/// derived from it, and any temporary file a dead writer left.
///
/// Writing a snapshot already retires its checkout's older ones; what that
/// leaves is a snapshot whose key moved with no query since, and those of a
/// checkout that is gone. `gone` names checkouts this same collection is
/// removing, so that a dry run — which leaves them in the store — reports
/// what the real one would do.
pub(crate) fn sweep(
    store: &Store,
    gone: &[&str],
    overlays: Overlays,
    dry_run: bool,
) -> anyhow::Result<Swept> {
    let mut swept = Swept::default();
    let Some(dir) = dir(store) else {
        return Ok(swept);
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(swept);
    };
    let entries: Vec<std::fs::DirEntry> = entries.flatten().collect();
    // A key is only worth computing for a checkout with a snapshot here:
    // most checkouts are gems, which never have one.
    let tags: HashSet<String> = entries
        .iter()
        .filter_map(|entry| {
            let file = entry.file_name();
            let file = file.to_str()?;
            Some(file[..file.find(['-', '+'])?].to_string())
        })
        .collect();
    let mut live = HashSet::new();
    for root in store.roots()? {
        if gone.contains(&root.as_str()) || !tags.contains(&tag(&root)) {
            continue;
        }
        let key = key(store, &super::roots(store, &root)?)?;
        live.insert(stem(&root, &key, Slot::Indexed));
    }
    for entry in entries {
        let file = entry.file_name();
        let Some(file) = file.to_str() else { continue };
        let overlay = file.contains('+');
        let stale = !file.ends_with(TEMP)
            && file.contains(['-', '+'])
            && !live.contains(stem_of(file))
            && (overlays == Overlays::Sweep || !overlay);
        if !stale && !(file.ends_with(TEMP) && abandoned(&entry)) {
            continue;
        }
        // Gone since the listing — another sweep's — is not there to count.
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        swept.files += 1;
        swept.bytes += meta.len();
        if !dry_run {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(swept)
}

fn abandoned(entry: &std::fs::DirEntry) -> bool {
    entry
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age > ABANDONED)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::disallowed_methods, reason = "a test reads what it wrote")]

    use super::super::Tree;
    use super::*;

    const ROOT: &str = "/repo";

    /// A store holding one checkout of these files, in a fresh directory.
    fn store(name: &str, sources: &[(&str, &str)]) -> (PathBuf, Store) {
        let dir = std::env::temp_dir().join(format!("trekr-snap-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = Store::open(&dir.join("t.db")).unwrap();
        index(&mut store, sources);
        (dir, store)
    }

    fn index(store: &mut Store, sources: &[(&str, &str)]) {
        let mut files = crate::scan::Files::new();
        let mut facts = Vec::new();
        for (path, source) in sources {
            let oid = crate::scan::hash_blob(source.as_bytes());
            files.insert(path.to_string(), oid.clone());
            if !store.has_blob(&oid).unwrap() {
                facts.push((oid, crate::extract::extract(source.as_bytes())));
            }
        }
        store.write(ROOT, &files, facts, 0).unwrap();
    }

    /// The snapshot files in the store's directory, by name.
    fn snapshots(store: &Store) -> Vec<String> {
        let mut names = listed(store);
        names.retain(|name| name.ends_with(SUFFIX) || name.ends_with(TEMP));
        names
    }

    /// Every file in the store's snapshot directory, by name.
    fn listed(store: &Store) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir(store).unwrap())
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn current(store: &Store) -> PathBuf {
        let key = key(store, &Roots::of(vec![ROOT.to_string()])).unwrap();
        dir(store).unwrap().join(name(ROOT, &key, Slot::Indexed))
    }

    const WIDGET: (&str, &str) = (
        "widget.rb",
        "module Parts\n  class Widget < Base\n    include Named\n  end\nend\nclass Base\nend\nmodule Named\nend\n",
    );

    fn answers(tree: &Tree) -> (Vec<crate::tree::Fqn>, Option<String>) {
        (
            tree.ancestors("Parts::Widget").chain.clone(),
            tree.resolve("Widget", &["Parts".to_string()]).fqn,
        )
    }

    #[test]
    fn a_tree_is_written_once_and_mapped_after() {
        let (dir, store) = store("once", &[WIDGET]);
        let built = Tree::build(&store, ROOT).unwrap();
        assert_eq!(
            snapshots(&store),
            [name(
                ROOT,
                &key(&store, &Roots::of(vec![ROOT.into()])).unwrap(),
                Slot::Indexed
            )]
        );
        let written = std::fs::read(current(&store)).unwrap();
        let loaded = Tree::build(&store, ROOT).unwrap();
        assert!(matches!(&loaded.names, super::super::Names::Frozen(s) if s.is_mapped()));
        assert_eq!(answers(&loaded), answers(&built));
        assert_eq!(
            std::fs::read(current(&store)).unwrap(),
            written,
            "read, not rewritten"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Whatever is wrong with the file — cut short, another format, answering
    /// to another key under this one's name — it is rebuilt, never read.
    #[test]
    fn a_file_that_does_not_check_out_is_rebuilt() {
        let (dir, store) = store("damaged", &[WIDGET]);
        let good = answers(&Tree::build(&store, ROOT).unwrap());
        let path = current(&store);
        let bytes = std::fs::read(&path).unwrap();
        type Damage = fn(&mut Vec<u8>);
        let damage: [(&str, Damage); 3] = [
            ("truncated", |b| b.truncate(b.len() / 2)),
            ("another format", |b| b[8] ^= 1),
            ("another key", |b| b[16] ^= 1),
        ];
        for (what, damage) in damage {
            let mut bad = bytes.clone();
            damage(&mut bad);
            std::fs::write(&path, &bad).unwrap();
            let tree = Tree::build(&store, ROOT).unwrap();
            assert_eq!(answers(&tree), good, "{what}");
            assert!(
                std::fs::read(&path).unwrap() == bytes,
                "{what}: rewritten whole"
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_moved_key_writes_a_new_file_and_retires_the_old() {
        let (dir, mut store) = store("moved", &[WIDGET]);
        Tree::build(&store, ROOT).unwrap();
        let before = snapshots(&store);
        index(
            &mut store,
            &[WIDGET, ("gadget.rb", "class Gadget < Base\nend\n")],
        );
        let tree = Tree::build(&store, ROOT).unwrap();
        assert!(tree.is_known("Gadget"), "answers from the new index");
        let after = snapshots(&store);
        assert_eq!(after.len(), 1);
        assert_ne!(after, before, "the stale key's file is gone");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A query's overlay that moves the namespace keeps its snapshot beside
    /// the index's: neither retires the other, and the next build over the
    /// same edits maps it rather than assembling it again.
    #[test]
    fn an_overlay_keeps_its_own_snapshot_beside_the_index() {
        let (dir, mut store) = store("overlay", &[WIDGET]);
        Tree::build(&store, ROOT).unwrap();
        let indexed = snapshots(&store);
        let gadget = "class Gadget < Base\nend\n";
        let oid = crate::scan::hash_blob(gadget.as_bytes());
        store
            .add_blob(&oid, &crate::extract::extract(gadget.as_bytes()))
            .unwrap();
        store
            .overlay(
                ROOT,
                &crate::store::Overlay::from_iter([("gadget.rb".to_string(), Some(oid))]),
            )
            .unwrap();
        let tree = Tree::build(&store, ROOT).unwrap();
        assert!(tree.is_known("Gadget"), "answers from the overlay");
        let both = snapshots(&store);
        assert_eq!(both.len(), 2, "{both:?}");
        assert!(indexed.iter().all(|kept| both.contains(kept)), "{both:?}");
        let again = Tree::build(&store, ROOT).unwrap();
        assert!(matches!(&again.names, super::super::Names::Frozen(s) if s.is_mapped()));
        assert!(again.is_known("Gadget"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A dry run reports a checkout being collected in the same pass, and a
    /// temporary file is swept only once a live writer could not own it.
    #[test]
    fn a_sweep_keeps_what_a_checkout_names_and_nothing_else() {
        let (tmp, mut store) = store("sweep", &[WIDGET]);
        let mut files = crate::scan::Files::new();
        let other = "class Other\nend\n";
        let oid = crate::scan::hash_blob(other.as_bytes());
        files.insert("other.rb".to_string(), oid.clone());
        let facts = vec![(oid, crate::extract::extract(other.as_bytes()))];
        store.write("/other", &files, facts, 0).unwrap();
        Tree::build(&store, ROOT).unwrap();
        Tree::build(&store, "/other").unwrap();
        let trees = dir(&store).unwrap();
        let temp = |name: &str, age: u64| {
            let file = std::fs::File::create(trees.join(name)).unwrap();
            let then = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            file.set_modified(then).unwrap();
        };
        temp("dead.1.2.tmp", 2 * 3600);
        temp("live.3.4.tmp", 5);
        assert_eq!(snapshots(&store).len(), 4);

        let dry = sweep(&store, &["/other"], Overlays::Sweep, true).unwrap();
        assert_eq!(
            dry.files, 3,
            "/other's tree, its macro mixins, and the dead writer's file"
        );
        assert_eq!(snapshots(&store).len(), 4, "a dry run removes nothing");

        let done = sweep(&store, &[], Overlays::Sweep, false).unwrap();
        assert_eq!(done.files, 1, "only the dead writer's file");
        assert!(!snapshots(&store).contains(&"dead.1.2.tmp".to_string()));
        assert_eq!(snapshots(&store).len(), 3);
        let _ = std::fs::remove_dir_all(tmp);
    }

    /// A file derived from a snapshot goes with it: a sweep keeps it while
    /// its snapshot's key is current and takes one named from another, and
    /// the next snapshot retires it.
    #[test]
    fn a_derived_file_goes_with_its_snapshot() {
        let (dir, mut store) = store("derived", &[WIDGET]);
        let tree = Tree::build(&store, ROOT).unwrap();
        assert_eq!(tree.includers_of("Named"), ["Parts::Widget"]);
        let derived = |store: &Store| -> Vec<String> {
            let names = listed(store).into_iter();
            names.filter(|n| n.ends_with(".includers")).collect()
        };
        assert_eq!(derived(&store).len(), 1);
        let trees = super::dir(&store).unwrap();
        let kept = derived(&store).remove(0);
        let (tag, _) = kept.split_once('-').unwrap();
        let zeros = "0".repeat(40);
        std::fs::write(trees.join(format!("{tag}-{zeros}.{zeros}.includers")), "").unwrap();

        let swept = sweep(&store, &[], Overlays::Sweep, false).unwrap();
        assert_eq!(swept.files, 1, "only the one no current key names");
        assert_eq!(derived(&store).len(), 1);

        index(
            &mut store,
            &[WIDGET, ("gadget.rb", "class Gadget < Base\nend\n")],
        );
        Tree::build(&store, ROOT).unwrap();
        assert!(derived(&store).is_empty(), "{:?}", snapshots(&store));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A derived file keeps the newest other of its kind and retires the
    /// rest, so two keys under one snapshot do not evict each other.
    #[test]
    fn a_derived_file_keeps_the_newest_other_of_its_kind() {
        let (dir, store) = store("newest", &[WIDGET]);
        let tree = Tree::build(&store, ROOT).unwrap();
        let beside = tree.beside.as_ref().unwrap();
        let path = |key: &Key| {
            super::dir(&store)
                .unwrap()
                .join(beside.name(Derived::Markers, key))
        };
        let age = |key: &Key, secs: u64| {
            let then = std::time::SystemTime::now() - std::time::Duration::from_secs(secs);
            let file = std::fs::File::options()
                .write(true)
                .open(path(key))
                .unwrap();
            file.set_modified(then).unwrap();
        };
        let (a, b, c) = ([1; 20], [2; 20], [3; 20]);
        assert!(beside.keep(Derived::Markers, &a, b"a"));
        age(&a, 20);
        assert!(beside.keep(Derived::Markers, &b, b"b"));
        assert!(path(&a).exists() && path(&b).exists());
        age(&b, 10);
        assert!(beside.keep(Derived::Markers, &c, b"c"));
        assert!(!path(&a).exists(), "the oldest goes");
        assert!(path(&b).exists() && path(&c).exists());
        assert!(
            listed(&store).iter().any(|f| f.ends_with(".mixins")),
            "other kinds stay"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Every source of the tree and of core is in the code every key
    /// holds, so a build whose code differs never maps another's file.
    /// Outside them: the store's reads, and what the tree calls
    /// (`table_to_class`, `plural`, `underscore`, `is_template`).
    #[test]
    fn the_code_digest_reads_every_tree_and_core_source() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found: Vec<String> = [
            "store/mod.rs",
            "store/overlay.rs",
            "extract/macros.rs",
            "inflect.rs",
            "scan/mod.rs",
            "scan/near.rs",
        ]
        .map(String::from)
        .to_vec();
        for dir in ["tree", "core"] {
            for entry in std::fs::read_dir(src.join(dir)).unwrap().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".rs") || name.ends_with(".rb") {
                    found.push(format!("{dir}/{name}"));
                }
            }
        }
        found.sort();
        let mut listed: Vec<String> = SOURCES.iter().map(|(p, _)| p.to_string()).collect();
        listed.sort();
        assert_eq!(listed, found);
    }

    /// Builders racing on one key each get a tree, and leave one file.
    #[test]
    fn racing_builders_leave_one_file() {
        let (dir, store) = store("race", &[WIDGET]);
        let db = store.path().unwrap().to_path_buf();
        let got: Vec<_> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    let db = db.clone();
                    scope.spawn(move || {
                        answers(&Tree::build(&Store::open(&db).unwrap(), ROOT).unwrap())
                    })
                })
                .collect();
            workers.into_iter().map(|w| w.join().unwrap()).collect()
        });
        assert!(got.windows(2).all(|w| w[0] == w[1]));
        assert_eq!(snapshots(&store).len(), 1, "{:?}", snapshots(&store));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The child half of the test below, in its own process: rewrites the
    /// current snapshot in place of itself, or builds the tree for whatever
    /// the store now holds. A no-op when run on its own.
    #[test]
    fn writer_process() {
        let Ok(db) = std::env::var("TREKR_TEST_SNAPSHOT_WRITER") else {
            return;
        };
        let store = Store::open(Path::new(&db)).unwrap();
        if std::env::var("TREKR_TEST_SNAPSHOT_REWRITE").is_ok() {
            let key = key(&store, &Roots::of(vec![ROOT.to_string()])).unwrap();
            let bytes = std::fs::read(current(&store)).unwrap();
            let witness = Witness::of(&store).unwrap().unwrap();
            publish(
                &witness,
                &dir(&store).unwrap(),
                ROOT,
                &key,
                Slot::Indexed,
                &bytes,
            );
        } else {
            Tree::build(&store, ROOT).unwrap();
        }
    }

    /// Run `writer_process` and keep asking `reader` until it exits.
    fn while_another_process_writes(store: &Store, rewrite: bool, reader: &Tree) -> usize {
        let mut writer = std::process::Command::new(std::env::current_exe().unwrap());
        writer
            .args(["--exact", "tree::files::tests::writer_process", "--quiet"])
            .env("TREKR_TEST_SNAPSHOT_WRITER", store.path().unwrap())
            .stdout(std::process::Stdio::null());
        if rewrite {
            writer.env("TREKR_TEST_SNAPSHOT_REWRITE", "1");
        }
        let mut writer = writer.spawn().unwrap();
        let expected = answers(reader);
        let mut reads = 0;
        while writer.try_wait().unwrap().is_none() {
            assert_eq!(answers(reader), expected);
            reads += 1;
        }
        assert!(writer.wait().unwrap().success());
        reads
    }

    /// A process holding a mapped tree keeps answering from it while another
    /// process writes the checkout's next snapshot and unlinks this one.
    #[test]
    fn a_mapped_tree_outlives_its_file_being_replaced() {
        let (dir, mut store) = store("replaced", &[WIDGET]);
        let reader = Tree::build(&store, ROOT).unwrap();
        let expected = answers(&reader);
        let mapped = current(&store);
        let declared = {
            let mut d = reader.declared();
            d.sort();
            d
        };
        let inode =
            |path: &Path| std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(path).unwrap());

        // The same key written again — a racing builder — lands on the very
        // name this tree maps.
        let before = inode(&mapped);
        while_another_process_writes(&store, true, &reader);
        assert_ne!(inode(&mapped), before, "replaced, not rewritten in place");

        // The key moves, and the next builder unlinks this tree's file.
        index(
            &mut store,
            &[WIDGET, ("gadget.rb", "class Gadget < Base\nend\n")],
        );
        let reads = while_another_process_writes(&store, false, &reader);
        assert!(
            !mapped.exists(),
            "the writer retired the file this tree maps"
        );
        let mut after = reader.declared();
        after.sort();
        assert_eq!(
            after, declared,
            "every name still reads, after {reads} reads during"
        );
        assert_eq!(answers(&reader), expected);

        let next = Tree::build(&store, ROOT).unwrap();
        assert!(next.is_known("Gadget"));
        assert!(matches!(&next.names, super::super::Names::Frozen(s) if s.is_mapped()));
        let _ = std::fs::remove_dir_all(dir);
    }
}
