//! `--dead` (DEC-038): definitions in scope that nothing appears to use.
//! Methods are weighed here; an example group's members in `members`, and
//! classes, modules and constants in `dead_consts`.

use super::*;
use crate::core::Visibility;
use crate::core::paths::in_tests;
use crate::core::ruby::{self, BY_NAME, SENDS};
use crate::prism::Offsets as _;
use crate::query::routes;
use crate::resolve::refs;
use entry_points::EntryPoint;
use serde::Serialize;

/// One `--dead` candidate: what every kind shares, and its own detail
/// beside it in the same JSON object.
#[derive(Serialize)]
pub(super) struct DeadRow {
    pub(super) kind: DeadKind,
    pub(super) name: String,
    pub(super) owner: String,
    /// Whether deleting it could break a caller outside the checkout.
    pub(super) visibility: Visibility,
    pub(super) path: String,
    pub(super) line: u32,
    pub(super) col: u32,
    pub(super) tier: DeadTier,
    pub(super) confidence: Grade,
    pub(super) caveat: String,
    pub(super) reason: String,
    #[serde(flatten)]
    pub(super) detail: Detail,
}

/// What a row says that only its kind has.
#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Detail {
    Method(MethodDetail),
    /// An example group's `let`, `subject` or `def` (DEC-490).
    Member(MemberDetail),
    /// A shared group nothing includes (DEC-493).
    SharedGroup(SharedGroupDetail),
    /// A class, module or constant (DEC-420).
    Constant(ConstantDetail),
}

#[derive(Serialize)]
pub(super) struct MethodDetail {
    pub(super) singleton: bool,
    pub(super) end_line: u32,
    pub(super) confirmed: usize,
    pub(super) possible: usize,
    pub(super) symbol_refs: usize,
    pub(super) super_refs: usize,
    pub(super) super_from: Vec<String>,
    /// Its calls, symbols and `super`s written in a test, as a constant's.
    pub(super) test_refs: usize,
    /// Written calls of its name anywhere in the checkout, capped.
    pub(super) mentions_by_name: i64,
    pub(super) overrides: Vec<String>,
    pub(super) overridden_by: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) caller: Option<DeadCaller>,
    /// The candidate its one call is written in, when deleting that leaves
    /// this unreferenced too (DEC-680).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) cascaded_from: Option<Box<Cascade>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) route: Option<Site>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) convention: Option<ConventionSite>,
    /// Reached from outside the repo, where no caller can be seen (DEC-657).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) entry_point: Option<EntryPoint>,
    /// A `test-only` row's tests, each site with its example and group
    /// (DEC-730).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) test_sites: Option<Vec<dead_tests::TestSite>>,
}

#[derive(Serialize)]
pub(super) struct MemberDetail {
    pub(super) group: String,
    pub(super) singleton: bool,
    pub(super) end_line: u32,
    pub(super) confirmed: usize,
    pub(super) possible: usize,
    pub(super) overridden_by: Vec<String>,
    pub(super) shared_groups_read: usize,
    pub(super) helpers_read: usize,
}

#[derive(Serialize)]
pub(super) struct SharedGroupDetail {
    /// Always null: a shared group is no group's own.
    pub(super) group: Option<String>,
    pub(super) singleton: bool,
    pub(super) confirmed: usize,
    pub(super) possible: usize,
}

#[derive(Serialize)]
pub(super) struct ConstantDetail {
    pub(super) test_refs: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) convention: Option<ConventionSite>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) entry_point: Option<EntryPoint>,
}

/// A single caller's one written call.
#[derive(Serialize)]
pub(super) struct DeadCaller {
    pub(super) path: String,
    pub(super) line: u32,
    pub(super) col: u32,
    pub(super) tier: refs::Tier,
}

/// The candidate a single caller's call is written in, as its own row has it.
#[derive(Clone, Serialize)]
pub(super) struct Cascade {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) line: u32,
    pub(super) tier: DeadTier,
}

#[derive(Serialize)]
pub(super) struct Site {
    pub(super) path: String,
    pub(super) line: u32,
}

/// The library convention that reaches a row, and where, when it can say.
#[derive(Serialize)]
pub(super) struct ConventionSite {
    pub(super) by: &'static str,
    #[serde(flatten)]
    pub(super) at: Option<Site>,
}

impl ConventionSite {
    pub(super) fn of(convention: &conventions::Convention) -> Self {
        ConventionSite {
            by: convention.by,
            at: convention
                .at
                .clone()
                .map(|(path, line)| Site { path, line }),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DeadKind {
    Method,
    Let,
    Subject,
    SharedGroup,
    Class,
    Module,
    Constant,
}

impl DeadKind {
    const ALL: [Self; 7] = [
        Self::Method,
        Self::Let,
        Self::Subject,
        Self::SharedGroup,
        Self::Class,
        Self::Module,
        Self::Constant,
    ];

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Method => "method",
            Self::Let => "let",
            Self::Subject => "subject",
            Self::SharedGroup => "shared_group",
            Self::Class => "class",
            Self::Module => "module",
            Self::Constant => "constant",
        }
    }

    /// The `--usage` flag a run that returned one carries: which of
    /// `--dead`'s surfaces it reached (DEC-950).
    fn usage_flag(self) -> &'static str {
        match self {
            Self::Method => "method",
            Self::Let => "let",
            Self::Subject => "subject",
            Self::SharedGroup => "shared-group",
            Self::Class | Self::Module | Self::Constant => "constant",
        }
    }
}

/// `--dead`'s tiers, from the least evidence of use to the most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum DeadTier {
    Unreferenced,
    Shadowed,
    TestOnly,
    Override,
    ConventionOnly,
    SuperOnly,
    SingleCaller,
}

impl DeadTier {
    const ALL: [Self; 7] = [
        Self::Unreferenced,
        Self::Shadowed,
        Self::TestOnly,
        Self::Override,
        Self::ConventionOnly,
        Self::SuperOnly,
        Self::SingleCaller,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Self::Unreferenced => "unreferenced",
            Self::Shadowed => "shadowed",
            Self::TestOnly => "test-only",
            Self::Override => "override",
            Self::ConventionOnly => "convention-only",
            Self::SuperOnly => "super-only",
            Self::SingleCaller => "single-caller",
        }
    }
}

impl From<refs::Use> for DeadTier {
    fn from(seen: refs::Use) -> Self {
        match seen {
            refs::Use::Unreferenced => Self::Unreferenced,
            refs::Use::ConventionOnly => Self::ConventionOnly,
            refs::Use::SuperOnly => Self::SuperOnly,
            refs::Use::SingleCaller => Self::SingleCaller,
        }
    }
}

/// How far a row's tier can be taken at its word.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Grade {
    Clear,
    Lower,
}

impl DeadRow {
    /// Methods first, then example groups' own, then the classes, modules
    /// and constants, each apart.
    fn family(&self) -> u8 {
        match self.detail {
            Detail::Method(_) => 0,
            Detail::Member(_) | Detail::SharedGroup(_) => 1,
            Detail::Constant(_) => 2,
        }
    }

    fn end_line(&self) -> Option<u32> {
        match &self.detail {
            Detail::Method(m) => Some(m.end_line),
            Detail::Member(m) => Some(m.end_line),
            Detail::SharedGroup(_) | Detail::Constant(_) => None,
        }
    }
}

/// Definitions in scope that nothing appears to use (DEC-038).
///
/// Two passes, because the cheap one settles most of it. A name with hundreds
/// of call sites is not a candidate and must not cost a receiver-narrowed
/// search to establish that; the few that survive get the expensive question
/// asked properly.
///
/// Scope is the argument, evidence is the **whole checkout** — a method used
/// once from outside the scope is not a candidate, and a scope-local search
/// would say it is. Not the whole store: what else is indexed must not change
/// the answer (DEC-074). Scopes in two checkouts are each weighed against
/// their own.
pub(super) fn cmd_dead(out: Output, paths: &[PathBuf]) -> anyhow::Result<ExitCode> {
    let mut checkouts: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    for path in paths {
        let root = named_checkout(path)?;
        match checkouts.iter_mut().find(|(known, _)| *known == root) {
            Some((_, scoped)) => scoped.push(path.clone()),
            None => checkouts.push((root, vec![path.clone()])),
        }
    }
    // Narrower than a whole checkout: whether a sweep's speed or a file's is
    // the one to work on (DEC-932).
    let whole = |path: &Path, root: &Path| {
        std::fs::canonicalize(path).ok() == std::fs::canonicalize(root).ok()
    };
    if checkouts
        .iter()
        .any(|(root, paths)| paths.iter().any(|path| !whole(path, root)))
    {
        crate::usage::flag("scoped");
    }
    let mut store = open_store()?;
    for (root, _) in &checkouts {
        if let Some(code) = autoindex::ensure(out, &store, root, Need::Whole)? {
            return Ok(code);
        }
        if !store.has_checkout(&root.to_string_lossy())? {
            return not_indexed(out, root, &store);
        }
    }
    // Every candidate is a claim that no caller exists anywhere, and a
    // partial index cannot make it: wait for the rest (DEC-320).
    for (root, _) in &checkouts {
        let root = root.to_string_lossy();
        if let Some(warming) = store.warming(&root)? {
            crate::usage::outcome(Outcome::NotIndexed);
            let reason = format!(
                "the index has read {} of {} files, and a caller may be in one not read yet",
                warming.read, warming.of
            );
            match out {
                Output::Text => println!("--dead lists nothing until the index ends: {reason}"),
                _ => emit_json(
                    out,
                    &serde_json::json!({
                        "status": "warming",
                        "repo": root,
                        "reason": reason,
                        "warming": warming_note(&root, &warming),
                        "candidates": [],
                    }),
                )?,
            }
            return Ok(ExitCode::from(2));
        }
    }
    // Every candidate is a claim about every file: read the edits first.
    for (root, _) in &checkouts {
        let probe = probe(&store, root);
        freshen(out, &mut store, root, None, probe);
    }
    // Across checkouts no one root is "here", so text writes every path
    // whole rather than relative to whichever scope came first.
    if let Some((first, _)) = checkouts.first() {
        answering_in(&store, &first.to_string_lossy());
    }
    if checkouts.len() > 1 {
        TEXT_ABSOLUTE.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    let mut rows: Vec<DeadRow> = Vec::new();
    let mut defs: Vec<WrittenDef> = Vec::new();
    let mut scope = 0;
    for (root, scoped) in &checkouts {
        scope += dead_in(&store, root, scoped, &mut rows, &mut defs)?;
    }
    note_candidate_callers(&mut rows, &defs);
    for kind in DeadKind::ALL {
        if rows.iter().any(|row| row.kind == kind) {
            crate::usage::flag(kind.usage_flag());
        }
    }

    let found = !rows.is_empty();
    let summary = DeadSummary::of(&rows);
    if out != Output::Text {
        let answer = serde_json::json!({ "scope": scope, "summary": summary, "candidates": null });
        emit_listing(out, answer, "candidates", &rows)?;
        return Ok(exit_on(found));
    }
    for (at, row) in rows.iter().enumerate() {
        if at > 0 && row.family() != rows[at - 1].family() {
            println!();
        }
        let visibility = match row.visibility {
            Visibility::Public => String::new(),
            other => format!(" ({})", other.as_str()),
        };
        println!(
            "{:<16} {}  {}{visibility}  — {}{}",
            row.tier.as_str(),
            at_line(&row.path, row.line),
            dead_name(row),
            row.reason,
            match row.caveat.as_str() {
                "" if row.confidence == Grade::Lower => "   (lower confidence)".to_string(),
                "" => String::new(),
                why => format!("   (lower confidence: {why})"),
            }
        );
    }
    if !found {
        println!("no candidates in {scope} file(s) read");
        return Ok(exit_on(found));
    }
    let tiers: Vec<String> = DeadTier::ALL
        .iter()
        .map(|tier| (tier, summary.tiers[tier.as_str()]))
        .filter(|(_, n)| *n > 0)
        .map(|(tier, n)| format!("{n} {}", tier.as_str()))
        .collect();
    let constants = rows.iter().filter(|row| row.family() == 2).count();
    let members = rows.iter().filter(|row| row.family() == 1).count();
    let of_them: Vec<String> = [
        (
            members,
            "example groups' lets, subjects, defs or shared groups",
        ),
        (constants, "classes, modules or constants"),
    ]
    .iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} of them {what}"))
    .collect();
    let files: HashSet<&str> = rows.iter().map(|row| row.path.as_str()).collect();
    // The grades count every candidate, so they sit beside the total.
    println!(
        "\n{} candidates in {} file(s) ({scope} read), {} clear and {} lower: {}{}",
        rows.len(),
        files.len(),
        summary.confidence.clear,
        summary.confidence.lower,
        tiers.join(", "),
        match of_them.is_empty() {
            true => String::new(),
            false => format!("; {}", of_them.join(", ")),
        },
    );
    Ok(exit_on(found))
}

/// The class Action Mailer's mailers inherit, whose class side runs an action.
const MAILER: &str = "ActionMailer::Base";

/// How many candidates in each tier, of each kind, and at each confidence.
/// Every tier and kind is present, so a script reads a zero rather than a
/// missing key.
#[derive(Serialize)]
struct DeadSummary {
    candidates: usize,
    tiers: std::collections::BTreeMap<&'static str, usize>,
    kinds: std::collections::BTreeMap<&'static str, usize>,
    confidence: Grades,
}

#[derive(Serialize)]
struct Grades {
    clear: usize,
    lower: usize,
}

impl DeadSummary {
    fn of(rows: &[DeadRow]) -> Self {
        let count = |keep: &dyn Fn(&DeadRow) -> bool| rows.iter().filter(|row| keep(row)).count();
        DeadSummary {
            candidates: rows.len(),
            tiers: DeadTier::ALL
                .iter()
                .map(|tier| (tier.as_str(), count(&|row| row.tier == *tier)))
                .collect(),
            kinds: DeadKind::ALL
                .iter()
                .map(|kind| (kind.as_str(), count(&|row| row.kind == *kind)))
                .collect(),
            confidence: Grades {
                clear: count(&|row| row.confidence == Grade::Clear),
                lower: count(&|row| row.confidence == Grade::Lower),
            },
        }
    }
}

/// A candidate as Ruby's documentation names it: `Widget#save`, or
/// `Widget.build` for a method on the singleton; a class, module or constant
/// by its kind and whole name (`class Admin::Widget`).
fn dead_name(row: &DeadRow) -> String {
    let name = &row.name;
    match &row.detail {
        Detail::Member(member) => members::member_name(row.kind, name, &member.group),
        Detail::SharedGroup(_) => members::member_name(row.kind, name, ""),
        Detail::Constant(_) => match row.owner.as_str() {
            "" => format!("{} {name}", row.kind.as_str()),
            owner => format!("{} {owner}::{name}", row.kind.as_str()),
        },
        Detail::Method(method) => match row.owner.as_str() {
            "" => name.clone(),
            owner if method.singleton => format!("{owner}.{name}"),
            owner => format!("{owner}#{name}"),
        },
    }
}

/// Each method a route reaches, by its owner and name, with the route's
/// file and line (DEC-344).
fn routed_actions(
    tree: &crate::tree::Tree,
    routes: &routes::Routes,
) -> HashMap<(String, String), routes::At> {
    let controllers = routes::Controllers::of(tree);
    let mut routed = HashMap::new();
    for route in &routes.routes {
        let engine = route.engine.as_deref();
        let Some(method) = controllers.action(tree, &route.controllers, engine, &route.action)
        else {
            continue;
        };
        routed
            .entry((method.owner, route.action.clone()))
            .or_insert_with(|| route.at.clone());
    }
    routed
}

/// A method `--dead` weighs, with what its own file says about it.
struct Defined {
    file: String,
    def: crate::core::Def,
    /// What lowers confidence in it, file-wide or its own.
    caveat: String,
    /// Other names its body is called by, and on which side: an `alias`
    /// of it (DEC-316), and a `module_function`'s singleton copy (DEC-361).
    aliases: Vec<(String, bool)>,
    /// A name of it in its file that no rule reads as a call of it: its
    /// position, as written, and whether a send hands it (DEC-343, DEC-662).
    unread_symbol: Vec<(crate::core::Pos, String, bool)>,
    /// Whether its body calls `super`: it overrides something (DEC-365).
    calls_super: bool,
    /// Its file's facts, for what a `def` its scope may not own is on.
    facts: std::sync::Arc<crate::core::Facts>,
}

/// What weighing a candidate reads of files once and keeps: one per worker.
#[derive(Default)]
struct Memo {
    symbols: conventions::Symbols,
    thor_blocks: conventions::ThorBlocks,
    foreign_sends: conventions::ForeignSends,
    gems: entry_points::Gems,
}

/// A literal `def` in scope, candidate or not: where a call is written.
struct WrittenDef {
    path: String,
    start: (u32, u32),
    end: u32,
}

/// `--dead` over the scopes in one checkout, weighed against that checkout:
/// pushes a row per candidate, and each literal `def` in scope to `defs`,
/// and returns how many files were in scope.
fn dead_in(
    store: &Store,
    root: &Path,
    paths: &[PathBuf],
    rows: &mut Vec<DeadRow>,
    defs: &mut Vec<WrittenDef>,
) -> anyhow::Result<usize> {
    let root_str = root.to_string_lossy().into_owned();
    let ours = rows.len();
    let files = ruby_files(paths);
    let mut defined: Vec<Defined> = Vec::new();
    // An example group's own methods, weighed by who reads them (DEC-490).
    let mut group_members: Vec<(String, crate::core::Def)> = Vec::new();
    // Each file's facts, for the members' reader to read rather than parse again.
    let mut scope_facts: Vec<(String, std::sync::Arc<crate::core::Facts>)> = Vec::new();
    // Read and parsed in parallel, weighed in order.
    let parsed: Vec<_> = files
        .par_iter()
        .filter_map(|file| {
            let raw = crate::scan::read_source(file).ok()?;
            let source = extract::ruby_source(&file.to_string_lossy(), &raw).into_owned();
            let mut facts = extract::extract(&source);
            facts.share_nestings();
            let facts = std::sync::Arc::new(facts);
            let symbols = extract::symbol_literals(&source);
            let method_blocks = method_blocks(&source);
            // A dynamic-dispatch marker anywhere in the file lowers confidence
            // for everything in it: these are the shapes that make "no
            // references" a weaker statement, and they are file-wide by nature.
            let markers = dynamic_markers(&source, &facts);
            Some((file, facts, symbols, method_blocks, markers))
        })
        .collect();
    for (file, facts, symbols, method_blocks, (mut risky, sent_names)) in parsed {
        scope_facts.push((file.to_string_lossy().into_owned(), facts.clone()));
        // A string of code not read: its calls are not in the index (DEC-132).
        let unread = facts.ancestry.iter().any(|edge| {
            edge.relation == crate::core::Relation::Dynamic
                && crate::core::Maker::parse(&edge.target)
                    .by
                    .ends_with(" string")
        });
        if unread {
            also(&mut risky, "class_eval string");
        }
        let at = file.to_string_lossy().into_owned();
        defs.extend(
            facts
                .defs
                .iter()
                .filter(|def| def.kind == crate::core::Kind::Method && def.via.is_none())
                .map(|def| WrittenDef {
                    path: at.clone(),
                    start: (def.pos.line, def.pos.col),
                    end: def.end_line,
                }),
        );
        // The file's symbols no rule reads as a method's name (DEC-343).
        let recorded: Vec<crate::core::Pos> = facts
            .calls
            .iter()
            .filter(|c| c.recv == crate::core::RecvShape::Symbol)
            .map(|c| c.pos)
            .collect();
        // And the literal names sent, which none reads as a call (DEC-662).
        let unread_symbols: Vec<Unread> = sent_names
            .into_iter()
            .chain(
                symbols
                    .into_iter()
                    .filter(|(_, pos, _)| !recorded.contains(pos))
                    .map(|(name, pos, _)| Unread {
                        written: format!(":{name}"),
                        name,
                        pos,
                        sent: false,
                    }),
            )
            .collect();
        let unread_calls = &facts.unread_calls;
        // A call of an alias runs its target's body (DEC-316), and so does a
        // call of a `module_function`'s singleton copy (DEC-361).
        let aliases_of = |def: &crate::core::Def| -> Vec<(String, bool)> {
            facts
                .defs
                .iter()
                .filter(|other| other.nesting == def.nesting)
                .filter_map(|other| match other.via.as_deref() {
                    Some("alias" | "alias_method")
                        if other.target.as_deref() == Some(def.name.as_str())
                            && other.singleton == def.singleton =>
                    {
                        Some((other.name.clone(), def.singleton))
                    }
                    Some("module_function")
                        if other.name == def.name && other.singleton && !def.singleton =>
                    {
                        Some((other.name.clone(), true))
                    }
                    _ => None,
                })
                .collect()
        };
        for def in &facts.defs {
            if def.kind != crate::core::Kind::Method {
                continue;
            }
            if crate::resolve::members::is_member(def) {
                if !members::eager(def)
                    && !crate::resolve::members::names_a_named_subject(def, &facts)
                {
                    group_members.push((at.clone(), def.clone()));
                }
                continue;
            }
            // A group's method on its class side is no member any read reaches.
            if def.is_group_member() {
                continue;
            }
            // A schema column is not dead because nothing calls it; that is a
            // fact about the database. Same for anything a macro declared —
            // deleting the method means editing the macro, which is a different
            // question than this one.
            if def.via.is_some() {
                continue;
            }
            // A string of code calls a name of its shape that it spells only
            // in part, which no call site records (DEC-163).
            let mut caveat = risky.clone();
            if let Some(shape) = unread_calls
                .iter()
                .find(|shape| crate::core::shape_matches(shape, &def.name))
            {
                also(&mut caveat, &format!("a string of code calls `{shape}`"));
            }
            let aliases = aliases_of(def);
            // Its own body's `:name` is a value it uses, not a way in.
            let own = def.pos.line..=def.end_line;
            // A sent name first: it speaks beside a call, where a symbol does not.
            let names_it = |u: &&Unread| {
                // A send of an alias runs this body (DEC-316).
                (u.name == def.name || u.sent && aliases.iter().any(|(alias, _)| *alias == u.name))
                    && !own.contains(&u.pos.line)
            };
            let mut unread_symbol: Vec<(crate::core::Pos, String, bool)> = unread_symbols
                .iter()
                .filter(names_it)
                .map(|u| (u.pos, u.written.clone(), u.sent))
                .collect();
            unread_symbol.sort_by_key(|(.., sent)| !sent);
            // A `super` in a `def` nested in its body is that method's.
            let nested = |line: u32| {
                facts.defs.iter().any(|other| {
                    other.kind == crate::core::Kind::Method
                        && (other.pos.line, other.end_line) != (def.pos.line, def.end_line)
                        && own.contains(&other.pos.line)
                        && own.contains(&other.end_line)
                        && (other.pos.line..=other.end_line).contains(&line)
                })
            };
            let defined_in_block = |at: crate::core::Pos| {
                method_blocks.iter().any(|(start, end)| {
                    (start.line, start.col) <= (at.line, at.col)
                        && (at.line, at.col) < (end.line, end.col)
                })
            };
            let calls_super = facts.calls.iter().any(|c| {
                c.recv == crate::core::RecvShape::Super
                    && own.contains(&c.pos.line)
                    && !nested(c.pos.line)
                    && !defined_in_block(c.pos)
            });
            defined.push(Defined {
                file: at.clone(),
                def: def.clone(),
                caveat,
                aliases,
                unread_symbol,
                calls_super,
                facts: facts.clone(),
            });
        }
    }

    let names: Vec<String> = defined.iter().map(|d| d.def.name.clone()).collect();
    // More written calls than this and a name is plainly used — unless the
    // tests write every one, when it may be test-only (DEC-652).
    const PLAINLY_USED: i64 = 8;
    let written_calls = store.written_calls(&root_str, &names, PLAINLY_USED + 1, &in_tests)?;
    let relative = |file: &str| {
        Path::new(file)
            .strip_prefix(root)
            .map_or(file.to_string(), |p| p.to_string_lossy().into_owned())
    };

    // The expensive pass, only for names the cheap one could not clear.
    let tree = build_tree(store, &root_str)?;
    let views = views::Views::read(root);
    let config = config::Config::read(root);
    let generated = generated::Generated::read(root, defined.iter().map(|d| d.file.as_str()));
    let texts = built::Texts::read(root);
    let built = built::Built::read(&texts, &tree);
    let scripts = views::Scripts::read(&texts);
    let routes = routes::Routes::read(root);
    let routed = routed_actions(&tree, &routes);
    let parsed = Parsed::default();
    // The scope's files are parsed already: the callers among them aren't
    // read again.
    for (file, facts) in &scope_facts {
        parsed.hold(relative(file), facts.clone());
    }
    if defined
        .iter()
        .any(|d| !d.def.singleton && d.def.name == "initialize")
    {
        parsed.share_constructions(&tree, store, root, &root_str);
    }
    let parsed = &parsed;
    // Candidates are weighed in parallel, each worker with a connection and
    // memos of its own; rows come back in order.
    let weigh = |store: &Store,
                 memo: &mut Memo,
                 candidate: &Defined|
     -> anyhow::Result<Option<DeadRow>> {
        let Memo {
            symbols,
            thor_blocks,
            foreign_sends,
            gems,
        } = memo;
        let Defined {
            file,
            def,
            caveat: risky,
            aliases,
            unread_symbol,
            calls_super,
            facts,
        } = candidate;
        // The class it is, not the name as written: `Helpers` inside `module
        // Alpha` is `Alpha::Helpers`, and that is what a resolved call names.
        // `def CONF.x` is the constant's, wherever it is written.
        let owner = if crate::query::refs::on_constant(def) {
            tree.def_owner(def)
        } else {
            tree.scope_fqn(&def.nesting)
                .or_else(|| def.nesting.first().cloned())
                .unwrap_or_default()
        };
        let query = refs::Query {
            owner: Some(owner.clone()),
            singleton: def.singleton,
            name: def.name.clone(),
        };
        // `initialize` is written by its every subclass's `super`, which
        // says nothing about this one: its `X.new`s are what count (DEC-541).
        let (written, outside) = written_calls.get(&def.name).copied().unwrap_or((0, 0));
        if written > PLAINLY_USED && outside > 0 && refs::constructor_of(&query).is_none() {
            return Ok(None); // not worth a narrowed search
        }
        let (mut found, mut counts) = gather_refs(
            &tree,
            store,
            root,
            &root_str,
            &query,
            Some(&owner),
            false,
            Some(parsed),
            None,
        )
        .unwrap_or_default();
        for (alias, singleton) in aliases {
            let query = refs::Query {
                owner: query.owner.clone(),
                singleton: *singleton,
                name: alias.clone(),
            };
            let (more, tally) = gather_refs(
                &tree,
                store,
                root,
                &root_str,
                &query,
                Some(&owner),
                false,
                Some(parsed),
                None,
            )
            .unwrap_or_default();
            counts.add(&tally);
            // A symbol names the body under either side's name: a
            // `module_function`'s `:x` is found by both queries.
            for reference in more {
                let same = |r: &&refs::Reference| {
                    (&r.path, r.line, r.col) == (&reference.path, reference.line, reference.col)
                };
                if found.iter().any(|r| same(&r)) {
                    counts.unrecord(&reference);
                } else {
                    found.push(reference);
                }
            }
        }
        // Action Mailer runs an action through its class, whose
        // `method_missing` the index finds nothing behind (DEC-369).
        let constructor = refs::constructor_of(&query).is_some();
        // Ruby makes `initialize` private wherever it is written.
        let public = def.visibility == Visibility::Public && !constructor;
        if !def.singleton && public && tree.inherits(&owner, MAILER) {
            let query = refs::Query {
                owner: query.owner.clone(),
                singleton: true,
                name: def.name.clone(),
            };
            let (all, _) = gather_refs(
                &tree,
                store,
                root,
                &root_str,
                &query,
                Some(&owner),
                true,
                Some(parsed),
                None,
            )
            .unwrap_or_default();
            for mut call in all
                .into_iter()
                .filter(|r| r.ruling == Some(refs::Ruling::NoSuchMethod))
                .filter(|r| {
                    r.receiver_type
                        .as_deref()
                        .is_some_and(|class| class == owner || tree.inherits(class, &owner))
                })
            {
                call.tier = refs::Tier::Confirmed;
                call.ruling = None;
                call.why = "Action Mailer runs the action its class is sent";
                counts.confirmed += 1;
                found.push(call);
            }
        }
        // A bare call in a template that is not a view is any class's, and
        // so, for an `initialize`, are an `X.new` on a value of no known
        // class, a `super` trekr cannot place and a macro's symbol: they keep
        // it alive no more than a grep would, so they are weighed as a caveat
        // instead (DEC-541, DEC-630).
        let unplaced_sites = unplaced_caveat(&mut found, &mut counts, constructor);
        // A `def` its scope may not own (DEC-562). A call of its name whose
        // receiver may be the object was counted above (DEC-796).
        let defined_on = crate::resolve::defined_on(&tree, facts, def, file);
        // An `initialize` in a block whose `self` is not known is an
        // anonymous class's (`Class.new do`), built through whatever holds
        // it: nothing typed can say it is unused.
        if constructor && defined_on.is_some() {
            return Ok(None);
        }
        // A symbol a send is handed runs the method: a call, where a
        // macro's symbol is only its name (DEC-664).
        let mut sent_here: Vec<(String, crate::core::Pos)> = Vec::new();
        let at = |r: &refs::Reference| crate::core::Pos {
            line: r.line,
            col: r.col,
        };
        // Its body runs as itself, or as an alias or a `module_function`'s
        // copy, whose references are among these.
        let runs_as: Vec<(&str, bool)> = std::iter::once((def.name.as_str(), def.singleton))
            .chain(aliases.iter().map(|(name, side)| (name.as_str(), *side)))
            .collect();
        for reference in found.iter_mut().filter(|r| r.receiver == "symbol") {
            let Some(facts) = parsed.get(&reference.path) else {
                continue;
            };
            match sent_symbol(&tree, &facts, reference, &owner, &runs_as) {
                Some(Ran::Untyped) => {
                    reference.receiver = "send";
                    sent_here.push((reference.path.clone(), at(reference)));
                }
                Some(Ran::Typed(class)) => {
                    sent_here.push((reference.path.clone(), at(reference)));
                    reference.receiver = "send";
                    reference.receiver_type = Some(class);
                    reference.tier = refs::Tier::Confirmed;
                    counts.possible = counts.possible.saturating_sub(1);
                    counts.confirmed += 1;
                }
                None => {}
            }
        }
        let live = refs::liveness(&found, &counts);
        // Every way in — call, symbol, `super` — is written in a test, and
        // the method is not a test's own helper: it runs in the suite and
        // nowhere else (DEC-652).
        let ways_in: Vec<&refs::Reference> = found
            .iter()
            .filter(|r| r.tier != refs::Tier::Excluded)
            .collect();
        // A Ruby script the index does not read (`exe/tool`) writing its
        // name is untyped, as a view's word is: a caveat below, not a way in.
        let tests_only = !ways_in.is_empty()
            && ways_in.iter().all(|r| in_tests(&r.path))
            && !in_tests(&relative(file));
        let seen = live.tier.map(DeadTier::from);
        // A name plainly used by its count was searched only in case the
        // tests are all that use it: any other answer stays as the count had it.
        let plainly_used = written > PLAINLY_USED && !constructor;
        if (seen.is_none() || plainly_used) && !tests_only {
            return Ok(None);
        }
        // An `initialize` one `X.new` reaches is how a class is built, not a
        // method to inline; one only subclasses' `super`s reach belongs to an
        // abstract class. Only one nothing reaches is a candidate.
        if constructor && seen != Some(DeadTier::Unreferenced) {
            return Ok(None);
        }
        // Whoever calls the method this overrides may run it instead, and
        // that is often a framework the checkout never names (DEC-121) —
        // but `Class#new` runs a class's own `initialize`, never one it
        // overrides, so for one that is a fact and not a way in.
        let overrides = crate::resolve::overridden(&tree, def, file, defined_on.as_ref());
        let seen = match seen {
            Some(DeadTier::Unreferenced) if !overrides.is_empty() && !constructor => {
                Some(DeadTier::Override)
            }
            seen => seen,
        };
        // A controller's public action a route reaches is reached by
        // convention, as a symbol handed to a macro is (DEC-344); so is a
        // concern's, which is the action of the controllers that include it.
        let controller = |class: &str| class.ends_with("Controller");
        let action = !def.singleton
            && public
            && (controller(&owner) || tree.includers_of(&owner).iter().any(|c| controller(c)));
        let route = action
            .then(|| routed.get(&(owner.clone(), def.name.clone())))
            .flatten();
        // A library that calls it by a name it builds (DEC-362, DEC-371).
        let convention =
            ((matches!(seen, Some(DeadTier::Unreferenced | DeadTier::Override)) || tests_only)
                && !def.singleton)
                .then(|| {
                    conventions::serializer_include(&tree, &owner, &def.name, &mut *symbols)
                        .or_else(|| {
                            let at = (file.as_str(), def.pos.line);
                            conventions::thor_command(&tree, &owner, public, at, &mut *thor_blocks)
                                .or_else(|| {
                                    conventions::pundit_predicate(
                                        &tree, &owner, &def.name, public, &root_str,
                                    )
                                })
                                .or_else(|| {
                                    let at = relative(file);
                                    conventions::test_method(&tree, &owner, &def.name, public, &at)
                                })
                        })
                })
                .flatten();
        // A way in production may take — a route, a library's convention,
        // the method it overrides, a `super` into one not indexed, Ruby's
        // protocol — outranks the tests: the row keeps the tier it had
        // without them (DEC-652).
        let reached_otherwise = route.is_some()
            || convention.is_some()
            || !overrides.is_empty()
            || *calls_super
            || refs::protocol_hook(&def.name, def.singleton).is_some();
        let tier = match seen {
            _ if tests_only && !reached_otherwise => DeadTier::TestOnly,
            Some(DeadTier::Unreferenced | DeadTier::Override)
                if route.is_some() || convention.is_some() =>
            {
                DeadTier::ConventionOnly
            }
            _ if plainly_used => return Ok(None),
            Some(tier) => tier,
            None => return Ok(None),
        };
        let convention = convention
            .filter(|_| matches!(seen, Some(DeadTier::Unreferenced | DeadTier::Override)));
        // The one written call a single caller has: whether it certainly
        // reaches this method is the difference between inlining it and
        // checking an untyped receiver first.
        let single_call = (tier == DeadTier::SingleCaller)
            .then(|| found.iter().find(|r| refs::is_written_call(r)))
            .flatten();
        let caller = single_call.map(|r| DeadCaller {
            path: format!("{root_str}/{}", r.path),
            line: r.line,
            col: r.col,
            tier: r.tier,
        });
        // Its only evidence of use is a call that may be another method's:
        // that is weaker than a clear single caller, and says why.
        let mut risky = risky.clone();
        // Nothing seen constructs it, and a class is constructed wherever it
        // is handed, by name: always graded lower (DEC-541). A class row is
        // lower only on evidence now (DEC-654); this is not re-measured.
        if constructor {
            let ancestors = tree.ancestors(&owner);
            let exception = |name: &str| matches!(name, "Exception" | "StandardError");
            let how = if ancestors
                .chain
                .iter()
                .map(crate::tree::Fqn::as_str)
                .chain(ancestors.unresolved.iter().map(String::as_str))
                .any(exception)
            {
                "an exception class, which `raise` constructs from its name"
            } else if ancestors.chain.iter().any(|a| a == "Singleton") {
                "a Singleton, which `instance` constructs"
            } else if tree.kind_of(&owner) == Some("module") {
                "a module's, which runs when a class that mixes it in is constructed"
            } else {
                "a class may be constructed by whatever it is handed to — a library, a registry"
            };
            also(&mut risky, how);
        }
        if let Some(unplaced) = &unplaced_sites {
            also(&mut risky, unplaced);
        }
        if caller
            .as_ref()
            .is_some_and(|c| c.tier == refs::Tier::Possible)
        {
            also(&mut risky, "untyped caller");
        }
        if tier != DeadTier::Override && !constructor && !overrides.is_empty() {
            also(&mut risky, &format!("overrides {}", overrides.join(", ")));
        }
        let elsewhere = match (&defined_on, &def.unsettled) {
            (Some(DefinedOn::Object(of)), _) => Some(format!("defined on one `{of}` object")),
            (Some(DefinedOn::Unknown), Some(crate::core::Unsettled::Object { local, .. })) => Some(
                format!("defined on the object `{local}` holds, which trekr cannot type"),
            ),
            (Some(DefinedOn::Unknown), _) => {
                Some("defined in a block whose `self` trekr cannot pin down".to_string())
            }
            (None, _) => None,
        };
        if let Some(elsewhere) = elsewhere {
            also(&mut risky, &elsewhere);
        }
        // An ancestor not indexed may call it, and a `super` says one is
        // there (DEC-365). A test-only row claims no caller outside the
        // tests, so what may call it outside them is weighed as for none.
        let uncalled = matches!(tier, DeadTier::Unreferenced | DeadTier::TestOnly);
        if uncalled {
            // A name the tree knows is no unseen ancestor: two declarations
            // of the owner (`User = Data.define` in a script) leave the
            // other's superclass unresolved, though it is indexed.
            let unseen: Vec<String> = tree
                .ancestors(&owner)
                .unresolved
                .iter()
                .filter(|name| !tree.is_known(name))
                .cloned()
                .collect();
            if !unseen.is_empty() {
                also(
                    &mut risky,
                    &format!(
                        "an ancestor trekr has not indexed ({}) may call it",
                        unseen.join(", ")
                    ),
                );
            }
            // A `super` that lands on an indexed method says nothing unseen.
            if *calls_super && overrides.is_empty() {
                also(
                    &mut risky,
                    "it calls `super`, so it overrides a method trekr has not indexed",
                );
            }
            if public
                && !def.singleton
                && let Some((path, line)) = foreign_sends.of(&tree, &owner)
            {
                also(
                    &mut risky,
                    &format!(
                        "an ancestor outside the checkout sends `self` a name it computes ({path}:{line})"
                    ),
                );
            }
        }
        // A call of its name ruled out on a `self` trekr cannot name may be
        // its: Rails mixes every app/helpers module into one view context, so
        // a helper's call with no receiver may reach another's (DEC-368), and
        // in a module nothing indexed includes `self` is whatever instance
        // runs it — a condition lambda the module hands a macro (DEC-380).
        let helper = |path: &str| path.split('/').any(|dir| dir == "helpers");
        let mut unplaced = None;
        // The overrides a call of its name lands on, in a subclass: each call
        // that would run it runs one of them instead (DEC-491). Not an
        // `initialize`'s: a subclass's own calls `super`, and nothing calls
        // one with no receiver.
        let mut shadowing: Vec<String> = Vec::new();
        if uncalled && !def.singleton && !constructor && counts.excluded > 0 {
            let (all, _) = gather_refs(
                &tree,
                store,
                root,
                &root_str,
                &query,
                Some(&owner),
                true,
                Some(parsed),
                None,
            )
            .unwrap_or_default();
            for call in all
                .iter()
                .filter(|r| r.ruling == Some(refs::Ruling::DifferentOwner))
            {
                if tier == DeadTier::Unreferenced
                    && let Some(landed) = call.owner.as_deref()
                    && tree.inherits(landed, &owner)
                {
                    let at = format!("{landed}#{}", def.name);
                    if !shadowing.contains(&at) {
                        shadowing.push(at);
                    }
                }
            }
            let helper_caller = all.iter().find(|r| {
                helper(file)
                    && r.tier == refs::Tier::Excluded
                    && r.receiver == "implicit"
                    && r.path.starts_with("app/helpers/")
                    && !file.ends_with(&r.path)
            });
            // An instance's `self`: a module's own `def self.` knows its.
            let on_instance = |r: &refs::Reference| {
                parsed.get(&r.path).is_some_and(|facts| {
                    facts
                        .calls
                        .iter()
                        .find(|c| c.pos.line == r.line && c.pos.col == r.col)
                        .is_some_and(|call| !call.singleton)
                })
            };
            let unknown_self = || {
                all.iter().find(|r| {
                    r.ruling == Some(refs::Ruling::NoSuchMethod)
                        && matches!(r.receiver, "implicit" | "self")
                        && r.receiver_type.as_deref().is_some_and(|module| {
                            tree.kind_of(module) == Some("module")
                                && tree.includers_of(module).is_empty()
                        })
                        && on_instance(r)
                })
            };
            if let Some(caller) = helper_caller {
                unplaced = Some(format!(
                    "called with no receiver in {}:{}, a helper Rails mixes into the same views",
                    caller.path, caller.line
                ));
            } else if let Some(caller) = unknown_self() {
                unplaced = Some(format!(
                    "called with no receiver at {}:{}, in a module nothing indexed includes, \
                     so its `self` is not known",
                    caller.path, caller.line
                ));
            } else if let Some(caveat) = mixed_in_at_runtime(&tree, &owner, &all) {
                unplaced = Some(caveat);
            } else if let Some(caller) =
                all.iter().find(|r| r.ruling == Some(refs::Ruling::Private))
            {
                // A caller Ruby refuses is a call someone meant: the
                // visibility trekr read is what rules it out (DEC-914).
                unplaced = Some(format!(
                    "called at {}:{} on a receiver Ruby refuses it for its visibility",
                    caller.path, caller.line
                ));
            }
        }
        if let Some(unplaced) = &unplaced {
            also(&mut risky, unplaced);
        }
        // A gem of the bundle calls the name on an object it is handed: an
        // instance's method, since such a call's receiver is a value (DEC-367).
        if uncalled
            && !def.singleton
            && let Some((gem, n)) = store.bundle_calls(&root_str, &def.name)?
        {
            let gem = Path::new(&gem)
                .file_name()
                .map_or(gem.clone(), |name| name.to_string_lossy().into_owned());
            also(
                &mut risky,
                &format!(
                    "a gem in the bundle calls a method of this name ({gem}, {n} {})",
                    if n == 1 { "site" } else { "sites" }
                ),
            );
        }
        // Reached from outside the repo: kept, graded lower, and said what
        // would settle it (DEC-657). A `module_function`'s singleton copy is
        // public, whatever the instance copy is (DEC-361); RDoc documents a
        // protected method (its default visibility), and one marked `:doc:`,
        // private or underscored.
        let module_function = !def.singleton
            && aliases
                .iter()
                .any(|(name, singleton)| *singleton && *name == def.name);
        let protected = def.visibility == Visibility::Protected && !constructor;
        let documented = !constructor && gems.doc_directive(file, def.pos.line);
        // A top-level `def` is private to Object, and so callable anywhere.
        let top_level = owner.is_empty() && !def.singleton && defined_on.is_none();
        let entry_point = if route.is_some() {
            Some(EntryPoint::Route)
        } else if (public || protected || module_function || documented || top_level)
            && (!owner.is_empty() || top_level)
            && (documented || !entry_points::underscored(&def.name))
            && gems.in_gem_lib(root, file)
            && !gems.internal_method(&tree, &root_str, &owner, file, def.pos.line)
        {
            Some(EntryPoint::Api)
        } else {
            None
        };
        // Callers `--dead` cannot see, named where it can say which (DEC-315).
        if let Some(caller) = refs::protocol_hook(&def.name, def.singleton) {
            also(&mut risky, &format!("a hook {caller} calls by name"));
        }
        if let Some(template) = views.naming(&def.name) {
            also(
                &mut risky,
                &format!("named in a view ({template}), which is not read"),
            );
        }
        if let Some(script) = scripts.naming(&def.name) {
            also(
                &mut risky,
                &format!("named in a script ({script}), which is not read"),
            );
        }
        if let Some(at) = config.naming(&def.name) {
            also(
                &mut risky,
                &format!("named in config ({at}), which is not read"),
            );
        }
        if let Some(how) = generated.why(file) {
            also(
                &mut risky,
                &format!("in generated code ({how}), which its runtime may call generically"),
            );
        }
        if !def.singleton && conventions::assigned_writer(&tree, &owner, &def.name, public) {
            also(
                &mut risky,
                "a writer Active Model's `assign_attributes` calls by name",
            );
        }
        if let Some(why) = built.reaching(&tree, &owner, &runs_as, &relative(file)) {
            also(&mut risky, &why);
        }
        // A symbol in its own file that no rule reads as its name may still
        // be how it is reached: say so, rather than that no symbol names it.
        let uncalled_or_override = uncalled || tier == DeadTier::Override;
        // A sent name runs it, so it says so even beside one call.
        let unread_symbol = unread_symbol
            .iter()
            .filter(|(.., sent)| uncalled_or_override || *sent)
            // Not one read as a call of it after all (DEC-664).
            .find(|(pos, ..)| !sent_here.contains(&(relative(file), *pos)));
        // An action no route read reaches may be reached by one not read.
        if action
            && route.is_none()
            && uncalled_or_override
            && let Some(unread) = routes.unread_reason()
        {
            also(
                &mut risky,
                &format!("a public action routes may reach ({unread})"),
            );
        }
        if let Some((pos, written, _)) = unread_symbol {
            also(
                &mut risky,
                &format!("`{written}` at line {} is not read as a call", pos.line),
            );
        }
        // A macro's symbol typed to this very method runs it besides its one
        // call; one matched by name alone says too little (DEC-664).
        if tier == DeadTier::SingleCaller
            && let Some((symbol, namer)) =
                found
                    .iter()
                    .filter(|r| r.receiver == "symbol")
                    .find_map(|r| {
                        let facts = parsed.get(&r.path)?;
                        typed_symbol(&tree, &facts, r, &owner, &runs_as).map(|namer| (r, namer))
                    })
        {
            also(
                &mut risky,
                &format!("{namer} names it too, at {}:{}", symbol.path, symbol.line),
            );
        }
        if let Some(entry) = entry_point {
            also(&mut risky, &entry.caveat(true));
        }
        let shadowed =
            tier == DeadTier::Unreferenced && unplaced.is_none() && !shadowing.is_empty();
        let tier = if shadowed { DeadTier::Shadowed } else { tier };
        let reason = match (tier, &caller) {
            (DeadTier::Shadowed, _) => format!(
                "no call reaches it: every call of its name lands on an override in a subclass, {}",
                shadowing.join(", ")
            ),
            (DeadTier::Unreferenced, _) if unplaced.is_some() => {
                "no call trekr can place on it, nor a symbol or `super`, names it".to_string()
            }
            (DeadTier::Unreferenced, _) if unread_symbol.is_some() => {
                "no call or `super` names it, nor a symbol trekr reads as a call".to_string()
            }
            (DeadTier::Unreferenced, _) if action && routes.files > 0 => {
                "no call, symbol, `super` or route names it".to_string()
            }
            (DeadTier::Unreferenced, _) => "no call, symbol or `super` names it".to_string(),
            (DeadTier::TestOnly, _) => {
                let first = ways_in
                    .iter()
                    .min_by_key(|r| (&r.path, r.line))
                    .expect("a test-only row has a reference");
                format!(
                    "referenced only from tests ({}, first at {}:{})",
                    ways_in.len(),
                    first.path,
                    first.line
                )
            }
            (DeadTier::Override, _) => format!(
                "no call names it, but it overrides {}, so a call of that may run it",
                overrides.join(", ")
            ),
            (DeadTier::ConventionOnly, _) if convention.is_some() => {
                convention.as_ref().expect("checked").reason.clone()
            }
            (DeadTier::ConventionOnly, _) => match (live.by_symbol, route) {
                (0, Some((path, line))) => format!("named only by a route, at {path}:{line}"),
                (n, Some((path, line))) => format!(
                    "named only by a symbol handed to a macro ({n}) and a route, at {path}:{line}"
                ),
                (n, None) => format!("named only by a symbol handed to a macro ({n})"),
            },
            (DeadTier::SuperOnly, _) => format!(
                "reached only by `super` from {}",
                live.super_from.join(", ")
            ),
            (_, Some(caller)) if caller.tier == refs::Tier::Confirmed => {
                format!("one call, at {}", at_line(&caller.path, caller.line))
            }
            (_, Some(caller)) => format!(
                "one possible call, at {}: {}",
                at_line(&caller.path, caller.line),
                match single_call {
                    // A call found by where it runs says how (DEC-499).
                    Some(r) if r.from.is_some() || r.receiver_type.is_some() => r.why,
                    _ => "its receiver is untyped",
                }
            ),
            _ => String::new(),
        };
        // A method of one object is that object's class's, as a caller sees it.
        let (owner, singleton) = match &defined_on {
            Some(DefinedOn::Object(of)) => (public_name(of).to_string(), false),
            _ => (owner, def.singleton),
        };
        let confidence = match risky.is_empty() && tier != DeadTier::Override {
            true => Grade::Clear,
            false => Grade::Lower,
        };
        let row = DeadRow {
            kind: DeadKind::Method,
            name: def.name.clone(),
            owner,
            visibility: def.visibility,
            path: file.clone(),
            line: def.pos.line,
            col: def.pos.col,
            tier,
            confidence,
            caveat: risky,
            reason,
            detail: Detail::Method(MethodDetail {
                singleton,
                end_line: def.end_line,
                confirmed: counts.confirmed,
                possible: counts.possible,
                symbol_refs: live.by_symbol,
                super_refs: live.by_super,
                super_from: live.super_from,
                test_refs: ways_in.iter().filter(|r| in_tests(&r.path)).count(),
                mentions_by_name: written,
                overrides,
                overridden_by: shadowing,
                caller,
                cascaded_from: None,
                route: route.cloned().map(|(path, line)| Site { path, line }),
                convention: convention.as_ref().map(ConventionSite::of),
                entry_point,
                test_sites: (tier == DeadTier::TestOnly).then(|| {
                    let mut sites: Vec<dead_tests::TestSite> = ways_in
                        .iter()
                        .map(|r| dead_tests::TestSite {
                            path: format!("{root_str}/{}", r.path),
                            line: r.line,
                            col: r.col,
                            example: None,
                            group: None,
                        })
                        .collect();
                    sites.sort_by(|a, b| (&a.path, a.line, a.col).cmp(&(&b.path, b.line, b.col)));
                    sites
                }),
            }),
        };
        Ok(Some(row))
    };
    let first = store
        .reopener()
        .and_then(|open| open().ok().map(|worker| (open, worker)));
    let mut gems = match first {
        // An in-memory store has one connection, and so one worker; so does
        // a store that refuses a second, which answers the same, only slower.
        None => {
            let mut memo = Memo::default();
            for candidate in &defined {
                rows.extend(weigh(store, &mut memo, candidate)?);
            }
            memo.gems
        }
        Some((open, worker)) => {
            // Each worker's memo reads a gem's files through one `Lines`: the
            // namespaces every candidate asks about are opened in many files.
            let lines = std::sync::Arc::new(entry_points::Lines::default());
            let memo = || Memo {
                gems: entry_points::Gems::reading(lines.clone()),
                ..Memo::default()
            };
            let idle = std::sync::Mutex::new(vec![(worker, memo())]);
            let weighed: Vec<Option<DeadRow>> = defined
                .par_iter()
                .map(|candidate| {
                    let taken = idle.lock().expect("unpoisoned").pop();
                    let (store, mut memo) = match taken {
                        Some(worker) => worker,
                        None => (open()?, memo()),
                    };
                    let row = weigh(&store, &mut memo, candidate);
                    idle.lock().expect("unpoisoned").push((store, memo));
                    row
                })
                .collect::<anyhow::Result<_>>()?;
            rows.extend(weighed.into_iter().flatten());
            idle.into_inner()
                .expect("unpoisoned")
                .pop()
                .map(|(_, memo)| memo.gems)
                .unwrap_or_default()
        }
    };
    let checkout_files = crate::query::members::CheckoutFiles::new(store, root, &root_str);
    for (file, facts) in scope_facts {
        checkout_files.hold(&relative(&file), facts);
    }
    let scope: Vec<(String, String)> = files
        .iter()
        .map(|file| file.to_string_lossy().into_owned())
        .map(|file| (file.clone(), relative(&file)))
        .collect();
    // A shared group nothing includes goes with its own members (DEC-493).
    let mut shared_rows = Vec::new();
    let unincluded = members::dead_shared_groups(&checkout_files, &scope, &mut shared_rows);
    let context = crate::resolve::members::Context::new(&tree, &checkout_files);
    dead_tests::place(&checkout_files, &root_str, &mut rows[ours..]);
    for (file, def) in &group_members {
        let relative = relative(file);
        let in_unincluded = !unincluded.is_empty()
            && crate::resolve::members::Files::facts(&checkout_files, &relative).is_some_and(
                |facts| {
                    crate::resolve::members::shared_group_of(&relative, def, &facts)
                        .is_some_and(|module| unincluded.contains(&module))
                },
            );
        if in_unincluded {
            continue;
        }
        if let Some(row) = members::dead_row(&context, file, &relative, def) {
            rows.push(row);
        }
    }
    rows.extend(shared_rows);
    let sources = dead_consts::Sources {
        routes: &routes,
        views: &views,
        config: &config,
        texts: &texts,
        gems: &mut gems,
    };
    dead_consts::dead_constants(&tree, store, root, &files, sources, rows)?;
    Ok(files.len())
}

/// A method whose only caller is itself a candidate is `single-caller`, and
/// says so on the row, where the next question is asked. When that caller
/// is `clear` and nothing calls it, or only tests do, and this row is
/// `clear` too, with no `super` or symbol besides, deleting the caller
/// leaves this one unreferenced:
/// the row names it in `cascaded_from` (DEC-680). One step only, so a
/// cycle, or a chain whose top is no such root, frees nothing.
fn note_candidate_callers(rows: &mut [DeadRow], defs: &[WrittenDef]) {
    let spans = caller_spans(rows, defs);
    for row in rows.iter_mut() {
        let clear = row.confidence == Grade::Clear;
        let Detail::Method(MethodDetail {
            caller: Some(caller),
            cascaded_from,
            super_refs,
            symbol_refs,
            ..
        }) = &mut row.detail
        else {
            continue;
        };
        // An override's `super` or a symbol still reaches it once the root
        // is gone: the one call must be the only way in.
        let only_way_in = *super_refs == 0 && *symbol_refs == 0;
        // The innermost: a call in a `def` nested in another is the inner's.
        // A def's end has no column, so two that tie may each hold the call,
        // and one on the line a def ends may follow its `end` (DEC-751).
        let around: Vec<&Span> = spans
            .get(caller.path.as_str())
            .into_iter()
            .flatten()
            .filter(|s| s.start <= (caller.line, caller.col) && caller.line <= s.end)
            .collect();
        if around.iter().any(|s| s.end == caller.line) {
            continue;
        }
        let Some(narrowest) = around.iter().map(|s| s.end - s.start.0).min() else {
            continue;
        };
        let [within] = around[..]
            .iter()
            .filter(|s| s.end - s.start.0 == narrowest)
            .collect::<Vec<_>>()[..]
        else {
            continue;
        };
        let Some(name) = &within.name else {
            continue;
        };
        // A `clear` row's one call certainly reaches it: a possible one is lower.
        let root = within.root.as_ref().filter(|_| clear && only_way_in);
        let what = match root {
            Some(root) => root.tier.as_str(),
            None => "a candidate",
        };
        *cascaded_from = root.cloned().map(Box::new);
        row.reason = format!("{}; its caller, {name}, is itself {what}", row.reason);
    }
}

/// A def a candidate's one call may be written in.
struct Span {
    start: (u32, u32),
    end: u32,
    /// The candidate's name; `None` for a live def.
    name: Option<String>,
    root: Option<Cascade>,
}

/// Every candidate's span, and every live def's in a file a candidate is
/// called from, by path: each row looks up only its caller's file.
fn caller_spans(rows: &[DeadRow], defs: &[WrittenDef]) -> HashMap<String, Vec<Span>> {
    let mut spans: HashMap<&str, Vec<Span>> = HashMap::new();
    for row in rows {
        let root = (matches!(row.detail, Detail::Method(_))
            && matches!(row.tier, DeadTier::Unreferenced | DeadTier::TestOnly)
            && row.confidence == Grade::Clear)
            .then(|| Cascade {
                name: dead_name(row),
                path: row.path.clone(),
                line: row.line,
                tier: row.tier,
            });
        spans.entry(row.path.as_str()).or_default().push(Span {
            start: (row.line, row.col),
            end: row.end_line().unwrap_or(0),
            name: Some(row.name.clone()),
            root,
        });
    }
    // A live def may be the innermost around the call, or tie with a
    // candidate for it: either way no candidate certainly holds it.
    let calling: HashSet<&str> = rows
        .iter()
        .filter_map(|row| match &row.detail {
            Detail::Method(MethodDetail {
                caller: Some(caller),
                ..
            }) => Some(caller.path.as_str()),
            _ => None,
        })
        .collect();
    let candidates: HashSet<(&str, (u32, u32))> = rows
        .iter()
        .map(|row| (row.path.as_str(), (row.line, row.col)))
        .collect();
    for def in defs {
        let path = def.path.as_str();
        if calling.contains(path) && !candidates.contains(&(path, def.start)) {
            spans.entry(path).or_default().push(Span {
                start: def.start,
                end: def.end,
                name: None,
                root: None,
            });
        }
    }
    spans
        .into_iter()
        .map(|(path, spans)| (path.to_owned(), spans))
        .collect()
}

/// `path:line`, as text shows a path.
fn at_line(path: &str, line: u32) -> String {
    format!("{}:{line}", shown(path))
}

/// Ruby files under these paths, each once: the same file named twice — a
/// path repeated, a directory and a file in it, a symlink and its target —
/// is one file in scope, and would otherwise be two candidates.
fn ruby_files(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    ruby_files_under(paths)
        .into_iter()
        .map(|file| std::fs::canonicalize(&file).unwrap_or(file))
        .filter(|file| seen.insert(file.clone()))
        .collect()
}

/// Ruby files under these paths, a task file's `.rake` included, following
/// directories one level of recursion.
fn ruby_files_under(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for path in paths {
        if path.is_file() {
            found.push(path.clone());
            continue;
        }
        let Ok(walk) = std::fs::read_dir(path) else {
            continue;
        };
        // Rows come out in file order, and readdir's is the filesystem's own:
        // without a sort, the same checkout answers differently on another OS.
        let mut children: Vec<PathBuf> = walk.flatten().map(|entry| entry.path()).collect();
        children.sort();
        for child in children {
            if child.is_dir() {
                found.extend(ruby_files_under(&[child]));
            } else if child.extension().is_some_and(|e| e == "rb" || e == "rake") {
                found.push(child);
            }
        }
    }
    found
}

/// Where each block handed to `define_method` or `define_singleton_method`
/// starts and ends, sent by name (`send(:define_method, :x) { … }`) or not:
/// a `super` in one is the defined method's, not the method around it.
fn method_blocks(source: &[u8]) -> Vec<(crate::core::Pos, crate::core::Pos)> {
    use crate::extract::line_index::LineIndex;
    use ruby_prism::Visit;
    struct Blocks<'a> {
        lines: &'a LineIndex,
        found: Vec<(crate::core::Pos, crate::core::Pos)>,
    }
    impl<'pr> Visit<'pr> for Blocks<'_> {
        fn visit_call_node(&mut self, call: &ruby_prism::CallNode<'pr>) {
            let defines =
                |name: &[u8]| matches!(name, b"define_method" | b"define_singleton_method");
            let sent = matches!(
                call.name().as_slice(),
                b"send" | b"public_send" | b"__send__"
            ) && call
                .arguments()
                .and_then(|args| args.arguments().iter().next())
                .and_then(|first| first.as_symbol_node())
                .is_some_and(|symbol| defines(symbol.unescaped()));
            if (sent || defines(call.name().as_slice()))
                && let Some(block) = call.block().and_then(|b| b.as_block_node())
            {
                let span = block.location();
                self.found.push((
                    self.lines.pos(span.start_offset()),
                    self.lines.pos(span.end_offset()),
                ));
            }
            ruby_prism::visit_call_node(self, call);
        }
    }
    if !source.windows(7).any(|w| w == b"define_") {
        return Vec::new();
    }
    let parsed = crate::prism::parse(source);
    let lines = LineIndex::new(source);
    let mut blocks = Blocks {
        lines: &lines,
        found: Vec::new(),
    };
    blocks.visit(&parsed.node());
    blocks.found
}

/// Adds one reason to a caveat's list.
fn also(caveat: &mut String, more: &str) {
    if !caveat.is_empty() {
        caveat.push_str(", ");
    }
    caveat.push_str(more);
}

/// Shapes that make "no references found" a weaker statement, named so the
/// answer can say which one it saw rather than hedging in general.
/// With the markers, each literal name a send hands.
fn dynamic_markers(source: &[u8], facts: &crate::core::Facts) -> (String, Vec<Unread>) {
    use crate::core::SentName;
    let text = String::from_utf8_lossy(source);
    let mut computed: Vec<&str> = facts.spelled_sends.clone();
    let mut named = Vec::new();
    // A `method(x)` handle kept to run later runs nothing here.
    for send in facts.sends.iter().filter(|send| send.run) {
        let (name, written) = match &send.name {
            SentName::Computed | SentName::Shape(_) => {
                computed.push(send.by);
                continue;
            }
            // One the index reads as a call says so only where `--dead`
            // finds no call of it there (DEC-664).
            SentName::Symbol(name) => (name, format!(":{name}")),
            SentName::String(name) => (name, format!("\"{name}\"")),
        };
        named.push(Unread {
            name: name.clone(),
            pos: send.pos,
            written,
            sent: true,
        });
    }
    let mut markers: Vec<&str> = BY_NAME
        .iter()
        .copied()
        .filter(|by| computed.contains(by))
        .collect();
    markers.extend(
        ["method_missing", "define_method", "const_get"]
            .into_iter()
            .filter(|marker| text.contains(marker)),
    );
    (markers.join(", "), named)
}

/// What a symbol reference sent by name runs, if it runs `owner`'s method.
enum Ran {
    /// Sent to a receiver no rung types: possibly this one.
    Untyped,
    /// Sent to this class, whose lookup finds `owner`'s method.
    Typed(String),
}

/// Whether a symbol reference is a send's (DEC-664), and what it runs: not
/// `owner`'s method when sent to a class whose lookup finds another, nor a
/// singleton's when sent on the class (`send(:x)` in its body).
fn sent_symbol(
    tree: &Tree,
    facts: &crate::core::Facts,
    reference: &crate::resolve::refs::Reference,
    owner: &str,
    runs_as: &[(&str, bool)],
) -> Option<Ran> {
    let at = crate::core::Pos {
        line: reference.line,
        col: reference.col,
    };
    let send = facts
        .sends
        .iter()
        .find(|send| send.pos == at && run_by_index(send))?;
    let symbol = facts
        .calls
        .iter()
        .find(|c| c.pos == at && c.recv == crate::core::RecvShape::Symbol)?;
    let name = symbol.name.as_str();
    // `public_send` and ActiveSupport's `try` run no private or protected
    // method; a send of a send runs it by the inner one.
    let by = send.relayed.unwrap_or(send.by);
    let runs_here = |runs: &crate::tree::MethodDef| {
        (runs.visibility == Visibility::Public || by == "send" || by == "__send__")
            && runs.owner == owner
            && runs_as.contains(&(name, runs.singleton))
    };
    // A name handed on carries no typed call of its own (DEC-093): its
    // receiver is the outer send's, as written.
    if send.relayed.is_some() {
        use crate::core::SentTo;
        return match &send.to {
            SentTo::Value => Some(Ran::Untyped),
            SentTo::Own => {
                let scope = tree.scope_fqn(&send.nesting)?;
                [false, true]
                    .into_iter()
                    .filter_map(|side| tree.lookup_self(&scope, side, name))
                    .any(|runs| runs_here(&runs))
                    .then_some(Ran::Untyped)
            }
            SentTo::Constant(written) | SentTo::Made(written) => {
                let class = tree.resolve(written, &send.nesting).fqn?;
                let singleton = matches!(send.to, SentTo::Constant(_));
                let runs = tree.lookup_self(&class, singleton, name)?;
                runs_here(&runs).then_some(Ran::Typed(class))
            }
        };
    }
    let Some(sent) = symbol.stands_for.as_deref() else {
        return Some(Ran::Untyped);
    };
    let Some(class) = crate::resolve::receiver_type(tree, facts, sent, &reference.path) else {
        return Some(Ran::Untyped);
    };
    let runs = tree.lookup_self(&class.fqn, class.singleton, name)?;
    if runs.visibility != Visibility::Public && by != "send" && by != "__send__" {
        return None;
    }
    match (
        runs.owner == owner && runs_as.contains(&(name, runs.singleton)),
        class.ambiguous,
    ) {
        (true, false) => Some(Ran::Typed(class.fqn)),
        (true, true) => Some(Ran::Untyped),
        (false, _) => None,
    }
}

/// What names this method by a symbol typed to it (DEC-093) — a macro in
/// its own class (`before_action :x`), or a test double replacing it — as
/// a caveat words it.
fn typed_symbol(
    tree: &Tree,
    facts: &crate::core::Facts,
    reference: &crate::resolve::refs::Reference,
    owner: &str,
    runs_as: &[(&str, bool)],
) -> Option<&'static str> {
    // These name a method to make, hide, show or unhook it, and run nothing.
    const NAMING: [&str; 13] = [
        "alias_method",
        "remove_method",
        "ruby2_keywords",
        "private",
        "public",
        "protected",
        "module_function",
        "private_class_method",
        "public_class_method",
        "undef_method",
        "skip_before_action",
        "skip_after_action",
        "skip_around_action",
    ];
    let at = crate::core::Pos {
        line: reference.line,
        col: reference.col,
    };
    // A send's symbol is the send's to tell (DEC-662, DEC-664).
    if facts.sends.iter().any(|send| send.pos == at) {
        return None;
    }
    // The call the symbol is handed to is the last before it, its list of
    // symbols perhaps spanning lines (`private :a,` ⏎ `:b`).
    let handed_to = facts
        .calls
        .iter()
        .filter(|c| (c.pos.line, c.pos.col) < (at.line, at.col))
        .filter(|c| c.recv != crate::core::RecvShape::Symbol)
        .max_by_key(|c| (c.pos.line, c.pos.col));
    if handed_to.is_some_and(|macro_call| NAMING.contains(&macro_call.name.as_str())) {
        return None;
    }
    let namer = match handed_to.is_some_and(|call| ruby::is_test_double(&call.name)) {
        true => "a test double",
        false => "a macro",
    };
    facts
        .calls
        .iter()
        .find(|c| c.pos == at && c.recv == crate::core::RecvShape::Symbol)
        .and_then(|symbol| {
            let sent = symbol.stands_for.as_deref()?;
            let class = crate::resolve::receiver_type(tree, facts, sent, &reference.path)
                .filter(|class| !class.ambiguous)?;
            let runs = tree.lookup_self(&class.fqn, class.singleton, &symbol.name)?;
            Some(runs.owner == owner && runs_as.contains(&(symbol.name.as_str(), runs.singleton)))
        })
        .unwrap_or(false)
        .then_some(namer)
}

/// A literal symbol the index reads as a call of the method it names
/// (DEC-664): the first one handed to a send in `ruby::SENDS`, or the
/// one a send of a send hands on (`send(:public_send, :x)`).
fn run_by_index(send: &crate::core::Dispatch) -> bool {
    matches!(send.name, crate::core::SentName::Symbol(_)) && SENDS.contains(&send.by)
}

/// A name in a file that no rule reads as a call of the method it names.
struct Unread {
    name: String,
    pos: crate::core::Pos,
    /// As written: `:name` or `"name"`.
    written: String,
    /// Handed to a send (DEC-662), so it speaks beside a call; a symbol
    /// written anywhere else does not (DEC-343).
    sent: bool,
}

/// A module's method whose name is called on a typed receiver that has no
/// such method: a module mixed into that class at runtime — in a method, or a
/// block Rails does not run at boot — is no edge the index records
/// (DEC-097), and would supply it (DEC-661). The first such call, named.
fn mixed_in_at_runtime(
    tree: &Tree,
    owner: &str,
    all: &[crate::resolve::refs::Reference],
) -> Option<String> {
    if tree.kind_of(owner) != Some("module") {
        return None;
    }
    let call = all
        .iter()
        .filter(|r| r.ruling == Some(crate::resolve::refs::Ruling::NoSuchMethod))
        .filter(|r| r.receiver_type.is_some())
        .min_by_key(|r| (&r.path, r.line))?;
    Some(format!(
        "called on {} ({}:{}), where trekr finds no such method; a module mixed in at runtime may supply it",
        call.receiver_type.as_deref().unwrap_or_default(),
        call.path,
        call.line
    ))
}

/// Takes the sites that name no class they would run in out of a method's
/// evidence, and says what they were: `None` when there were none. Any
/// method's bare calls in a template that is not a view; an `initialize`'s
/// untyped `new`s, unplaced `super`s and macro symbols too (DEC-541).
fn unplaced_caveat(
    found: &mut Vec<crate::resolve::refs::Reference>,
    counts: &mut crate::resolve::refs::Counts,
    constructor: bool,
) -> Option<String> {
    use crate::resolve::refs::Unplaced;
    // What each kind is called, for one site and for several.
    let kinds: &[(Unplaced, &str, &str)] = if constructor {
        &[
            (Unplaced::New, "`new` on untyped receivers may reach it", ""),
            (
                Unplaced::Super,
                "`super` whose landing trekr cannot place",
                "`super`s whose landing trekr cannot place",
            ),
            (
                Unplaced::Symbol,
                "symbol handed to a macro",
                "symbols handed to a macro",
            ),
        ]
    } else {
        &[(
            Unplaced::Template,
            "bare call in a template whose `self` trekr cannot name",
            "bare calls in templates whose `self` trekr cannot name",
        )]
    };
    let mut parts = Vec::new();
    for &(kind, one, many) in kinds {
        let sites: Vec<_> = found
            .iter()
            .filter(|r| r.unplaced() == Some(kind))
            .collect();
        let Some(first) = sites.iter().min_by_key(|r| (&r.path, r.line)) else {
            continue;
        };
        let at = format!("first at {}:{}", first.path, first.line);
        // Only the first untyped `new` is looked for: finding them all is
        // typing every `new` in the checkout.
        parts.push(match (kind, sites.len()) {
            (Unplaced::New, _) => format!("{one} ({at})"),
            (_, 1) => format!("1 {one} ({at})"),
            (_, n) => format!("{n} {many} ({at})"),
        });
    }
    if parts.is_empty() {
        return None;
    }
    let before = found.len();
    found.retain(|r| !kinds.iter().any(|(kind, ..)| r.unplaced() == Some(*kind)));
    counts.possible -= before - found.len();
    let parts = parts.join(", ");
    Some(match constructor {
        true => format!("constructed where its class is not known: {parts}"),
        false => parts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn markers(source: &str) -> (String, Vec<Unread>) {
        let facts = extract::extract(source.as_bytes());
        dynamic_markers(source.as_bytes(), &facts)
    }

    #[test]
    fn a_dispatch_marker_is_named_once() {
        for (source, said) in [
            ("x.public_send(name)", "public_send"),
            ("send(name)", "send"),
            ("public_send(b); send(a)", "send, public_send"),
            ("x.send_query(sql)", ""),
            ("send(:literal); try(:literal); method(:x).call", ""),
            ("send(:public_send, name)", "send"),
            ("send(:public_send, :foo)", ""),
            (
                "class_eval <<~RUBY\n  def go(k) = public_send(k)\nRUBY\n",
                "public_send",
            ),
            (
                "instance_eval \"send(k)\"; class_eval(\"def y_#{x}; try(x); end\")",
                "send, try",
            ),
            (r##"__send__ "#{k}_attrs".to_sym, k"##, "__send__"),
            (r##"try(:"#{k}_attrs"); x.try!(name)"##, "try, try!"),
            (r##"method(:"#{k}_attrs").call"##, "method"),
            ("list.map(&public_method(name))", "public_method"),
            (
                "Report.method(n).source_location; ctx.attach(method(n))",
                "",
            ),
            ("try(ActiveRecord::RecordInvalid) { step :x }", ""),
            ("try(*ERRORS) { step :x }; x.try(*names)", "try"),
            ("request.method; define_method(name) {}", "define_method"),
            (
                "define_method(:a) { const_get(n) }",
                "define_method, const_get",
            ),
        ] {
            assert_eq!(markers(source).0, said, "{source}");
        }
    }

    #[test]
    fn a_literal_name_sent_names_that_method() {
        let source =
            "send(\"foo\")\nx.try(\">\", 0)\nsend(:send, :bar)\nsend(\"public_send\", \"baz\")\n";
        let (said, named) = markers(source);
        assert_eq!(said, "");
        let named: Vec<(&str, u32, &str)> = named
            .iter()
            .map(|u| (u.name.as_str(), u.pos.line, u.written.as_str()))
            .collect();
        assert_eq!(
            named,
            [
                ("foo", 1, "\"foo\""),
                (">", 2, "\">\""),
                ("bar", 3, ":bar"),
                ("baz", 4, "\"baz\"")
            ]
        );
    }

    #[test]
    fn files_in_scope_are_in_path_order_whatever_the_filesystem_lists() {
        let dir = crate::testing::Scratch::new("dead-order");
        for file in [
            "m.rb",
            "lib/z.rb",
            "a.rb",
            "lib/b.rb",
            "evaluated.rb",
            "app.rb",
        ] {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let found: Vec<String> = ruby_files_under(&[dir.to_path_buf()])
            .iter()
            .map(|file| {
                file.strip_prefix(&dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            found,
            [
                "a.rb",
                "app.rb",
                "evaluated.rb",
                "lib/b.rb",
                "lib/z.rb",
                "m.rb"
            ]
        );
    }
}
