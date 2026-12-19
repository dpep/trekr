//! Highlight on a method or a constant: its definitions and mentions in this
//! file that the references rules confirm are the same one (DEC-933,
//! DEC-934). Only the file at hand is read; an editor asks on every cursor
//! move. A mark spans exactly the name written there, or is not made.
//!
//! `None` wherever the answer would be weaker than the editor's own word
//! match, which VS Code shows only when the server answers `null`: a call
//! that is not confirmed, a method with no known owner, an example group's
//! member, `new`, a constant that does not resolve, an index still filling,
//! a tree that cannot be built.

use super::convert::LineIndex;
use super::handlers::{asked_method, target};
use super::state::Session;
use crate::core::text::last_segment;
use crate::core::{Call, Facts, Kind, RecvShape};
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
    let Ok(Some((tree, document))) = session.tree_and_document(&located.root, &located.absolute)
    else {
        return Ok(None);
    };
    let (facts, text) = document.facts_and_text();
    let Some(under) = position::at_facts(facts, pos.line, pos.col) else {
        return Ok(None);
    };
    let deadline = Instant::now() + BUDGET;
    let source: Vec<&[u8]> = text.as_bytes().split(|b| *b == b'\n').collect();
    let file = File {
        tree,
        facts,
        path: &located.relative,
        source: &source,
    };
    let marks = match &under {
        Under::Constant(_) => constant(&file, &under, deadline),
        Under::Definition(def) if def.kind != Kind::Method => constant(&file, &under, deadline),
        _ => method(&file, &under, deadline),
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

/// The file a highlight is asked in: its facts, its tree, its lines.
struct File<'a> {
    tree: &'a Tree,
    facts: &'a Facts,
    path: &'a str,
    source: &'a [&'a [u8]],
}

impl File<'_> {
    fn line(&self, line: u32) -> Option<&[u8]> {
        let text = *self.source.get((line as usize).checked_sub(1)?)?;
        Some(text.strip_suffix(b"\r").unwrap_or(text))
    }

    /// A mark over `name` as written at `line`:`col`, or none when that is
    /// not what is written there.
    fn spelled(
        &self,
        line: u32,
        col: u32,
        name: &str,
        kind: DocumentHighlightKind,
    ) -> Option<Mark> {
        let len = position::spelled_len(self.line(line)?, col, name)?;
        Some((line, col, len, kind))
    }

    /// A mark over a definition's name where it is written, or none.
    fn defined(&self, def: &crate::core::Def) -> Option<Mark> {
        let at = position::name_pos(def);
        let (at, len) = position::name_span(def, Some(self.line(at.line)?))?;
        let mark = (at.line, at.col, len, DocumentHighlightKind::WRITE);
        match def.kind {
            Kind::Method => Some(mark),
            _ => self.spelled(
                at.line,
                at.col,
                last_segment(&def.name),
                DocumentHighlightKind::WRITE,
            ),
        }
    }
}

/// The method at `under`: its defs here as writes, the calls here the
/// references rules confirm as reads. A possible call is left out — a mark
/// says "this is the same method", and a guess shown that way misleads.
fn method(file: &File, under: &Under, deadline: Instant) -> Option<Vec<Mark>> {
    let File {
        tree, facts, path, ..
    } = *file;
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
    // A `new` that runs no `initialize` of the file's asks `Class#new`, which
    // groups every construction; from an `initialize`, or a `new` that runs
    // one, the same call groups with that class's. One call, one group.
    if query.name == "new" {
        return None;
    }
    let asked = query_refs::target(tree, &query, query.owner.as_deref(), |_| None);
    let confirmed = |call: &Call| {
        let reference = query_refs::tier(tree, facts, call, path, &asked, false);
        if reference.tier != Tier::Confirmed {
            return None;
        }
        // A block handed to a method not Ruby's own may run on another
        // object (DEC-391): `--refs` confirms what `self` is where the block
        // is written, which a mark cannot hedge.
        let on_self = matches!(call.recv, RecvShape::Implicit | RecvShape::SelfRecv);
        if on_self && crate::resolve::self_unsettled(tree, facts, call, path) {
            return None;
        }
        let written = match reference.receiver {
            "super" => "super",
            _ => reference.called_as.as_deref().unwrap_or(&query.name),
        };
        file.spelled(
            reference.line,
            reference.col,
            written,
            DocumentHighlightKind::READ,
        )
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
            marks.extend(file.defined(def));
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
fn constant(file: &File, under: &Under, deadline: Instant) -> Option<Vec<Mark>> {
    let File {
        tree, facts, path, ..
    } = *file;
    let fqn = match under {
        // Unresolved, two `Foo`s in different scopes would be placed alike.
        Under::Constant(reference) => {
            tree.resolve_at(&reference.name, &reference.nesting, path)
                .fqn?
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
            marks.extend(file.defined(def));
        }
        // The `A` of a compact `class A::B` is a reference to `A`.
        for reference in position::namespaces(def) {
            let names = last_segment(&reference.name) == tail
                && query_refs::names_constant(tree, &reference.name, &def.nesting, path, &fqn);
            if names {
                let at = reference.pos;
                marks.extend(file.spelled(at.line, at.col, tail, DocumentHighlightKind::READ));
            }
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
            marks.extend(file.spelled(at.line, at.col, tail, DocumentHighlightKind::READ));
        }
    }
    marks.sort_by_key(|&(line, col, ..)| (line, col));
    marks.dedup_by_key(|&mut (line, col, ..)| (line, col));
    Some(marks)
}

fn same(a: &Query, b: &Query) -> bool {
    a.owner == b.owner && a.singleton == b.singleton && a.name == b.name
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    /// A tree that cannot be built answers `null`, as a highlight did
    /// before it read the tree, not an error.
    #[test]
    fn a_tree_that_cannot_be_built_answers_null() {
        let dir = crate::testing::Scratch::new("highlight");
        std::fs::write(
            dir.join("app.rb"),
            "class A\n  def go\n    go\n  end\nend\n",
        )
        .unwrap();
        let git = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(git.success());
        let dir = std::fs::canonicalize(&dir).unwrap();
        let store = Store::open_in_memory().unwrap();
        store.drop_table_for_test("checkout");
        let mut session = Session::open(dir.clone(), store);
        let uri: Url = super::super::convert::path_to_uri(&dir.join("app.rb"))
            .parse()
            .unwrap();
        let caret = Position {
            line: 2,
            character: 5,
        };
        let answer = highlight(&mut session, &uri, caret);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(matches!(answer, Ok(None)), "{answer:?}");
    }
}
