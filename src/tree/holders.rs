//! Which classes hold a module, and on which side (DEC-903).
//!
//! `self` in a module's method is whatever runs it: an instance of each
//! class whose ancestors hold the module, and each class whose class side
//! does — an `extend`, a concern's `ClassMethods`. The two halves are
//! indexed apart, so a caller asking only for includers pays for no class
//! side.
//!
//! Each half is laid out flat and kept beside the tree snapshot, under a key
//! over everything it is built from: the snapshot, whose key holds the code,
//! and the macro mixins this tree placed. A process maps the one an earlier process
//! built, and no edit can leave it answering for other inputs (DEC-922).

use super::files::{Beside, Derived};
use super::frame::{self, Bytes, Frame, Invalid, Key};
use super::snapshot::Snapshot;
use super::{Fqn, Names, SideWalks, Tree, public_name};
use sha1::{Digest, Sha1};
use std::cell::RefCell;
use std::collections::HashMap;

/// Bumped whenever the layout below changes shape.
const FORMAT: u32 = 2;
const KIND: frame::Kind = frame::Kind {
    magic: b"trekrhld",
    format: FORMAT,
    sections: 6,
};
// Sections 0 and 1 are the modules' names, sorted: the frame's strings.
/// Where each module's holders start in `HOLDERS`, and one past the last.
const HOLDER_OFFS: usize = 2;
/// Snapshot name ids, ascending per module.
const HOLDERS: usize = 3;
/// The modules, by position, whose ids in `HOLDERS` are the classes that do
/// not hold them, ascending.
const COMPLEMENT: usize = 4;
/// Every class's snapshot name id, ascending.
const CLASSES: usize = 5;

/// A module's holders on one side: its instances', or its class's.
#[derive(Clone, Copy)]
pub(super) enum Side {
    Instance,
    Class,
}

impl Side {
    fn kind(self) -> Derived {
        match self {
            Side::Instance => Derived::Includers,
            Side::Class => Derived::Extenders,
        }
    }
}

/// One side's index: every module some class holds on it, sorted by name,
/// each with the snapshot name ids of its holders, ascending — or, when
/// fewer, of the classes that do not hold it.
pub(super) struct Held {
    frame: Frame,
}

impl Held {
    fn parse(bytes: Bytes, key: &Key) -> Result<Held, Invalid> {
        let frame = Frame::parse(bytes, &KIND, key)?;
        if frame.count(HOLDER_OFFS, 1) != frame.strings() + 1
            || !frame.ascending(HOLDER_OFFS, frame.count(HOLDERS, 1))
        {
            return Err(Invalid::Layout);
        }
        Ok(Held { frame })
    }

    fn modules(&self) -> usize {
        self.frame.strings()
    }

    fn module(&self, at: usize) -> &[u8] {
        self.frame
            .string(at)
            .expect("a module's position is one of its strings")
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
        let listed = f.word(HOLDER_OFFS, at) as usize..f.word(HOLDER_OFFS, at + 1) as usize;
        let mut listed = listed.map(|i| f.word(HOLDERS, i)).peekable();
        let ids: Vec<u32> = match self.complemented(at) {
            false => listed.collect(),
            // Both ascending: skip each class the list names.
            true => (0..f.count(CLASSES, 1))
                .map(|i| f.word(CLASSES, i))
                .filter(|&id| listed.next_if_eq(&id).is_none())
                .collect(),
        };
        ids.into_iter()
            .map(|id| names.fqn_of(id).to_string())
            .collect()
    }

    /// Does the class with this snapshot id hold `module`?
    fn holds(&self, module: &str, class: u32) -> bool {
        let Some(at) = self.position(module) else {
            return false;
        };
        let f = &self.frame;
        let listed = f.word(HOLDER_OFFS, at) as usize..f.word(HOLDER_OFFS, at + 1) as usize;
        self.lists(HOLDERS, listed, class) != self.complemented(at)
    }

    /// Does the module at `at` list the classes that do not hold it?
    fn complemented(&self, at: usize) -> bool {
        u32::try_from(at)
            .is_ok_and(|at| self.lists(COMPLEMENT, 0..self.frame.count(COMPLEMENT, 1), at))
    }

    /// Is `value` in this ascending run of a section's words?
    fn lists(&self, section: usize, run: std::ops::Range<usize>, value: u32) -> bool {
        let (mut low, mut high) = (run.start, run.end);
        while low < high {
            let mid = low + (high - low) / 2;
            match self.frame.word(section, mid).cmp(&value) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid,
                std::cmp::Ordering::Equal => return true,
            }
        }
        false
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

    /// Does something in `class`'s chain mix `module` in by `prepend` (or,
    /// `false`, by `include`)? Which of a module's hooks ran there: a class
    /// that only prepends it never ran its `included` block. A concern's
    /// mixins go in as the class mixed the concern that carries them.
    pub(crate) fn mixes_in_by(&self, class: &str, module: &str, prepend: bool) -> bool {
        let kind = match prepend {
            true => super::MixinKind::Prepend,
            false => super::MixinKind::Include,
        };
        let mut unresolved = super::Ancestry::default();
        self.ancestors(class).chain.iter().any(|entry| {
            let direct = !self.is_concern(entry)
                && self.mixed_in(entry).0.iter().any(|(how, target, _)| {
                    *how == kind
                        && self.mixed_module(target, &mut unresolved).as_deref() == Some(module)
                });
            direct
                || (self.kind_of(entry) == Some("class")
                    && self
                        .ancestors(entry)
                        .concerns
                        .iter()
                        .any(|(_, how, fqn)| *how == kind && fqn.as_str() == module))
        })
    }

    /// The classes that mix in this module, directly or through another
    /// module: `holders_of`'s instance side.
    ///
    /// A module is never the receiver of a call written inside it — whatever
    /// includes it is. When the index knows exactly which class that is, the
    /// call has a determinate receiver after all, and this is how to find it.
    pub(crate) fn includers_of(&self, module: &str) -> Vec<String> {
        self.memos
            .includers
            .get_or_init(|| {
                self.held(Side::Instance, &|class| {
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
    /// brings, since every subclass passes it.
    fn extenders_of(&self, module: &str) -> Vec<String> {
        self.memos
            .extenders
            .get_or_init(|| self.extenders_index())
            .of(module, self.snapshot())
    }

    fn extenders_index(&self) -> Held {
        let walks = RefCell::new(SideWalks::new(false, self.names.len()));
        self.held(Side::Class, &|class| {
            self.class_side_in(class, &mut walks.borrow_mut())
                .into_iter()
                .filter(|(_, singleton)| !singleton)
                .map(|(module, _)| module)
                .collect()
        })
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
            if !self.may_hold(class, *singleton, other) {
                return false;
            }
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

    /// Can `class`'s chain on its side have `other`, as `reaches_ahead`
    /// matches it? Asked of the index, so a class side that cannot is never
    /// walked: its modules are those the extenders index lists it under.
    fn may_hold(&self, class: &str, singleton: bool, other: (&str, bool)) -> bool {
        let (name, side) = other;
        match (singleton, side) {
            // An instance chain has no singletons.
            (false, true) => false,
            (true, false) => {
                let Some(id) = self.snapshot().find(class).filter(|c| c.kind() == "class") else {
                    return true;
                };
                let name = public_name(name);
                let extenders = self.memos.extenders.get_or_init(|| self.extenders_index());
                std::iter::once(name.to_string())
                    .chain(self.variants_of(name))
                    .any(|module| extenders.holds(&module, id.id()))
            }
            _ => true,
        }
    }

    /// One side's index: mapped from beside the snapshot when a file there
    /// answers to its key, built and kept there otherwise.
    fn held(&self, side: Side, holds: &dyn Fn(&str) -> Vec<Fqn>) -> Held {
        let key = self.held_key(side);
        let build = || self.lay_out(holds, &key);
        let held = match &self.beside {
            Some(beside) => beside.derived(side.kind(), &key, Held::parse, build),
            None => build().map(|bytes| {
                Held::parse(Bytes::Owned(bytes), &key).expect("an index just laid out parses")
            }),
        };
        held.expect("a holders index fits u32 offsets")
    }

    /// Everything one side's index is a function of: the snapshot (whose key
    /// carries the code, this file's too), and the macro mixins placed on
    /// it, which read methods and body calls no snapshot key covers.
    fn held_key(&self, side: Side) -> Key {
        let mut hash = Sha1::new();
        let mut eat = |bytes: &[u8]| {
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        eat(b"trekr holders");
        eat(&FORMAT.to_le_bytes());
        eat(side.kind().name().as_bytes());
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
    /// A module most classes hold — Kernel on the instance side, Class's
    /// ancestry on the class side — lists those that do not, the shorter.
    fn lay_out(&self, holds: &dyn Fn(&str) -> Vec<Fqn>, key: &Key) -> anyhow::Result<Vec<u8>> {
        let classes: Vec<u32> = self
            .snapshot()
            .names()
            .filter(|name| name.kind() == "class")
            .map(|name| name.id())
            .collect();
        let mut by_module: HashMap<Fqn, Vec<u32>> = HashMap::new();
        for &id in &classes {
            for module in holds(self.snapshot().fqn_of(id)) {
                by_module.entry(module).or_default().push(id);
            }
        }
        let mut modules: Vec<(Fqn, Vec<u32>)> = by_module.into_iter().collect();
        modules.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        // In class order already; a module both included and prepended is
        // in a chain twice.
        for (_, ids) in &mut modules {
            ids.dedup();
        }
        let mut names = frame::Strings::new();
        let mut holder_offs = vec![0];
        let (mut holders, mut complement) = (Vec::new(), Vec::new());
        for (module, ids) in &modules {
            // Each name once, so its id is its position.
            let at = names.id(module)?;
            if ids.len() * 2 > classes.len() {
                let mut held = ids.iter().peekable();
                holders.extend(classes.iter().filter(|&id| held.next_if_eq(&id).is_none()));
                complement.push(at);
            } else {
                holders.extend(ids);
            }
            holder_offs.push(frame::id(holders.len())?);
        }
        Ok(frame::encode(
            &KIND,
            key,
            &names,
            &[&holder_offs, &holders, &complement, &classes],
        ))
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

#[cfg(test)]
mod tests {
    #![allow(clippy::disallowed_methods, reason = "a test reads its own fixtures")]

    use super::*;
    use std::collections::{BTreeMap, HashSet};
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
                if let Some(module) = tree.resolve_written(target) {
                    super::super::mix_in(
                        &mut prepends,
                        instances(&tree.namespace_of(&module)),
                        &[],
                        &[],
                    );
                }
            }
            let mut extends = Vec::new();
            for (kind, ids) in tree.class_mixins(class, as_self) {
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
            let holders: HashSet<&str> = want.iter().map(String::as_str).collect();
            for class in tree.snapshot().names().filter(|n| n.kind() == "class") {
                let holds = holders.contains(class.fqn());
                assert_eq!(
                    held.holds(module, class.id()),
                    holds,
                    "{module} {}",
                    class.fqn()
                );
            }
        }
        modules.len()
    }

    /// A file whose checksum passes and whose layout is wrong — names past
    /// their bytes, holders past their section — is refused, never read.
    #[test]
    fn a_holders_file_laid_out_wrong_is_refused() {
        let key = [3; 20];
        let file = |offsets: &[u32], holder_offs: &[u32], holders: &[u32]| {
            let names = frame::Strings::laid_out(b"Mod", offsets);
            let bytes = frame::encode(&KIND, &key, &names, &[holder_offs, holders, &[], &[]]);
            Held::parse(Bytes::Owned(bytes), &key)
        };
        assert!(file(&[0, 3], &[0, 1], &[4]).is_ok_and(|held| held.module(0) == b"Mod"));
        assert!(matches!(file(&[0, 9], &[0, 0], &[]), Err(Invalid::Layout)));
        assert!(matches!(file(&[0, 3], &[0, 2], &[4]), Err(Invalid::Layout)));
    }

    /// Every class side, walked alone or after others, is what it was; and the
    /// extenders index, laid out and read back, answers for every module what
    /// each class's own side says, as the includers index does each class's
    /// ancestors: on every testbed case, and on each directory under
    /// `TREKR_HOLDERS_ORACLE` (colon-separated roots) taken as a case. Dealt
    /// out to [`SHARDS`] tests, so they run at once.
    fn extenders_match_each_class_sides_lookup_chain(shard: usize) {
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
        for case in cases.into_iter().skip(shard).step_by(SHARDS) {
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
            let new = tree.memos.extenders.get().expect("built");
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
                new.frame.count(COMPLEMENT, 1) > 0,
                "{}: Class's ancestry listed by the classes without it",
                case.display()
            );
            modules_checked += matches(&case, new, &tree, &old, |m| tree.extenders_of(m));
            // The instance side, against each class's ancestors.
            let ancestors = naive(&tree, |class| {
                let chain = tree.ancestors(class).chain.clone();
                chain.into_iter().filter(|a| a.as_str() != class).collect()
            });
            tree.includers_of("");
            let new = tree.memos.includers.get().expect("built");
            matches(&case, new, &tree, &ancestors, |m| tree.includers_of(m));
        }
        assert!(modules_checked > 1000, "checked {modules_checked}");
    }

    const SHARDS: usize = 4;

    #[test]
    fn extenders_match_each_class_sides_lookup_chain_0() {
        extenders_match_each_class_sides_lookup_chain(0);
    }

    #[test]
    fn extenders_match_each_class_sides_lookup_chain_1() {
        extenders_match_each_class_sides_lookup_chain(1);
    }

    #[test]
    fn extenders_match_each_class_sides_lookup_chain_2() {
        extenders_match_each_class_sides_lookup_chain(2);
    }

    #[test]
    fn extenders_match_each_class_sides_lookup_chain_3() {
        extenders_match_each_class_sides_lookup_chain(3);
    }
}
