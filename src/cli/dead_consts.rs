//! `--dead` for classes, modules and constants (DEC-420): a declaration in
//! scope that no constant reference in the checkout resolves to.
//!
//! The references are the index's `const_ref` rows, resolved by Ruby's own
//! lookup as an editor's references are, so two classes that share a last
//! segment are told apart. A reference to `A::B` is a use of `A`, which holds
//! it; a reference written inside the constant's own body is not a use of it.

use crate::core::RecvShape;
use crate::core::paths::{in_db, in_tests, set_apart};
use crate::core::text::last_segment;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

mod named;
mod ways;

use super::config::Config;
use super::conventions::Convention;
use super::dead::{ConstantDetail, ConventionSite, DeadKind, DeadRow, DeadTier, Detail, Grade};
use super::entry_points::EntryPoint;
use super::generated::Generated;
use super::views::Views;
use crate::query::refs::spellings;
use crate::query::routes::Routes;
use crate::resolve::self_is::SelfIs;
use crate::store::{ConstRefRow, Store};
use crate::tree::Tree;
use named::{Named, plain};
use ways::{Ways, routed_controllers};

/// What the checkout's references say about one constant: how many resolve
/// to it (or to a constant it holds) from outside its own body, and where
/// the first of each kind is.
#[derive(Default)]
struct Uses {
    live: usize,
    tests: usize,
    first_test: Option<(String, u32)>,
}

impl Uses {
    /// A reference from a test. The first is the earliest by place, not by
    /// the order the store's rows came in, which a name's hash decides.
    fn test_at(&mut self, path: &str, line: u32) {
        self.tests += 1;
        if self
            .first_test
            .as_ref()
            .is_none_or(|(first, at)| (path, line) < (first.as_str(), *at))
        {
            self.first_test = Some((path.to_string(), line));
        }
    }
}

/// The classes a test case inherits, whose runner finds it.
const TEST_CASES: [&str; 4] = [
    "Minitest::Test",
    "Test::Unit::TestCase",
    "ActiveSupport::TestCase",
    "Minitest::Spec",
];

/// Whether the class `fqn`, defined at `relative`, is a test case its
/// runner loads by file and runs: in a test directory, and inheriting a test
/// case or written in a file named as a test.
pub(super) fn test_case(tree: &Tree, fqn: &str, relative: &str) -> bool {
    if !in_tests(relative) {
        return false;
    }
    let file = relative.rsplit('/').next().unwrap_or(relative);
    TEST_CASES.iter().any(|base| tree.inherits(fqn, base))
        || file.starts_with("test_")
        || file.ends_with("_test.rb")
        || file.ends_with("_spec.rb")
}

/// Whether Minitest or Test::Unit runs the `test_` methods of the class
/// `fqn`, defined at `relative`: only a test case's (a Runnable), so one in
/// its chain, or, where the chain reaches what is not indexed, a test file
/// under `test/` vouching for it (DEC-660). A file name alone is not enough:
/// a test file defines fakes and stubs too.
pub(super) fn runs_test_methods(tree: &Tree, fqn: &str, relative: &str) -> bool {
    if !in_tests(relative) {
        return false;
    }
    let unresolved = &tree.ancestors(fqn).unresolved;
    let file = relative.rsplit('/').next().unwrap_or(relative);
    TEST_CASES.iter().any(|base| tree.inherits(fqn, base))
        || unresolved
            .iter()
            .any(|written| TEST_CASES.contains(&written.trim_start_matches("::")))
        || !unresolved.is_empty()
            && set_apart(relative, &["test", "tests"])
            && (file.starts_with("test_") || file.ends_with("_test.rb"))
}

/// `A::B::C` and each namespace above it: `A::B`, `A`.
fn namespaces(fqn: &str) -> impl Iterator<Item = &str> {
    fqn.match_indices("::").map(move |(at, _)| &fqn[..at])
}

/// Is a reference written in `scope` inside `fqn`'s own body?
fn within(scope: &str, fqn: &str) -> bool {
    scope == fqn
        || scope
            .strip_prefix(fqn)
            .is_some_and(|rest| rest.starts_with("::"))
}

/// The classes a `const_get` sent to `self` may look in: each `self` may be
/// when the call runs, and a class's subclasses, which its class methods
/// run on too.
fn sent_to_self(tree: &Tree, is: &SelfIs) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut classes: Vec<String> = Vec::new();
    for (class, _) in is.classes(tree) {
        let below = match tree.kind_of(&class) {
            Some("class") => tree.includers_of(&class),
            _ => Vec::new(),
        };
        for class in std::iter::once(class).chain(below) {
            if seen.insert(class.clone()) {
                classes.push(class);
            }
        }
    }
    classes
}

/// The namespaces a `const_get` sent to these classes looks in: each one's
/// ancestors, short of the top level, where it looks last and which is
/// already a shape of its own.
fn looked_in(tree: &Tree, classes: Vec<String>) -> Rc<[String]> {
    let top = |scope: &str| scope == "Object" || tree.inherits("Object", scope);
    let mut seen: HashSet<String> = HashSet::new();
    let mut scopes: Vec<String> = Vec::new();
    for class in classes {
        for scope in tree.ancestors(&class).chain.iter().filter(|s| !top(s)) {
            let scope = crate::tree::public_name(scope);
            if seen.insert(scope.to_string()) {
                scopes.push(scope.to_string());
            }
        }
    }
    scopes.into()
}

/// One declaration `--dead` weighs: its name, kind and first site in scope.
struct Declared {
    fqn: String,
    kind: DeadKind,
    path: String,
    line: u32,
    col: u32,
}

/// The classes, modules and constants declared in `files`, each once, at its
/// first site in scope. Not a reopening of a constant a gem or Ruby
/// declares, which deleting the checkout's body would not remove, and
/// nothing under a `db/` (an engine's or a plugin's too): a migration is run
/// by its file's name.
fn declared_in(
    tree: &Tree,
    all: &[(String, String)],
    root: &str,
    files: &HashSet<String>,
) -> Vec<Declared> {
    let prefix = format!("{root}/");
    let mut found = Vec::new();
    for (fqn, kind) in all {
        let kind = match kind.as_str() {
            "class" => DeadKind::Class,
            "module" => DeadKind::Module,
            "constant" => DeadKind::Constant,
            _ => continue,
        };
        if crate::tree::public_name(fqn) != fqn
            || crate::core::synthetic(fqn)
            // Reached as surely as its concern is (DEC-720).
            || tree.is_concern_class_methods(fqn)
        {
            continue;
        }
        let sites = tree.sites(fqn);
        let Some(site) = sites.iter().find(|site| files.contains(&site.path)) else {
            continue;
        };
        if sites.iter().any(|site| !site.path.starts_with(&prefix)) {
            continue;
        }
        let relative = &site.path[prefix.len()..];
        if in_db(relative) {
            continue;
        }
        found.push(Declared {
            fqn: fqn.clone(),
            kind,
            path: site.path.clone(),
            line: site.line,
            col: site.col,
        });
    }
    found.sort_by(|a, b| (&a.path, a.line, a.col).cmp(&(&b.path, b.line, b.col)));
    found
}

/// The uses of every constant in `wanted`, and of each namespace in it
/// through the constants it holds. A count of live uses stops mattering at
/// one, so a reference that could only add to constants already used is not
/// resolved: the tests' are read last, and only for what is still unused.
///
/// A template's constants, and an extensionless script's, count as
/// references written at the top level, where each looks them up.
///
/// A constant is spelled through anything that has its namespace among its
/// ancestors, too: `Store::MAILER_KEY` when `Store` includes `Keys`,
/// `Child::LIMIT` when `Child < Base` — `heirs` is that map.
fn uses_of(
    tree: &Tree,
    store: &Store,
    root: &str,
    wanted: &HashSet<String>,
    heirs: &HashMap<String, Vec<String>>,
    unindexed: &[(&str, &str)],
) -> anyhow::Result<HashMap<String, Uses>> {
    let mut spelled: HashMap<String, Vec<&str>> = HashMap::new();
    // What a reference Ruby resolves but the index cannot names: a compact
    // `class Rename` under a namespace Zeitwerk makes from a directory
    // (`DataTableColumn::Rename` in `discourse_workflows/data_table_column/`)
    // is declared at the top level, so `DiscourseWorkflows::DataTableColumn
    // ::Rename` resolves to nothing. Read only for a reference that does not
    // resolve, by its own spelling or the one its file's path gives.
    let mut unplaced: HashMap<String, Vec<&str>> = HashMap::new();
    let prefix = format!("{root}/");
    for fqn in wanted {
        for spelling in spellings(fqn) {
            spelled.entry(spelling).or_default().push(fqn);
        }
        if let Some((owner, tail)) = fqn.rsplit_once("::") {
            for heir in heirs.get(owner).into_iter().flatten() {
                for spelling in spellings(&format!("{heir}::{tail}")) {
                    spelled.entry(spelling).or_default().push(fqn);
                }
            }
        }
        let head = fqn.split("::").next().unwrap_or(fqn);
        if head == fqn || !tree.sites(head).is_empty() {
            continue;
        }
        let aliases = tree
            .sites(fqn)
            .iter()
            .filter_map(|site| site.path.strip_prefix(&prefix).and_then(zeitwerk_name))
            .collect::<Vec<_>>();
        for spelling in
            std::iter::once(fqn.clone()).chain(aliases.iter().flat_map(|a| spellings(a)))
        {
            unplaced.entry(spelling).or_default().push(fqn);
        }
    }
    let names: Vec<String> = spelled.keys().chain(unplaced.keys()).cloned().collect();
    let mut rows: Vec<ConstRefRow> = store.const_refs_named(root, &names)?;
    rows.extend(
        unindexed
            .iter()
            .filter(|(written, _)| spelled.contains_key(*written))
            .map(|(written, template)| ConstRefRow {
                path: template.to_string(),
                name: written.to_string(),
                nesting: Vec::new(),
                line: 0,
            }),
    );
    // Tests last, and otherwise by place: whether a test reference is still
    // counted depends on what was settled before it, so the order is fixed
    // rather than the order the names were asked in.
    rows.sort_by(|a, b| {
        (in_tests(&a.path), &a.path, a.line, &a.name, &a.nesting).cmp(&(
            in_tests(&b.path),
            &b.path,
            b.line,
            &b.name,
            &b.nesting,
        ))
    });
    let mut resolved: HashMap<(String, Vec<String>), Option<String>> = HashMap::new();
    let mut scopes: HashMap<Vec<String>, String> = HashMap::new();
    let mut uses: HashMap<String, Uses> = HashMap::new();
    let live = |uses: &HashMap<String, Uses>, fqn: &str| uses.get(fqn).is_some_and(|u| u.live > 0);
    for row in rows {
        let settled = spelled.get(&row.name).is_some_and(|fqns| {
            fqns.iter().all(|fqn| {
                std::iter::once(*fqn)
                    .chain(namespaces(fqn))
                    .all(|used| !wanted.contains(used) || live(&uses, used))
            })
        });
        if settled {
            continue;
        }
        let key = (row.name.clone(), row.nesting.clone());
        let fqn = resolved
            .entry(key)
            .or_insert_with(|| tree.resolve(&row.name, &row.nesting).fqn)
            .clone();
        let fqns: Vec<String> = match fqn {
            Some(fqn) => vec![fqn],
            None => match unplaced.get(&row.name) {
                Some(fqns) => fqns.iter().map(|f| f.to_string()).collect(),
                None => continue,
            },
        };
        let scope = scopes
            .entry(row.nesting.clone())
            .or_insert_with(|| tree.scope_fqn(&row.nesting).unwrap_or_default())
            .clone();
        let test = in_tests(&row.path);
        for used in fqns
            .iter()
            .flat_map(|fqn| std::iter::once(fqn.as_str()).chain(namespaces(fqn)))
        {
            if !wanted.contains(used) || within(&scope, used) {
                continue;
            }
            let entry = uses.entry(used.to_string()).or_default();
            if test {
                entry.test_at(&row.path, row.line);
            } else {
                entry.live += 1;
            }
        }
    }
    // A module sent to another class's mixin as its file loads
    // (`Widget.prepend self`) is held by that class, as `prepend` written in
    // its body would be, though the call is in the module's own body: the
    // receiver, not the call, is where it is used from (DEC-620).
    for edge in store.sent_mixins(root)? {
        let Some((sent, nesting)) = edge.owner.split_first() else {
            continue;
        };
        let Some(fqn) = tree.resolve(&edge.target, nesting).fqn else {
            continue;
        };
        // One the index does not hold (a gem's class) is outside them all.
        let receiver = crate::core::runtime::sent_to(sent)
            .and_then(|receiver| tree.resolve(receiver, nesting).fqn)
            .unwrap_or_default();
        let test = in_tests(&edge.path);
        for used in std::iter::once(fqn.as_str()).chain(namespaces(&fqn)) {
            if !wanted.contains(used) || within(&receiver, used) {
                continue;
            }
            let entry = uses.entry(used.to_string()).or_default();
            if test {
                entry.test_at(&edge.path, edge.line);
            } else {
                entry.live += 1;
            }
        }
    }
    Ok(uses)
}

/// The constant a file defines as Zeitwerk names it: its path under an
/// autoload root (`app/<kind>/`, `lib/`), camelized —
/// `plugins/x/app/services/billing/widget_rename.rb` is `Billing::WidgetRename`.
fn zeitwerk_name(relative: &str) -> Option<String> {
    let stem = relative.strip_suffix(".rb")?;
    let rest = match stem.rfind("app/") {
        Some(at) if at == 0 || stem[..at].ends_with('/') => stem[at + 4..].split_once('/')?.1,
        _ => match stem.rfind("lib/") {
            Some(at) if at == 0 || stem[..at].ends_with('/') => &stem[at + 4..],
            _ => return None,
        },
    };
    Some(
        rest.split('/')
            .map(crate::extract::camelize)
            .collect::<Vec<_>>()
            .join("::"),
    )
}

/// What `--dead` has read of the checkout beside its Ruby, for its methods
/// and its constants alike.
pub(super) struct Sources<'a> {
    pub(super) routes: &'a Routes,
    pub(super) views: &'a Views,
    pub(super) config: &'a Config,
    pub(super) texts: &'a super::built::Texts,
    pub(super) gems: &'a mut super::entry_points::Gems,
}

/// Pushes a row per class, module or constant in `files` that no reference
/// outside the tests reaches.
pub(super) fn dead_constants(
    tree: &Tree,
    store: &Store,
    root: &Path,
    files: &[std::path::PathBuf],
    sources: Sources<'_>,
    rows: &mut Vec<DeadRow>,
) -> anyhow::Result<()> {
    let Sources {
        routes,
        views,
        config,
        texts,
        gems,
    } = sources;
    let root_str = root.to_string_lossy().into_owned();
    let files: HashSet<String> = files
        .iter()
        .map(|file| file.to_string_lossy().into_owned())
        .collect();
    // In name order: the tree holds its names in a hash, and what is
    // collected from them — children, heirs, controllers — is cited by order.
    let mut all = tree.declared();
    all.sort();
    let mut declared = declared_in(tree, &all, &root_str, &files);
    if declared.is_empty() {
        return Ok(());
    }
    // A namespace is used through what it holds, wherever that is declared.
    let candidates: HashSet<String> = declared.iter().map(|d| d.fqn.clone()).collect();
    // And graded no surer than it: what it holds outside the files asked is
    // graded too, then left out, so the grade is the same whichever are.
    let elsewhere: HashSet<String> = all
        .iter()
        .filter(|(fqn, _)| {
            !candidates.contains(fqn) && namespaces(fqn).any(|ns| candidates.contains(ns))
        })
        .flat_map(|(fqn, _)| tree.sites(fqn))
        .map(|site| site.path)
        .filter(|path| !files.contains(path))
        .collect();
    if !elsewhere.is_empty() {
        declared.extend(
            declared_in(tree, &all, &root_str, &elsewhere)
                .into_iter()
                .filter(|held| {
                    !candidates.contains(&held.fqn)
                        && namespaces(&held.fqn).any(|ns| candidates.contains(ns))
                }),
        );
    }
    let mut wanted = candidates.clone();
    let prefix = format!("{root_str}/");
    let mut classes = HashSet::new();
    let mut tails: HashMap<String, usize> = HashMap::new();
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    let mut heirs: HashMap<String, Vec<String>> = HashMap::new();
    for (fqn, kind) in &all {
        let sites = tree.sites(fqn);
        if !sites.iter().any(|site| site.path.starts_with(&prefix)) {
            continue;
        }
        if kind == "class" || kind == "module" {
            for ancestor in tree.ancestors(fqn).chain.iter().filter(|a| *a != fqn) {
                heirs
                    .entry(crate::tree::public_name(ancestor).to_string())
                    .or_default()
                    .push(fqn.clone());
            }
        }
        let tail = last_segment(fqn).to_string();
        if kind == "class" || kind == "module" {
            classes.insert(plain(&tail));
        }
        if kind == "class"
            && let Some((namespace, _)) = fqn.rsplit_once("::")
        {
            children
                .entry(namespace.to_string())
                .or_default()
                .push(fqn.clone());
        }
        *tails.entry(tail).or_default() += 1;
        if namespaces(fqn).any(|ns| candidates.contains(ns)) {
            wanted.insert(fqn.clone());
        }
    }
    let mut named = Named::read(texts);
    // `const_get` looks in the class it is sent to and its ancestors; the
    // top level, where it looks last, is already a shape of its own. Sent
    // to `self`, the class is any `self` may be when it runs (DEC-904).
    // Many calls share a `self`: each is looked in once.
    let mut known: HashSet<String> = named.shapes.iter().map(|(s, _)| s.clone()).collect();
    let mut by_self: HashMap<SelfIs, Rc<[String]>> = HashMap::new();
    for get in std::mem::take(&mut named.scoped_shapes) {
        let call = &get.facts.calls[get.call];
        let (shape, at) = (get.shape.as_str(), &get.at);
        let scopes = match call
            .recv_text
            .as_ref()
            .filter(|_| call.recv == RecvShape::Const)
        {
            // At the top of a file, `self` is `main`, an Object.
            None if call.nesting.is_empty() => continue,
            None => crate::resolve::self_is::self_is(tree, &get.facts, call).map(|is| {
                by_self
                    .entry(is)
                    .or_insert_with_key(|is| looked_in(tree, sent_to_self(tree, is)))
                    .clone()
            }),
            Some(written) => tree
                .resolve(written, &call.nesting)
                .fqn
                .and_then(|fqn| tree.namespace_named(&fqn))
                .map(|class| looked_in(tree, vec![class])),
        };
        let scoped: Vec<String> = match scopes {
            Some(scopes) => scopes
                .iter()
                .map(|scope| format!("{scope}::{shape}"))
                .collect(),
            None => vec![format!("*::{shape}")],
        };
        for scoped in scoped {
            if known.insert(scoped.clone()) {
                named.shapes.push((scoped, at.clone()));
            }
        }
    }
    // Only a class has subclasses: a module's class side is its own (a
    // concern's `included do` runs on the includer, which is not modelled).
    for (nesting, at) in std::mem::take(&mut named.self_listed) {
        if let Some(class) = tree.scope_fqn(&nesting)
            && tree.kind_of(&class) == Some("class")
        {
            named.listed.entry(class).or_insert(at);
        }
    }
    // A YAML value spells a constant as a whole string does.
    for (constant, (path, line)) in config.constants() {
        named
            .strings
            .entry(constant.to_string())
            .or_insert_with(|| (path.to_string(), line as u32));
    }
    let unindexed: Vec<(&str, &str)> = views
        .constants()
        .chain(
            named
                .script_constants
                .iter()
                .map(|(c, p)| (c.as_str(), p.as_str())),
        )
        .collect();
    let uses = uses_of(tree, store, &root_str, &wanted, &heirs, &unindexed)?;
    let ways = Ways {
        tree,
        routes,
        views,
        routed: routed_controllers(tree, &all, routes, &named),
        shapes: named::ShapeIndex::new(&named.shapes),
        named,
        prefix: prefix.clone(),
        classes,
        tails,
        own_listings: Default::default(),
        children,
        foreign_reads: Default::default(),
        rubocop: ways::rubocop_requires(root),
    };
    let live = |fqn: &str| uses.get(fqn).is_some_and(|u| u.live > 0);
    // A namespace holding a constant reached by convention holds a used one.
    let mut reached: HashSet<&str> = HashSet::new();
    for fqn in &wanted {
        if candidates.contains(fqn) || live(fqn) {
            continue;
        }
        let sites = tree.sites(fqn);
        let Some(site) = sites.iter().find(|site| site.path.starts_with(&prefix)) else {
            continue;
        };
        let kind = tree.kind_of(fqn).unwrap_or_default();
        if ways
            .convention(fqn, kind, &site.path[prefix.len()..], site.line)
            .is_some()
        {
            reached.insert(fqn);
        }
    }
    let mut conventions: HashMap<&str, Option<Convention>> = HashMap::new();
    for Declared {
        fqn,
        kind,
        path,
        line,
        ..
    } in &declared
    {
        if !live(fqn) {
            let found = ways.convention(fqn, kind.as_str(), &path[prefix.len()..], *line);
            if found.is_some() {
                reached.insert(fqn);
            }
            conventions.insert(fqn, found);
        }
    }
    let holds_used = |fqn: &str| {
        reached
            .iter()
            .any(|other| *other != fqn && namespaces(other).any(|ns| ns == fqn))
    };

    let mut found = Vec::new();
    for Declared {
        fqn,
        kind,
        path,
        line,
        col,
    } in &declared
    {
        if live(fqn) || holds_used(fqn) {
            continue;
        }
        let used = uses.get(fqn.as_str());
        let tests = used.map_or(0, |u| u.tests);
        let convention = conventions.remove(fqn.as_str()).flatten();
        let (tier, reason) = match (&convention, used.and_then(|u| u.first_test.as_ref())) {
            (Some(convention), _) => (DeadTier::ConventionOnly, convention.reason.clone()),
            // A test file's own module the tests use is test code in use, as
            // a spec's own helper method is (DEC-652).
            (None, Some(_)) if in_tests(&path[prefix.len()..]) => continue,
            (None, Some((at, line))) => (
                DeadTier::TestOnly,
                format!("referenced only from tests ({tests}, first at {at}:{line})"),
            ),
            (None, None) => (
                DeadTier::Unreferenced,
                "no constant reference names it".to_string(),
            ),
        };
        let mut caveats = match tier {
            DeadTier::ConventionOnly => Vec::new(),
            _ => ways.caveats(fqn),
        };
        // A name computed whole may be any constant's: what a held-out app's
        // misses came down to (DEC-654). Said only where nothing nearer is.
        if caveats.is_empty()
            && tier != DeadTier::ConventionOnly
            && let Some((call, (path, line))) = &ways.named.unscoped
        {
            caveats.push(format!(
                "a name computed at runtime is looked up by `{call}` at {path}:{line}, \
                 which may reach any constant"
            ));
        }
        // Reached from outside the repo (DEC-657).
        let entry_point = match &convention {
            Some(convention) if convention.by == "routes" => Some(EntryPoint::Route),
            None if *kind == DeadKind::Class && super::entry_points::is_job(tree, fqn) => {
                Some(EntryPoint::Job)
            }
            // A value constant nothing names is rarely another gem's to read:
            // hand-checked, few were API (DEC-657). One bound to a constant
            // path is a name kept for its users (`IgnoredMethods =
            // AllowedMethods`), though the path be another gem's, unindexed.
            _ if (*kind != DeadKind::Constant
                || tree.is_alias(fqn)
                || gems.deprecated_proxy(path, *line))
                // Any opening: an engine opens its namespace in `app/` too.
                && tree.sites(fqn).iter().any(|site| {
                    site.path.starts_with(&prefix) && gems.in_gem_lib(root, &site.path)
                })
                && !gems.internal_constant(tree, &root_str, fqn) =>
            {
                Some(EntryPoint::Api)
            }
            _ => None,
        };
        if let Some(entry) = entry_point {
            caveats.push(entry.caveat(false));
        }
        let caveat = caveats.join(", ");
        let (owner, name) = fqn.rsplit_once("::").unwrap_or(("", fqn));
        let confidence = match caveat.is_empty() {
            true => Grade::Clear,
            false => Grade::Lower,
        };
        found.push(DeadRow {
            kind: *kind,
            name: name.to_string(),
            owner: owner.to_string(),
            visibility: crate::core::Visibility::Public,
            path: path.clone(),
            line: *line,
            col: *col,
            tier,
            confidence,
            caveat,
            reason,
            detail: Detail::Constant(ConstantDetail {
                test_refs: tests,
                convention: convention.as_ref().map(ConventionSite::of),
                entry_point,
            }),
        });
    }
    // Deleting a namespace deletes what it holds: it is no surer than they are.
    let unsure: Vec<String> = found
        .iter()
        .filter(|row| row.confidence == Grade::Lower && !row.owner.is_empty())
        .map(|row| format!("{}::{}", row.owner, row.name))
        .collect();
    for row in found
        .iter_mut()
        .filter(|row| row.confidence == Grade::Clear)
    {
        let fqn = match row.owner.as_str() {
            "" => row.name.clone(),
            owner => format!("{owner}::{}", row.name),
        };
        let held = unsure
            .iter()
            .find(|other| namespaces(other).any(|ns| ns == fqn));
        if let Some(held) = held {
            row.caveat = format!("it holds {held}, which is graded lower");
            row.confidence = Grade::Lower;
        }
    }
    found.retain(|row| match row.owner.as_str() {
        "" => candidates.contains(&row.name),
        owner => candidates.contains(&format!("{owner}::{}", row.name)),
    });
    // Code a generator wrote is reached by the contract it implements, and
    // comes back when it is generated again (DEC-403).
    let generated = Generated::read(
        root,
        found
            .iter()
            .filter(|row| row.tier != DeadTier::ConventionOnly)
            .map(|row| row.path.as_str()),
    );
    for mut row in found {
        let how = generated.why(&row.path);
        if let Some(how) = how.filter(|_| row.tier != DeadTier::ConventionOnly) {
            let caveat = match row.caveat.as_str() {
                "" => String::new(),
                said => format!("{said}, "),
            };
            row.caveat = format!(
                "{caveat}in generated code ({how}), which its runtime may load generically"
            );
            row.confidence = Grade::Lower;
        }
        rows.push(row);
    }
    Ok(())
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_first_test_reference_is_the_earliest_whatever_the_order() {
        let mut uses = Uses::default();
        for (path, line) in [
            ("spec/b_spec.rb", 3),
            ("spec/a_spec.rb", 9),
            ("spec/a_spec.rb", 2),
        ] {
            uses.test_at(path, line);
        }
        assert_eq!(uses.first_test, Some(("spec/a_spec.rb".to_string(), 2)));
        assert_eq!(uses.tests, 3);
    }

    use super::*;

    #[test]
    fn a_body_is_within_itself_and_what_it_holds_not_a_sibling() {
        assert!(within("A::B", "A"));
        assert!(within("A", "A"));
        assert!(!within("AB", "A"));
        assert!(!within("", "A"));
    }

    #[test]
    fn a_file_under_an_autoload_root_names_its_constant() {
        assert_eq!(
            zeitwerk_name("plugins/x/app/services/billing/widget_rename.rb").as_deref(),
            Some("Billing::WidgetRename")
        );
        assert_eq!(
            zeitwerk_name("lib/alpha/beta.rb").as_deref(),
            Some("Alpha::Beta")
        );
        assert_eq!(zeitwerk_name("config/application.rb"), None);
    }
}
