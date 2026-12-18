//! Highlight on a method or a constant: its definitions and mentions in this
//! file that the references rules confirm are the same one (DEC-933,
//! DEC-934). Only
//! the file at hand is read; an editor asks on every cursor move.
//!
//! `None` wherever the answer would be weaker than the editor's own word
//! match, which VS Code shows only when the server answers `null`: a call
//! that is not confirmed, a method with no known owner, an example group's
//! member, an index still filling.

use super::convert::LineIndex;
use super::handlers::{asked_method, site_len, target};
use super::state::Session;
use crate::core::{Facts, Kind};
use crate::query::position::{self, Under};
use crate::query::refs as query_refs;
use crate::resolve::refs::{self, Query, Tier};
use crate::tree::Tree;
use lsp_types::Uri as Url;
use lsp_types::{DocumentHighlight, DocumentHighlightKind, Position};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub(super) fn highlight(
    session: &mut Session,
    uri: &Url,
    position: Position,
) -> anyhow::Result<Option<Vec<DocumentHighlight>>> {
    let Some((located, pos)) = target(session, uri, position) else {
        return Ok(None);
    };
    if session.warming(&located.root).is_some() {
        return Ok(None);
    }
    let Some((tree, document)) = session.tree_and_document(&located.root, &located.absolute)?
    else {
        return Ok(None);
    };
    let (facts, text) = document.facts_and_text();
    let Some(under) = position::at_facts(facts, pos.line, pos.col) else {
        return Ok(None);
    };
    let deadline = Instant::now() + BUDGET;
    let marks = match &under {
        Under::Constant(_) => constant(tree, facts, &under, &located.relative, deadline),
        Under::Definition(def) if def.kind != Kind::Method => {
            constant(tree, facts, &under, &located.relative, deadline)
        }
        _ => method(tree, facts, &under, &located.relative, deadline),
    };
    // An answer that does not mark what the cursor is on has placed it
    // somewhere else: the editor's word match is the better answer.
    let marks = marks.filter(|marks| {
        marks.iter().any(|&(line, col, len, _)| {
            line == pos.line && (col..col + len as u32).contains(&pos.col)
        })
    });
    let lines = LineIndex::new(text);
    Ok(marks.map(|marks| {
        marks
            .into_iter()
            .map(|(line, col, len, kind)| DocumentHighlight {
                range: lines.span(line, col, len),
                kind: Some(kind),
            })
            .collect()
    }))
}

/// How long a highlight may take. An editor asks on every cursor move; past
/// this the answer is `None`, and the editor's word match stands in.
const BUDGET: Duration = Duration::from_millis(5);

/// How many mentions are always placed before the budget is consulted, so a
/// file that mentions a name a few times gets its answer even when the
/// first question of a session pays for a cold tree.
const UNTIMED: usize = 16;

/// Whether the `n`th mention placed is past the budget.
fn overdue(n: usize, deadline: Instant) -> bool {
    n >= UNTIMED && Instant::now() > deadline
}

/// A highlight before it is placed: line, byte column, length, kind.
type Mark = (u32, u32, usize, DocumentHighlightKind);

/// The method at `under`: its defs here as writes, the calls here the
/// references rules confirm as reads. A possible call is left out — a mark
/// says "this is the same method", and a guess shown that way misleads.
fn method(
    tree: &Tree,
    facts: &Facts,
    under: &Under,
    path: &str,
    deadline: Instant,
) -> Option<Vec<Mark>> {
    match under {
        Under::Definition(def) if def.kind == Kind::Method => {
            if crate::resolve::members::is_member(def) {
                return None;
            }
        }
        Under::Call(call) => {
            if crate::resolve::members::named_by(tree, facts, call).is_some() {
                return None;
            }
        }
        _ => return None,
    }
    let (query, defined_at) = asked_method(tree, facts, under, path)?;
    query.owner.as_ref()?;
    let asked = query_refs::target(tree, &query, query.owner.as_deref(), |_| None);
    let confirmed = |call| {
        let reference = query_refs::tier(tree, facts, call, path, &asked, false);
        (reference.tier == Tier::Confirmed).then(|| {
            let len = site_len(&reference, &query.name);
            (
                reference.line,
                reference.col,
                len,
                DocumentHighlightKind::READ,
            )
        })
    };

    let mut marks = Vec::new();
    // The call asked at first: when it is not confirmed, nothing else is read.
    if let Under::Call(call) = under {
        marks.push(confirmed(call)?);
    }
    for def in &facts.defs {
        let here = defined_at
            .iter()
            .any(|site| site.path == path && (site.line, site.col) == (def.pos.line, def.pos.col));
        if def.kind == Kind::Method && (here || same(&query_refs::def_query(tree, def), &query)) {
            let at = position::name_pos(def);
            marks.push((
                at.line,
                at.col,
                position::name_len(def),
                DocumentHighlightKind::WRITE,
            ));
        }
    }
    let asked_at = match under {
        Under::Call(call) => Some(call.pos),
        _ => None,
    };
    let others = facts
        .calls
        .iter()
        .filter(|call| Some(call.pos) != asked_at && refs::names_it(call, &query));
    for (n, call) in others.enumerate() {
        if overdue(n, deadline) {
            return None;
        }
        marks.extend(confirmed(call));
    }
    marks.sort_by_key(|&(line, col, ..)| (line, col));
    marks.dedup_by_key(|&mut (line, col, ..)| (line, col));
    Some(marks)
}

/// The class, module or constant at `under`: its definitions here as writes,
/// and every constant written here that Ruby's lookup places as the same one,
/// as Find References places them.
fn constant(
    tree: &Tree,
    facts: &Facts,
    under: &Under,
    path: &str,
    deadline: Instant,
) -> Option<Vec<Mark>> {
    let fqn = match under {
        Under::Constant(reference) => {
            query_refs::placed_name(tree, &reference.name, &reference.nesting, path)
        }
        Under::Definition(def) => tree.resolve(&def.name, &def.nesting).fqn?,
        Under::Call(_) => return None,
    };
    let tail = last_segment(&fqn);
    let mut marks = Vec::new();
    for def in &facts.defs {
        let defines = matches!(def.kind, Kind::Class | Kind::Module | Kind::Constant)
            && last_segment(&def.name) == tail
            && tree.resolve(&def.name, &def.nesting).fqn.as_deref() == Some(fqn.as_str());
        if defines {
            let at = position::name_pos(def);
            marks.push((at.line, at.col, tail.len(), DocumentHighlightKind::WRITE));
        }
    }
    // A common constant is written many times in one nesting: placed once.
    let mut placed: HashMap<(&str, &[String]), bool> = HashMap::new();
    let named = facts
        .const_refs
        .iter()
        .filter(|reference| last_segment(&reference.name) == tail);
    for (n, reference) in named.enumerate() {
        if overdue(n, deadline) {
            return None;
        }
        let names = *placed
            .entry((&reference.name, &reference.nesting))
            .or_insert_with(|| {
                query_refs::names_constant(tree, &reference.name, &reference.nesting, path, &fqn)
            });
        if names {
            let at = reference.pos;
            marks.push((at.line, at.col, tail.len(), DocumentHighlightKind::READ));
        }
    }
    marks.sort_by_key(|&(line, col, ..)| (line, col));
    marks.dedup_by_key(|&mut (line, col, ..)| (line, col));
    Some(marks)
}

fn last_segment(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

fn same(a: &Query, b: &Query) -> bool {
    a.owner == b.owner && a.singleton == b.singleton && a.name == b.name
}
