//! Where macro mixins (DEC-313) and dynamic markers (DEC-162) land, kept
//! beside the tree snapshot under a key over the tree's stamp (DEC-942).
//!
//! Placing reads method rows and body calls through lookups, which no
//! snapshot key covers; the stamp covers them, as each root's surface, and
//! the tests below pin that two states under one stamp place alike. Each
//! kind is its own file, built on first need: macro mixins by every tree,
//! markers by a query that asks what may have made a name.

use super::frame::{self, Bytes, Frame, Invalid, Key, NONE};
use super::{Dynamic, Markers, Placed, Target, Tree};
use crate::core::{Maker, Relation};
use sha1::{Digest, Sha1};
use std::collections::HashMap;

/// Bumped whenever either layout below changes shape.
const FORMAT: u32 = 1;
const MIXINS: frame::Kind = frame::Kind {
    magic: b"trekrmix",
    format: FORMAT,
    sections: 4,
};
const MARKERS: frame::Kind = frame::Kind {
    magic: b"trekrmrk",
    format: FORMAT,
    sections: 4,
};
// Section 0 is every string's bytes.
/// Where each string starts, and one past the last.
const STRINGS: usize = 1;
/// A mixin per `EDGE` words: class, relation, target, and its nesting's
/// start and end in `NESTING`.
const EDGES: usize = 2;
const EDGE: usize = 5;
const NESTING: usize = 3;
/// Every marker, then every placed one, `MARKER` words each: the owner,
/// then the maker's `by`, side, shape, `via` and block, the path and line.
const LISTED: usize = 2;
const PLACED: usize = 3;
const MARKER: usize = 8;

/// What each class gains by calling a class macro (DEC-313).
pub(super) type Mixins = HashMap<String, Vec<(Relation, Target)>>;

/// A markers file, read back: every marker, and where each was placed.
pub(super) struct Kept {
    pub(super) markers: Markers,
    pub(super) placed: Placed,
}

impl Tree {
    /// The macro mixins: mapped when a file answers to the stamp, placed by
    /// `place` and kept otherwise.
    pub(super) fn kept_mixins(
        &self,
        place: impl FnOnce() -> anyhow::Result<Mixins>,
    ) -> anyhow::Result<Mixins> {
        let Some(beside) = &self.beside else {
            return place();
        };
        let key = key(beside.stamp(), "mixins");
        beside.derived("mixins", &key, parse_mixins, None, || {
            Ok(encode_mixins(&place()?, &key))
        })
    }

    /// The markers file, when one answers to the stamp. Never built here:
    /// only `placed` pays for placing.
    pub(super) fn kept_markers(&self) -> Option<&Kept> {
        self.kept
            .get_or_init(|| {
                let beside = self.beside.as_ref()?;
                beside.mapped("markers", &key(beside.stamp(), "markers"), parse_markers)
            })
            .as_ref()
    }

    /// Keep the markers this tree placed, for the next process under its
    /// stamp.
    pub(super) fn keep_markers(&self, placed: &Placed) {
        if let Some(beside) = &self.beside {
            let key = key(beside.stamp(), "markers");
            let bytes = encode_markers(&self.markers(), &placed.by_owner, &key);
            beside.keep("markers", &key, &bytes);
        }
    }
}

/// Everything a placement is a function of: the stamp (each root's surface,
/// and the snapshot's key) and the code that places, by its text.
fn key(stamp: &Key, kind: &str) -> Key {
    let mut hash = Sha1::new();
    hash.update(code());
    hash.update(FORMAT.to_le_bytes());
    hash.update((kind.len() as u64).to_le_bytes());
    hash.update(kind);
    hash.update(stamp);
    hash.finalize().into()
}

/// The code placing runs: every source of the tree and of core, which is
/// where lookups, chains, memos and makers' shapes live. A test holds the
/// list to the two directories.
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
];

/// `SOURCES`, digested once a process.
fn code() -> &'static Key {
    static CODE: std::sync::OnceLock<Key> = std::sync::OnceLock::new();
    CODE.get_or_init(|| {
        let mut hash = Sha1::new();
        hash.update(b"trekr placed");
        for (path, source) in SOURCES {
            for part in [path.as_bytes(), source.as_bytes()] {
                hash.update((part.len() as u64).to_le_bytes());
                hash.update(part);
            }
        }
        hash.finalize().into()
    })
}

/// The markers placed in each file, in the markers' order.
pub(super) fn by_file(markers: &[(String, Dynamic)]) -> HashMap<String, Vec<Dynamic>> {
    let mut by_file: HashMap<String, Vec<Dynamic>> = HashMap::new();
    for (_, how) in markers {
        by_file
            .entry(how.path.clone())
            .or_default()
            .push(how.clone());
    }
    by_file
}

/// Strings, each stored once.
struct Strings {
    bytes: Vec<u8>,
    offs: Vec<u32>,
    ids: HashMap<String, u32>,
}

impl Strings {
    fn new() -> Strings {
        Strings {
            bytes: Vec::new(),
            offs: vec![0],
            ids: HashMap::new(),
        }
    }

    fn id(&mut self, s: &str) -> u32 {
        if let Some(&id) = self.ids.get(s) {
            return id;
        }
        let id = offset(self.offs.len() - 1);
        self.bytes.extend_from_slice(s.as_bytes());
        self.offs.push(offset(self.bytes.len()));
        self.ids.insert(s.to_string(), id);
        id
    }

    fn maybe(&mut self, s: Option<&str>) -> u32 {
        s.map_or(NONE, |s| self.id(s))
    }

    /// A marker as `MARKER` words.
    fn marker(&mut self, owner: &str, how: &Dynamic) -> [u32; MARKER] {
        let maker = &how.maker;
        let side = match maker.singleton {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        [
            self.id(owner),
            self.id(&maker.by),
            side,
            self.maybe(maker.shape.as_deref()),
            self.maybe(maker.via.as_deref()),
            u32::from(maker.block),
            self.id(&how.path),
            how.line,
        ]
    }
}

/// A file's strings, read back.
struct Read {
    strings: Vec<String>,
}

impl Read {
    fn of(frame: &Frame) -> Result<Read, Invalid> {
        let offsets = frame.count(STRINGS, 1);
        if offsets == 0 {
            return Err(Invalid::Layout);
        }
        let mut strings = Vec::with_capacity(offsets - 1);
        for at in 0..offsets - 1 {
            let (start, end) = (frame.word(STRINGS, at), frame.word(STRINGS, at + 1));
            if start > end {
                return Err(Invalid::Layout);
            }
            let text = std::str::from_utf8(frame.raw(start, end)).map_err(|_| Invalid::Layout)?;
            strings.push(text.to_string());
        }
        Ok(Read { strings })
    }

    fn get(&self, id: u32) -> Result<String, Invalid> {
        self.strings
            .get(id as usize)
            .cloned()
            .ok_or(Invalid::Layout)
    }

    fn maybe(&self, id: u32) -> Result<Option<String>, Invalid> {
        match id {
            NONE => Ok(None),
            id => self.get(id).map(Some),
        }
    }

    /// The marker at record `at` of `section`, with its owner.
    fn marker(
        &self,
        frame: &Frame,
        section: usize,
        at: usize,
    ) -> Result<(String, Dynamic), Invalid> {
        let word = |k: usize| frame.word(section, at * MARKER + k);
        let singleton = match word(2) {
            0 => None,
            1 => Some(false),
            2 => Some(true),
            _ => return Err(Invalid::Layout),
        };
        let maker = Maker {
            by: self.get(word(1))?,
            singleton,
            shape: self.maybe(word(3))?,
            via: self.maybe(word(4))?,
            block: word(5) != 0,
        };
        let how = Dynamic {
            maker,
            path: self.get(word(6))?,
            line: word(7),
        };
        Ok((self.get(word(0))?, how))
    }
}

fn encode_mixins(mixins: &Mixins, key: &Key) -> Vec<u8> {
    let mut strings = Strings::new();
    let (mut edges, mut nesting) = (Vec::new(), Vec::new());
    let mut classes: Vec<&String> = mixins.keys().collect();
    classes.sort();
    for class in classes {
        for (how, target) in &mixins[class] {
            let start = offset(nesting.len());
            for scope in &target.nesting {
                nesting.push(strings.id(scope));
            }
            edges.extend([
                strings.id(class),
                strings.id(how.as_str()),
                strings.id(&target.name),
                start,
                offset(nesting.len()),
            ]);
        }
    }
    frame::encode(
        &MIXINS,
        key,
        &strings.bytes,
        &[&strings.offs, &edges, &nesting],
    )
}

fn parse_mixins(bytes: Bytes, key: &Key) -> Result<Mixins, Invalid> {
    let frame = Frame::parse(bytes, &MIXINS, key)?;
    let read = Read::of(&frame)?;
    if !frame.whole(EDGES, EDGE) {
        return Err(Invalid::Layout);
    }
    let mut mixins: Mixins = HashMap::new();
    for at in 0..frame.count(EDGES, EDGE) {
        let word = |k: usize| frame.word(EDGES, at * EDGE + k);
        let how = Relation::parse(&read.get(word(1))?).ok_or(Invalid::Layout)?;
        let (start, end) = (word(3) as usize, word(4) as usize);
        if start > end || end > frame.count(NESTING, 1) {
            return Err(Invalid::Layout);
        }
        let nesting = (start..end)
            .map(|i| read.get(frame.word(NESTING, i)))
            .collect::<Result<_, _>>()?;
        let target = Target {
            name: read.get(word(2))?,
            nesting,
        };
        mixins
            .entry(read.get(word(0))?)
            .or_default()
            .push((how, target));
    }
    Ok(mixins)
}

fn encode_markers(
    markers: &[(String, Dynamic)],
    by_owner: &HashMap<String, Vec<Dynamic>>,
    key: &Key,
) -> Vec<u8> {
    let mut strings = Strings::new();
    let mut listed = Vec::with_capacity(markers.len() * MARKER);
    for (owner, how) in markers {
        listed.extend(strings.marker(owner, how));
    }
    let mut placed = Vec::new();
    let mut owners: Vec<&String> = by_owner.keys().collect();
    owners.sort();
    for owner in owners {
        for how in &by_owner[owner] {
            placed.extend(strings.marker(owner, how));
        }
    }
    frame::encode(
        &MARKERS,
        key,
        &strings.bytes,
        &[&strings.offs, &listed, &placed],
    )
}

fn parse_markers(bytes: Bytes, key: &Key) -> Result<Kept, Invalid> {
    let frame = Frame::parse(bytes, &MARKERS, key)?;
    let read = Read::of(&frame)?;
    if !frame.whole(LISTED, MARKER) || !frame.whole(PLACED, MARKER) {
        return Err(Invalid::Layout);
    }
    let markers: Vec<(String, Dynamic)> = (0..frame.count(LISTED, MARKER))
        .map(|at| read.marker(&frame, LISTED, at))
        .collect::<Result<_, _>>()?;
    let mut by_owner: HashMap<String, Vec<Dynamic>> = HashMap::new();
    for at in 0..frame.count(PLACED, MARKER) {
        let (owner, how) = read.marker(&frame, PLACED, at)?;
        by_owner.entry(owner).or_default().push(how);
    }
    let placed = Placed {
        by_file: by_file(&markers),
        by_owner,
    };
    Ok(Kept {
        markers: markers.into(),
        placed,
    })
}

/// An offset in a file's layout. Past `u32` would be billions of strings.
fn offset(n: usize) -> u32 {
    u32::try_from(n).expect("a placements file fits u32 offsets")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::disallowed_methods, reason = "a test reads its own fixtures")]

    use super::super::Tree;
    use crate::store::Store;
    use std::collections::HashMap;
    use std::fmt::Write;
    use std::path::{Path, PathBuf};

    const ROOT: &str = "/repo";

    type Files = Vec<(String, String)>;

    /// A store in a fresh directory, so its trees keep files beside it.
    fn store(name: &str) -> (PathBuf, Store) {
        let dir = std::env::temp_dir().join(format!("trekr-placed-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("t.db")).unwrap();
        (dir, store)
    }

    /// The checkout's map becomes exactly `files`.
    fn index(store: &mut Store, files: &Files) {
        let mut map = crate::scan::Files::new();
        let mut facts = Vec::new();
        for (path, source) in files {
            let oid = crate::scan::hash_blob(source.as_bytes());
            map.insert(path.clone(), oid.clone());
            if !store.has_blob(&oid).unwrap() {
                facts.push((oid, crate::extract::extract(source.as_bytes())));
            }
        }
        store.write(ROOT, &map, facts, 0).unwrap();
    }

    /// Everything a tree places, as text two trees compare by: the macro
    /// mixins by class, every marker, and the markers placed by owner and
    /// by file, each list in its own order.
    fn placements(tree: &Tree) -> String {
        let mut out = String::new();
        let mut mixins: Vec<_> = tree.macro_mixins.iter().collect();
        mixins.sort_by(|a, b| a.0.cmp(b.0));
        for (class, edges) in mixins {
            for (how, target) in edges {
                let (name, nesting) = (&target.name, &target.nesting);
                writeln!(out, "mixin {class} {} {name} {nesting:?}", how.as_str()).unwrap();
            }
        }
        for (owner, how) in tree.markers().iter() {
            writeln!(out, "marker {owner} {how:?}").unwrap();
        }
        let placed = tree.placed();
        for (by, map) in [("owner", &placed.by_owner), ("file", &placed.by_file)] {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                for how in &map[key] {
                    writeln!(out, "by {by} {key} {how:?}").unwrap();
                }
            }
        }
        out
    }

    /// What every tree built over the store now places, checked against
    /// what any earlier state with the same stamp placed.
    struct Stamps {
        seen: HashMap<[u8; 20], (String, String)>,
        /// States whose stamp an earlier one had: the checks that prove
        /// anything.
        revisits: usize,
    }

    impl Stamps {
        fn new() -> Stamps {
            Stamps {
                seen: HashMap::new(),
                revisits: 0,
            }
        }

        /// This state's placements, after checking them against an earlier
        /// state's under the same stamp, and checking that a tree mapping
        /// the files the first kept places as one placing afresh does.
        fn check(&mut self, store: &Store, what: &str) -> String {
            let stamp = Tree::stamp(store, ROOT).unwrap();
            let placed = placements(&Tree::build(store, ROOT).unwrap());
            let mapped = Tree::build(store, ROOT).unwrap();
            assert!(mapped.kept_markers().is_some(), "{what}: kept");
            assert_eq!(placements(&mapped), placed, "{what}: mapped");
            let trees = super::super::files::dir(store).unwrap();
            for entry in std::fs::read_dir(&trees).unwrap().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".mixins") || name.ends_with(".markers") {
                    std::fs::remove_file(entry.path()).unwrap();
                }
            }
            let fresh = Tree::build(store, ROOT).unwrap();
            assert!(fresh.kept_markers().is_none());
            assert_eq!(placements(&fresh), placed, "{what}: fresh");
            match self.seen.get(&stamp) {
                Some((was, when)) => {
                    self.revisits += 1;
                    assert_eq!(
                        was, &placed,
                        "the stamp after {what} is the one after {when}, the placements are not"
                    );
                }
                None => {
                    self.seen.insert(stamp, (placed.clone(), what.to_string()));
                }
            }
            placed
        }
    }

    fn files(sources: &[(&str, &str)]) -> Files {
        sources
            .iter()
            .map(|(path, source)| (path.to_string(), source.to_string()))
            .collect()
    }

    fn edit(files: &mut Files, path: &str, from: &str, to: &str) {
        let (_, source) = files.iter_mut().find(|(p, _)| p == path).unwrap();
        assert!(source.contains(from), "{path} has no {from:?}");
        *source = source.replacen(from, to, 1);
    }

    const MACROS: &str = "module Macros\n  def add_reader(name)\n    define_method(name) { }\n  end\n\n  def add_helper(name)\n    class_eval \"def #{name}_helper; end\"\n  end\n\n  def method_missing(name, *args)\n    target.send(name, *args)\n  end\nend\n";
    const BASE: &str = "class Base\n  extend Macros\n\n  def self.delegate_all\n    include Delegation\n  end\nend\n\nmodule Delegation\nend\n\nmodule Other\nend\n";
    const WIDGET: &str = "class Widget < Base\n  add_reader :color\n  add_helper :shiny\n  delegate_all\n\n  def paint\n    color\n  end\nend\n";

    /// Each edit that moves a placement moves the stamp: a macro's body, a
    /// file that calls it, what its caller's lookup lands on, the constant a
    /// caller's superclass resolves to, the marker's file and its shape, a
    /// macro swapped in place, and a branch switched away and back. An edit
    /// that moves no placement fact leaves both.
    #[test]
    fn a_placement_moves_only_with_the_stamp() {
        let (dir, mut store) = store("edits");
        let mut stamps = Stamps::new();
        let mut now = files(&[
            ("macros.rb", MACROS),
            ("base.rb", BASE),
            ("widget.rb", WIDGET),
        ]);
        index(&mut store, &now);
        let mut placed = stamps.check(&store, "the first index");
        assert!(
            placed.contains("mixin Widget include Delegation"),
            "{placed}"
        );
        assert!(placed.contains("by owner Widget"), "{placed}");
        let start = now.clone();

        let edits: &[(&str, &str, &str, &str)] = &[
            (
                "the macro's body",
                "base.rb",
                "include Delegation",
                "include Other",
            ),
            (
                "a caller dropping it",
                "widget.rb",
                "  delegate_all\n",
                "\n",
            ),
            (
                "a caller calling it again",
                "widget.rb",
                "  add_helper :shiny\n\n",
                "  add_helper :shiny\n  delegate_all\n",
            ),
            (
                "the marker's shape",
                "macros.rb",
                "define_method(name)",
                "define_method(\"#{name}?\")",
            ),
            (
                "the superclass naming another Base",
                "widget.rb",
                "class Widget < Base\n",
                "module Shop\n  class Base\n  end\nend\n\nclass Widget < Shop::Base\n",
            ),
            (
                "the superclass named back",
                "widget.rb",
                "Widget < Shop::Base",
                "Widget < ::Base",
            ),
            (
                "a macro swapped in place",
                "widget.rb",
                "add_reader :color",
                "add_helper :color",
            ),
            (
                "a nearer class method of its name",
                "widget.rb",
                "class Widget < ::Base\n",
                "class Middle < Base\n  def self.delegate_all\n  end\nend\n\nclass Widget < Middle\n",
            ),
        ];
        for (what, path, from, to) in edits {
            edit(&mut now, path, from, to);
            index(&mut store, &now);
            let moved = stamps.check(&store, what);
            assert_ne!(moved, placed, "{what} moves a placement");
            placed = moved;
        }

        // The marker's file, moved: every marker in it now says so.
        let (path, _) = now.iter_mut().find(|(p, _)| p == "macros.rb").unwrap();
        *path = "lib/macros.rb".to_string();
        index(&mut store, &now);
        let moved = stamps.check(&store, "the marker's file moved");
        assert_ne!(moved, placed);

        // A call in a method body is no placement fact.
        edit(&mut now, "widget.rb", "    color\n", "    colour\n");
        index(&mut store, &now);
        assert_eq!(stamps.check(&store, "a call in a method body"), moved);

        // Away to another branch, and back.
        index(&mut store, &files(&[("other.rb", "class Other\nend\n")]));
        stamps.check(&store, "another branch");
        index(&mut store, &start);
        stamps.check(&store, "the first branch again");
        assert!(stamps.revisits >= 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    const TRACKED: &str = "module Macros\n  def acts_as_tracked\n    include Tracked\n  end\n\n  def add_reader(name)\n    define_method(name) { }\n  end\nend\n\nmodule Tracked\nend\n\nclass Record\n  extend Macros\nend\n";

    /// The two states the tests below move between: `Item` calling no
    /// macro, and calling both.
    fn item(calls: bool) -> Files {
        let body = match calls {
            true => "class Item < Record\n  acts_as_tracked\n  add_reader :color\nend\n",
            false => "class Item < Record\nend\n",
        };
        files(&[("macros.rb", TRACKED), ("item.rb", body)])
    }

    /// What a tree placed afresh over the store as it is now.
    fn fresh(store: &Store) -> String {
        let trees = super::super::files::dir(store).unwrap();
        for entry in std::fs::read_dir(&trees).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if [".mixins", ".markers", ".tree"]
                .iter()
                .any(|kind| name.ends_with(kind))
            {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
        placements(&Tree::build(store, ROOT).unwrap())
    }

    /// An index that commits another state once a tree build has read its
    /// keys leaves nothing under them: neither the snapshot nor the mixins
    /// placed from the new state.
    #[test]
    fn a_tree_read_across_a_commit_keeps_nothing() {
        let (dir, mut store) = store("across-build");
        index(&mut store, &item(false));
        let db = store.path().unwrap().to_path_buf();
        super::super::AFTER_KEY.set(Some(Box::new(move || {
            let mut other = Store::open(&db).unwrap();
            let mut now = item(true);
            now.push(("gadget.rb".to_string(), "class Gadget\nend\n".to_string()));
            index(&mut other, &now);
        })));
        let across = Tree::build(&store, ROOT).unwrap();
        assert!(across.is_known("Gadget"), "read the committed state");
        assert!(placements(&across).contains("mixin Item"));
        index(&mut store, &item(false));
        let back = Tree::build(&store, ROOT).unwrap();
        assert!(
            !back.is_known("Gadget"),
            "no snapshot kept under the first key"
        );
        assert_eq!(placements(&back), fresh(&store), "no mixins kept under it");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Markers placed after an index commits another state are not kept
    /// under the tree's stamp.
    #[test]
    fn markers_placed_across_a_commit_are_not_kept() {
        let (dir, mut store) = store("across-markers");
        index(&mut store, &item(false));
        let tree = Tree::build(&store, ROOT).unwrap();
        index(&mut store, &item(true));
        assert!(
            placements(&tree).contains("by owner Item"),
            "placed from the new state"
        );
        index(&mut store, &item(false));
        let back = Tree::build(&store, ROOT).unwrap();
        assert!(back.kept_markers().is_none());
        assert_eq!(placements(&back), fresh(&store));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Markers placed from a read that failed answer that query and are
    /// kept for none.
    #[test]
    fn markers_placed_from_a_failed_read_are_not_kept() {
        let (dir, mut store) = store("failed");
        index(&mut store, &item(true));
        let tree = Tree::build(&store, ROOT).unwrap();
        super::super::FAILING_READS.set(true);
        let failed = placements(&tree);
        super::super::FAILING_READS.set(false);
        assert!(!failed.contains("marker"), "{failed}");
        let next = Tree::build(&store, ROOT).unwrap();
        assert!(next.kept_markers().is_none());
        assert!(placements(&next).contains("by owner Item"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The key reads every source of the tree and of core, so a build whose
    /// placing code differs never maps another's file.
    #[test]
    fn the_key_reads_every_tree_and_core_source() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        for dir in ["tree", "core"] {
            for entry in std::fs::read_dir(src.join(dir)).unwrap().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".rs") || name.ends_with(".rb") {
                    found.push(format!("{dir}/{name}"));
                }
            }
        }
        found.sort();
        let mut listed: Vec<String> = super::SOURCES.iter().map(|(p, _)| p.to_string()).collect();
        listed.sort();
        assert_eq!(listed, found);
    }

    /// A seeded xorshift: the same seed edits the same lines.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n.max(1) as u64) as usize
        }
    }

    /// Words that make a line a placement fact, likelier to be edited.
    const PLACING: &[&str] = &[
        "define_method",
        "class_eval",
        "module_eval",
        "instance_eval",
        "method_missing",
        "def self.",
        "include",
        "extend",
        "prepend",
        "class ",
        "module ",
    ];

    /// A line that may be a placement fact: one of `PLACING`, or what reads
    /// as a call a body makes on itself (`add_reader :color`).
    fn placing(line: &str) -> bool {
        let first = line
            .trim_start()
            .split([' ', '('])
            .next()
            .unwrap_or_default();
        let call = first.starts_with(|c: char| c.is_ascii_lowercase())
            && first.chars().all(|c| c.is_alphanumeric() || c == '_')
            && !matches!(
                first,
                "def" | "end" | "if" | "unless" | "do" | "else" | "return"
            );
        call || PLACING.iter().any(|word| line.contains(word))
    }

    /// One random edit of the kinds that move placements or should not:
    /// drop, copy or move a line, swap a word for another the files use,
    /// rename a file, or append a comment. What it did, for a failure.
    fn mutate(files: &mut Files, rng: &mut Rng, words: &Words) -> String {
        let at = rng.below(files.len());
        let mut lines: Vec<String> = files[at].1.lines().map(str::to_string).collect();
        let line = {
            let wanted: Vec<usize> = (0..lines.len()).filter(|&i| placing(&lines[i])).collect();
            match (wanted.is_empty(), rng.below(2)) {
                (false, 0) => wanted[rng.below(wanted.len())],
                _ => rng.below(lines.len()),
            }
        };
        let path = files[at].0.clone();
        let what = match (rng.below(6), lines.is_empty()) {
            (0, false) => format!("{path}:{} dropped", line + 1),
            (1, false) => {
                lines.insert(line, lines[line].clone());
                format!("{path}:{} copied", line + 1)
            }
            (2, false) if files.len() > 1 => {
                let moved = lines.remove(line);
                let to = (at + 1 + rng.below(files.len() - 1)) % files.len();
                let mut there: Vec<String> = files[to].1.lines().map(str::to_string).collect();
                let into = rng.below(there.len() + 1);
                there.insert(into, moved);
                files[to].1 = there.join("\n") + "\n";
                format!("{path}:{} moved to {}:{}", line + 1, files[to].0, into + 1)
            }
            (3, false) if !words.all.is_empty() => {
                let old: Vec<String> = lines[line]
                    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .filter(|w| !w.is_empty())
                    .map(str::to_string)
                    .collect();
                // Half the time a call's name for another's: a macro
                // swapped in place.
                let (pick, from) = match rng.below(2) {
                    0 if !words.heads.is_empty() => (0, &words.heads),
                    _ => (rng.below(old.len()), &words.all),
                };
                let Some(old) = old.get(pick) else {
                    return format!("{path}:{} left", line + 1);
                };
                let (from, to) = (old, &from[rng.below(from.len())]);
                let swapped = lines[line].replacen(from.as_str(), to, 1);
                lines[line] = swapped;
                format!("{path}:{} {from} → {to}", line + 1)
            }
            (4, _) => {
                files[at].0 = format!("moved/{path}");
                return format!("{path} renamed");
            }
            _ => {
                lines.push("# touched".to_string());
                format!("{path} commented")
            }
        };
        if what.ends_with("dropped") {
            lines.remove(line);
        }
        files[at].1 = lines.join("\n") + "\n";
        what
    }

    /// The words a case's files use, and the first word of each line that
    /// reads as a call: what an edit swaps in.
    struct Words {
        all: Vec<String>,
        heads: Vec<String>,
    }

    impl Words {
        fn of(files: &Files) -> Words {
            let mut all = Vec::new();
            let mut heads = Vec::new();
            for (_, source) in files {
                for line in source.lines() {
                    let mut words = line
                        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .filter(|w| w.len() > 2);
                    if placing(line)
                        && let Some(head) = line.trim_start().split([' ', '(']).next()
                    {
                        heads.push(head.to_string());
                    }
                    all.extend(words.by_ref().map(str::to_string));
                }
            }
            for list in [&mut all, &mut heads] {
                list.sort();
                list.dedup();
            }
            Words { all, heads }
        }
    }

    fn ruby_files(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                ruby_files(&path, found);
            } else if path.extension().is_some_and(|ext| ext == "rb") {
                found.push(path);
            }
        }
    }

    /// Random edits of the testbed's cases that place markers or mixins,
    /// and of each directory under `TREKR_PLACED_ORACLE` (colon-separated)
    /// taken as one case: no two states under one stamp place differently.
    /// `TREKR_PLACED_STEPS` sets the edits per case, and a run that sets it
    /// takes every such case rather than a sample.
    #[test]
    fn random_edits_place_by_the_stamp() {
        let testbed = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testbed");
        let mut cases: Vec<PathBuf> = std::fs::read_dir(&testbed)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        cases.sort();
        let steps: Option<usize> = std::env::var("TREKR_PLACED_STEPS")
            .ok()
            .map(|n| n.parse().unwrap());
        let oracle = std::env::var("TREKR_PLACED_ORACLE").unwrap_or_default();
        let extra: Vec<PathBuf> = oracle
            .split(':')
            .filter(|root| !root.is_empty())
            .map(PathBuf::from)
            .collect();
        let seed = std::env::var("TREKR_PLACED_SEED").map_or(1, |n| n.parse().unwrap());
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ seed);
        let mut revisits = 0;
        let mut checked = 0;
        for (n, case) in cases.iter().chain(&extra).enumerate() {
            let mut paths = Vec::new();
            ruby_files(case, &mut paths);
            let mut now: Files = paths
                .iter()
                .filter_map(|path| {
                    let source = crate::scan::read_text(path).ok()?;
                    let relative = path.strip_prefix(case).ok()?.to_string_lossy();
                    Some((relative.into_owned(), source))
                })
                .collect();
            now.sort();
            let places = now.iter().any(|(_, source)| {
                [
                    "define_method",
                    "class_eval",
                    "module_eval",
                    "method_missing",
                    "def self.",
                ]
                .iter()
                .any(|word| source.contains(word))
            });
            // The gate's run: every fourth case that places anything.
            if now.is_empty() || !places || (steps.is_none() && n % 4 != 0 && n < cases.len()) {
                continue;
            }
            checked += 1;
            let words = Words::of(&now);
            let (dir, mut store) = store(&format!("random-{n}"));
            let mut stamps = Stamps::new();
            let mut history = vec![now.clone()];
            index(&mut store, &now);
            stamps.check(&store, &format!("{} as written", case.display()));
            let mut done = Vec::new();
            for _ in 0..steps.unwrap_or(12) {
                let what = match rng.below(8) {
                    // A branch switched back to an earlier state.
                    0 => {
                        now = history[rng.below(history.len())].clone();
                        "a branch switched back".to_string()
                    }
                    _ => mutate(&mut now, &mut rng, &words),
                };
                done.push(what);
                history.push(now.clone());
                index(&mut store, &now);
                stamps.check(&store, &format!("{}: {}", case.display(), done.join("; ")));
            }
            revisits += stamps.revisits;
            let _ = std::fs::remove_dir_all(dir);
        }
        assert!(checked > 20, "checked {checked} cases");
        assert!(revisits > checked, "{revisits} states revisited a stamp");
    }
}
