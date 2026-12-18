//! Which classes hold a module, and on which side (DEC-903).
//!
//! `self` in a module's method is whatever runs it: an instance of each
//! class whose ancestors hold the module, and each class whose class side
//! does — an `extend`, a concern's `ClassMethods`. The two halves are
//! indexed apart, so a caller asking only for includers pays for no class
//! side.
//!
//! Each half is laid out flat and kept beside the tree snapshot, under a key
//! over everything it is built from: the snapshot, the macro mixins this
//! tree placed, and this file. A process maps the one an earlier process
//! built, and no edit can leave it answering for other inputs (DEC-922).

use super::files::Beside;
use super::frame::{self, Bytes, Frame, Invalid, Key};
use super::snapshot::Snapshot;
use super::{Fqn, Names, SideWalks, Tree, public_name};
use sha1::{Digest, Sha1};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// Bumped whenever the layout below changes shape.
const FORMAT: u32 = 1;
const KIND: frame::Kind = frame::Kind {
    magic: b"trekrhld",
    format: FORMAT,
    sections: 6,
};
// Section 0 is the modules' names, sorted.
/// Where each module's name starts, and one past the last.
const NAME_OFFS: usize = 1;
/// Where each module's holders start in `HOLDERS`, and one past the last.
const HOLDER_OFFS: usize = 2;
/// Snapshot name ids, ascending per module.
const HOLDERS: usize = 3;
/// The modules every class holds, by position, listed nowhere else.
const EVERY: usize = 4;
/// Every class's snapshot name id, ascending.
const CLASSES: usize = 5;

/// A module's holders on one side: its instances', or its class's.
#[derive(Clone, Copy)]
pub(super) enum Side {
    Instance,
    Class,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Side::Instance => "includers",
            Side::Class => "extenders",
        }
    }
}

/// One side's index: every module some class holds on it, sorted by name,
/// each with the snapshot name ids of its holders, ascending. A module
/// every class holds is listed with none, and answers with all of them.
pub(super) struct Held {
    frame: Frame,
}

impl Held {
    fn parse(bytes: Bytes, key: &Key) -> Result<Held, Invalid> {
        let frame = Frame::parse(bytes, &KIND, key)?;
        let offsets = frame.count(NAME_OFFS, 1);
        if offsets == 0
            || frame.count(HOLDER_OFFS, 1) != offsets
            || frame.word(HOLDER_OFFS, offsets - 1) as usize != frame.count(HOLDERS, 1)
        {
            return Err(Invalid::Layout);
        }
        Ok(Held { frame })
    }

    fn modules(&self) -> usize {
        self.frame.count(NAME_OFFS, 1) - 1
    }

    fn module(&self, at: usize) -> &[u8] {
        self.frame.raw(
            self.frame.word(NAME_OFFS, at),
            self.frame.word(NAME_OFFS, at + 1),
        )
    }

    fn position(&self, module: &str) -> Option<usize> {
        let (mut low, mut high) = (0, self.modules());
        while low < high {
            let mid = low + (high - low) / 2;
            match self.module(mid).cmp(module.as_bytes()) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid,
                std::cmp::Ordering::Equal => return Some(mid),
            }
        }
        None
    }

    fn of(&self, module: &str, names: &Snapshot) -> Vec<String> {
        let Some(at) = self.position(module) else {
            return Vec::new();
        };
        let f = &self.frame;
        let every = (0..f.count(EVERY, 1)).any(|i| f.word(EVERY, i) as usize == at);
        let (section, ids) = match every {
            true => (CLASSES, 0..f.count(CLASSES, 1)),
            false => (
                HOLDERS,
                f.word(HOLDER_OFFS, at) as usize..f.word(HOLDER_OFFS, at + 1) as usize,
            ),
        };
        ids.map(|i| names.fqn_of(f.word(section, i)).to_string())
            .collect()
    }
}

impl Tree {
    /// Each class that holds this module, with the side it holds it on:
    /// `false` for its instances, `true` for the class itself. Includers
    /// first, then extenders, each in name order.
    pub(crate) fn holders_of(&self, module: &str) -> Vec<(String, bool)> {
        let mut held: Vec<(String, bool)> = self
            .includers_of(module)
            .into_iter()
            .map(|class| (class, false))
            .collect();
        held.extend(self.extenders_of(module).into_iter().map(|c| (c, true)));
        held
    }

    /// The classes that mix in this module, directly or through another
    /// module: `holders_of`'s instance side.
    ///
    /// A module is never the receiver of a call written inside it — whatever
    /// includes it is. When the index knows exactly which class that is, the
    /// call has a determinate receiver after all, and this is how to find it.
    pub(crate) fn includers_of(&self, module: &str) -> Vec<String> {
        self.includers
            .get_or_init(|| {
                self.held(Side::Instance, Vec::new(), &|class| {
                    self.ancestors(class)
                        .chain
                        .iter()
                        .filter(|a| a.as_str() != class)
                        .cloned()
                        .collect()
                })
            })
            .of(module, self.snapshot())
    }

    /// The classes whose class side holds this module: `holders_of`'s
    /// class side.
    ///
    /// Each class side is walked and dropped, not memoized as a lookup's
    /// is: the index would hold them all. The walks share what each class
    /// brings, since every subclass passes it. Class's ancestry is the tail
    /// of every class's side, so it is not listed per class.
    fn extenders_of(&self, module: &str) -> Vec<String> {
        self.extenders
            .get_or_init(|| {
                let every = self.ancestors("Class").chain.clone();
                let walks = RefCell::new(SideWalks::new(false, self.names.len()));
                self.held(Side::Class, every, &|class| {
                    self.class_side_in(class, &mut walks.borrow_mut())
                        .into_iter()
                        .filter(|(_, singleton)| !singleton)
                        .map(|(module, _)| module)
                        .collect()
                })
            })
            .of(module, self.snapshot())
    }

    /// Does one of these classes, on its side, have `other` — an owner and
    /// its side — ahead of `landing`, the owner a lookup from `self` found
    /// (or anywhere, when it found none)? A call on `self` in a module then
    /// runs on an object where Ruby finds `other`'s method first, though the
    /// module's own chain never names it. Behind the landing, it is shadowed.
    pub(crate) fn reaches_ahead(
        &self,
        holders: &[(String, bool)],
        other: (&str, bool),
        landing: Option<(&str, bool)>,
    ) -> bool {
        holders.iter().any(|(class, singleton)| {
            let chain = self.chain_for(class, *singleton, false);
            let at = |(name, side): (&str, bool)| {
                chain
                    .iter()
                    .position(|(a, s)| s == side && public_name(a) == public_name(name))
            };
            match (at(other), landing.map(at)) {
                (Some(other), Some(Some(landing))) => other < landing,
                (Some(_), _) => true,
                (None, _) => false,
            }
        })
    }

    /// One side's index: mapped from beside the snapshot when a file there
    /// answers to its key, built and kept there otherwise.
    fn held(&self, side: Side, every: Vec<Fqn>, holds: &dyn Fn(&str) -> Vec<Fqn>) -> Held {
        let key = self.held_key(side);
        let build = || self.lay_out(every, holds, &key);
        match &self.beside {
            Some(beside) => beside.derived(side.name(), &key, Held::parse, build),
            None => {
                Held::parse(Bytes::Owned(build()), &key).expect("an index just laid out parses")
            }
        }
    }

    /// Everything one side's index is a function of: the snapshot (whose key
    /// carries the tree's code), the macro mixins placed on it, which read
    /// methods and body calls no snapshot key covers, and this file.
    fn held_key(&self, side: Side) -> Key {
        let mut hash = Sha1::new();
        let mut eat = |bytes: &[u8]| {
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        eat(b"trekr holders");
        eat(&FORMAT.to_le_bytes());
        eat(side.name().as_bytes());
        eat(include_str!("holders.rs").as_bytes());
        eat(self.beside.as_ref().map(Beside::tree).unwrap_or(&[0; 20]));
        let mut owners: Vec<&String> = self.macro_mixins.keys().collect();
        owners.sort();
        for owner in owners {
            eat(owner.as_bytes());
            let edges = &self.macro_mixins[owner];
            eat(&(edges.len() as u64).to_le_bytes());
            for (how, target) in edges {
                eat(how.as_str().as_bytes());
                eat(target.name.as_bytes());
                eat(&(target.nesting.len() as u64).to_le_bytes());
                for scope in &target.nesting {
                    eat(scope.as_bytes());
                }
            }
        }
        hash.finalize().into()
    }

    /// Every class, indexed by each module `holds` says it holds, laid out
    /// flat. Only classes: resolving a module receiver to another module
    /// would just move the problem.
    ///
    /// `every` names modules expected on every class's side, which go
    /// unlisted. Should a class lack one, the index is built again listing
    /// all, so the expectation saves space and never changes an answer.
    fn lay_out(&self, every: Vec<Fqn>, holds: &dyn Fn(&str) -> Vec<Fqn>, key: &Key) -> Vec<u8> {
        let classes: Vec<(u32, &str)> = self
            .snapshot()
            .names()
            .filter(|name| name.kind() == "class")
            .map(|name| (name.id(), name.fqn()))
            .collect();
        let every: HashSet<Fqn> = every.into_iter().collect();
        let mut by_module: HashMap<Fqn, Vec<u32>> = HashMap::new();
        let mut found: HashSet<&Fqn> = HashSet::new();
        for &(id, class) in &classes {
            found.clear();
            for module in holds(class) {
                match every.get(&module) {
                    Some(shared) => _ = found.insert(shared),
                    None => by_module.entry(module).or_default().push(id),
                }
            }
            if found.len() < every.len() {
                return self.lay_out(Vec::new(), holds, key);
            }
        }
        // In class order already; a module both included and prepended is
        // in a chain twice.
        for ids in by_module.values_mut() {
            ids.dedup();
        }
        let mut modules: Vec<(&str, Option<&Vec<u32>>)> = by_module
            .iter()
            .map(|(module, ids)| (module.as_str(), Some(ids)))
            .chain(every.iter().map(|module| (module.as_str(), None)))
            .collect();
        modules.sort_unstable_by(|a, b| a.0.cmp(b.0));
        let mut names = Vec::new();
        let (mut name_offs, mut holder_offs) = (vec![0], vec![0]);
        let (mut holders, mut listed_nowhere) = (Vec::new(), Vec::new());
        for (at, (module, ids)) in modules.into_iter().enumerate() {
            names.extend_from_slice(module.as_bytes());
            name_offs.push(offset(names.len()));
            match ids {
                Some(ids) => holders.extend(ids),
                None => listed_nowhere.push(offset(at)),
            }
            holder_offs.push(offset(holders.len()));
        }
        let ids: Vec<u32> = classes.iter().map(|&(id, _)| id).collect();
        frame::encode(
            &KIND,
            key,
            &names,
            &[&name_offs, &holder_offs, &holders, &listed_nowhere, &ids],
        )
    }

    /// The namespace, laid out: only an assembled tree is asked who holds a
    /// module.
    fn snapshot(&self) -> &Snapshot {
        match &self.names {
            Names::Frozen(snapshot) => snapshot,
            Names::Building(_) => unreachable!("holders are asked of an assembled tree"),
        }
    }
}

/// An offset in the index's layout. Past `u32` would be billions of
/// entries, well past any namespace measured.
fn offset(n: usize) -> u32 {
    u32::try_from(n).expect("a holders index fits u32 offsets")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::disallowed_methods, reason = "a test reads its own fixtures")]

    use super::*;
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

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

    // `class_side` and `superclass_chain` as they were before a walk of
    // every class's side shared its work (DEC-903), the oracle for both.
    fn old_class_side(tree: &Tree, fqn: &str, as_self: bool) -> Vec<(Fqn, bool)> {
        let instances = |module: &str| -> Vec<(Fqn, bool)> {
            let ancestry = tree.ancestors(module);
            ancestry.chain.iter().map(|a| (a.clone(), false)).collect()
        };
        let mut classes = old_superclass_chain(tree, fqn);
        // `Foo.singleton_class.ancestors` does not stop at the superclass
        // walk: it continues into Class, Module, Object, Kernel, BasicObject as
        // ordinary instance methods. That tail is how `Foo.new` finds
        // `Class#new` and a class body's `prepend` finds `Module#prepend`.
        let mut chain = match tree.kind_of(fqn) {
            Some("class") => {
                let root = classes.last().expect("a class is in its own chain");
                if tree.inherits_object(root, tree.names.get(root)) {
                    classes.push(super::super::OBJECT.to_string());
                }
                instances("Class")
            }
            // A module has no singleton superclass chain of its own.
            Some("module") => instances("Module"),
            _ => Vec::new(),
        };
        // A class's side goes ahead of its superclass's, and an `extend` of
        // what that has already is a no-op, as an `include` is (`linearize`).
        for class in classes.iter().rev() {
            let parent = chain;
            let mut prepends = Vec::new();
            let prepended = tree
                .names
                .get(class)
                .map(super::super::EntryRef::singleton_prepends);
            for target in prepended.unwrap_or_default() {
                if let Some(module) = tree.resolve_lexical(target.name, &target.nesting) {
                    super::super::mix_in(
                        &mut prepends,
                        instances(&tree.namespace_of(&module)),
                        &[],
                        &[],
                    );
                }
            }
            let mut extends = Vec::new();
            for (kind, module) in tree.class_mixins(class, as_self) {
                let ids = tree.own_chain(&module);
                let ids = ids.into_iter().map(|id| (id, false)).collect();
                match kind {
                    super::super::MixinKind::Prepend => {
                        super::super::mix_in(&mut prepends, ids, &[], &[])
                    }
                    super::super::MixinKind::Include => {
                        super::super::mix_in(&mut extends, ids, &prepends, &parent)
                    }
                }
            }
            chain = prepends;
            chain.push((Fqn::from(class.as_str()), true));
            chain.extend(extends);
            chain.extend(parent);
        }
        chain
    }

    fn old_superclass_chain(tree: &Tree, fqn: &str) -> Vec<String> {
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        let mut current = fqn.to_string();
        while seen.insert(current.clone()) {
            chain.push(current.clone());
            let Some(superclass) = tree
                .names
                .get(&current)
                .and_then(super::super::EntryRef::superclass)
            else {
                break;
            };
            // `linearize`'s rule for the link, restated (DEC-560).
            if !tree.conflicting_superclasses(&current).is_empty()
                || tree.resolves_to(&superclass, &current)
            {
                break;
            }
            let Some(next) = tree
                .superclass_of(&current, &superclass)
                .filter(|found| tree.kind_of(found) != Some("module"))
            else {
                break;
            };
            current = next;
        }
        chain
    }

    /// Each module's holders, by name, as `holds` gives each class's side:
    /// the index without its layout.
    fn naive(tree: &Tree, holds: impl Fn(&str) -> Vec<Fqn>) -> BTreeMap<String, Vec<String>> {
        let mut classes = Vec::new();
        tree.names.for_each(|fqn, entry| {
            if entry.kind() == "class" {
                classes.push(fqn.to_string());
            }
        });
        classes.sort();
        let mut by_module: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for class in classes {
            for module in holds(&class) {
                let held = by_module.entry(module.to_string()).or_default();
                if held.last() != Some(&class) {
                    held.push(class.clone());
                }
            }
        }
        by_module
    }

    /// What `held` answers for each module the naive index or its own lists
    /// name: equal, module for module. How many it checked.
    fn matches(
        case: &Path,
        held: &Held,
        tree: &Tree,
        naive: &BTreeMap<String, Vec<String>>,
        asked: impl Fn(&str) -> Vec<String>,
    ) -> usize {
        let mut modules: Vec<String> = naive.keys().cloned().collect();
        for at in 0..held.modules() {
            modules.push(String::from_utf8(held.module(at).to_vec()).unwrap());
        }
        for module in &modules {
            let want = naive.get(module).cloned().unwrap_or_default();
            assert_eq!(asked(module), want, "{} {module}", case.display());
            assert_eq!(held.of(module, tree.snapshot()), want);
        }
        modules.len()
    }

    /// Every class side, walked alone or after others, is what it was; and the
    /// extenders index, laid out and read back, answers for every module what
    /// each class's own side says, as the includers index does each class's
    /// ancestors: on every testbed case, and on each directory under
    /// `TREKR_HOLDERS_ORACLE` (colon-separated roots) taken as a case.
    #[test]
    fn extenders_match_each_class_sides_lookup_chain() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testbed");
        let mut cases: Vec<PathBuf> = std::fs::read_dir(&root)
            .expect("the testbed")
            .flatten()
            .map(|entry| entry.path())
            .collect();
        for extra in std::env::var("TREKR_HOLDERS_ORACLE")
            .unwrap_or_default()
            .split(':')
        {
            if !extra.is_empty() {
                let dirs = std::fs::read_dir(extra).expect("an oracle root");
                cases.extend(dirs.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
            }
        }
        cases.sort();
        let mut modules_checked = 0;
        for case in cases {
            let mut paths = Vec::new();
            ruby_files(&case, &mut paths);
            let sources: Vec<(String, String)> = paths
                .iter()
                .filter_map(|path| {
                    let source = std::fs::read_to_string(path).ok()?;
                    if crate::extract::extract(source.as_bytes()).parse_errors > 0 {
                        return None;
                    }
                    let (d, e, m) = super::super::rows_from("x.rb", &source);
                    let usable = !(d.is_empty() && e.is_empty() && m.is_empty());
                    usable.then(|| (path.to_string_lossy().into_owned(), source))
                })
                .collect();
            let sources: Vec<(&str, &str)> = sources
                .iter()
                .map(|(path, source)| (path.as_str(), source.as_str()))
                .collect();
            let tree = super::super::for_test(&sources);
            let old = naive(&tree, |class| {
                old_class_side(&tree, class, false)
                    .into_iter()
                    .filter(|(_, singleton)| !singleton)
                    .map(|(module, _)| module)
                    .collect()
            });
            tree.extenders_of("");
            let new = tree.extenders.get().expect("built");
            let mut owners = Vec::new();
            tree.names.for_each(|fqn, entry| {
                if matches!(entry.kind(), "class" | "module") {
                    owners.push(fqn.to_string());
                }
            });
            let mut walks = SideWalks::new(true, 0);
            for owner in &owners {
                for as_self in [false, true] {
                    let alone = tree.class_side(owner, as_self);
                    assert_eq!(old_class_side(&tree, owner, as_self), alone, "{owner}");
                    if as_self {
                        assert_eq!(tree.class_side_in(owner, &mut walks), alone, "{owner}");
                    }
                }
            }
            assert!(
                new.frame.count(EVERY, 1) > 0,
                "{}: Class's ancestry listed",
                case.display()
            );
            modules_checked += matches(&case, new, &tree, &old, |m| tree.extenders_of(m));
            // The instance side, against each class's ancestors.
            let ancestors = naive(&tree, |class| {
                let chain = tree.ancestors(class).chain.clone();
                chain.into_iter().filter(|a| a.as_str() != class).collect()
            });
            tree.includers_of("");
            let new = tree.includers.get().expect("built");
            matches(&case, new, &tree, &ancestors, |m| tree.includers_of(m));
        }
        assert!(modules_checked > 1000, "checked {modules_checked}");
    }
}
