//! Which classes hold a module, and on which side (DEC-903).
//!
//! `self` in a module's method is whatever runs it: an instance of each
//! class whose ancestors hold the module, and each class whose class side
//! does — an `extend`, a concern's `ClassMethods`. The two halves are
//! indexed apart, so a caller asking only for includers pays for no class
//! side.

use super::{Fqn, SideWalks, Tree, public_name};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// Every class with a module on one side, by that module: `classes` sorted
/// by name, and each module's holders as indices into it, ascending. A
/// module in `every` is held by every class, and listed nowhere.
pub(super) struct Held {
    classes: Vec<String>,
    by_module: HashMap<Fqn, Vec<u32>>,
    every: HashSet<Fqn>,
}

impl Held {
    fn of(&self, module: &str) -> Vec<String> {
        if self.every.contains(module) {
            return self.classes.clone();
        }
        self.by_module
            .get(module)
            .map(|ids| {
                ids.iter()
                    .map(|&at| self.classes[at as usize].clone())
                    .collect()
            })
            .unwrap_or_default()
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
                self.held(Vec::new(), |class| {
                    self.ancestors(class)
                        .chain
                        .iter()
                        .filter(|a| a.as_str() != class)
                        .cloned()
                        .collect()
                })
            })
            .of(module)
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
                self.held(every, |class| {
                    self.class_side_in(class, &mut walks.borrow_mut())
                        .into_iter()
                        .filter(|(_, singleton)| !singleton)
                        .map(|(module, _)| module)
                        .collect()
                })
            })
            .of(module)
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

    /// Every class, indexed by each module `side` says it holds. Only
    /// classes: resolving a module receiver to another module would just
    /// move the problem.
    ///
    /// `every` names modules expected on every class's side, which go
    /// unlisted. Should a class lack one, the index is built again listing
    /// all, so the expectation saves memory and never changes an answer.
    fn held(&self, every: Vec<Fqn>, side: impl Fn(&str) -> Vec<Fqn>) -> Held {
        let mut classes: Vec<String> = Vec::new();
        self.names.for_each(|fqn, entry| {
            if entry.kind() == "class" {
                classes.push(fqn.to_string());
            }
        });
        classes.sort();
        let every: HashSet<Fqn> = every.into_iter().collect();
        let mut by_module: HashMap<Fqn, Vec<u32>> = HashMap::new();
        let mut found: HashSet<&Fqn> = HashSet::new();
        for (at, class) in classes.iter().enumerate() {
            found.clear();
            for module in side(class) {
                match every.get(&module) {
                    Some(shared) => _ = found.insert(shared),
                    None => by_module.entry(module).or_default().push(at as u32),
                }
            }
            if found.len() < every.len() {
                return self.held(Vec::new(), side);
            }
        }
        // In class order already; a module both included and prepended
        // is in a chain twice.
        for holders in by_module.values_mut() {
            holders.dedup();
        }
        Held {
            classes,
            by_module,
            every,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::disallowed_methods, reason = "a test reads its own fixtures")]

    use super::*;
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

    /// The class side index, from each class's side walked alone.
    fn by_chains(tree: &Tree) -> Held {
        tree.held(Vec::new(), |class| {
            old_class_side(tree, class, false)
                .into_iter()
                .filter(|(_, singleton)| !singleton)
                .map(|(module, _)| module)
                .collect()
        })
    }

    /// Every class side, walked alone or after others, is what it was; and the
    /// extenders index answers, for every module, what each class's own side
    /// says: on every testbed case, and on each directory under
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
            let old = by_chains(&tree);
            tree.extenders_of("");
            let new = tree.extenders.get().expect("built");
            assert_eq!(old.classes, new.classes, "{}", case.display());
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
                !new.every.is_empty(),
                "{}: Class's ancestry listed",
                case.display()
            );
            let mut modules: Vec<&Fqn> = old.by_module.keys().collect();
            modules.extend(new.by_module.keys());
            modules.extend(&new.every);
            for module in modules {
                assert_eq!(
                    old.of(module),
                    new.of(module),
                    "{} {}",
                    case.display(),
                    module.as_str()
                );
                modules_checked += 1;
            }
        }
        assert!(modules_checked > 1000, "checked {modules_checked}");
    }
}
