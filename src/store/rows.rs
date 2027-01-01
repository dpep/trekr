//! A blob's facts as the rows the store writes, worked out by whoever parsed
//! it: SQLite has one writer, and a cold index waits on it (DEC-964).

use crate::core::*;
use std::collections::BTreeMap;
use std::ops::Range;

/// Everything `insert_facts` binds, its strings in one buffer: dropping a
/// blob's rows on the writer's thread frees a few allocations, not one per
/// name and scope.
pub(crate) struct Rows {
    text: String,
    pub(super) lines: i64,
    pub(super) parse_errors: i64,
    pub(super) surface: i64,
    pub(super) namespace: i64,
    /// What the blob holds, for the index's report: every definition and
    /// call, the ones not stored included.
    pub(super) found: Found,
    pub(super) defs: Vec<DefRow>,
    pub(super) ancestry: Vec<AncestryRow>,
    pub(super) const_refs: Vec<ConstRefRow>,
    pub(super) body_calls: Vec<BodyCallRow>,
    pub(super) call_names: Vec<CallNameRow>,
}

#[derive(Clone, Copy)]
pub(super) struct Found {
    pub(super) defs: usize,
    pub(super) refs: usize,
    pub(super) calls: usize,
}

/// A string in [`Rows::text`].
pub(super) type Text = Range<usize>;

pub(super) struct DefRow {
    pub(super) name: Text,
    pub(super) kind: &'static str,
    pub(super) nesting: Text,
    pub(super) singleton: bool,
    pub(super) visibility: &'static str,
    pub(super) params: Text,
    pub(super) via: Option<Text>,
    pub(super) target: Option<Text>,
    pub(super) sig_returns: Option<Text>,
    pub(super) pos: Pos,
    pub(super) end_line: u32,
    pub(super) target_pos: Option<Pos>,
}

pub(super) struct AncestryRow {
    pub(super) owner: Text,
    pub(super) relation: &'static str,
    pub(super) target: Text,
    pub(super) pos: Pos,
}

pub(super) struct ConstRefRow {
    pub(super) name: Text,
    pub(super) nesting: Text,
    pub(super) pos: Pos,
}

pub(super) struct BodyCallRow {
    pub(super) name: Text,
    pub(super) nesting: Text,
    pub(super) args: Text,
    pub(super) line: u32,
}

pub(super) struct CallNameRow {
    pub(super) name: Text,
    pub(super) calls: i64,
    pub(super) symbols: i64,
}

impl Rows {
    pub(super) fn text(&self, at: &Text) -> &str {
        &self.text[at.clone()]
    }

    pub(super) fn text_or_null(&self, at: &Option<Text>) -> Option<&str> {
        at.as_ref().map(|at| self.text(at))
    }
}

impl From<Facts> for Rows {
    fn from(facts: Facts) -> Rows {
        Rows::from(&facts)
    }
}

impl From<&Facts> for Rows {
    fn from(facts: &Facts) -> Rows {
        let mut text = Buffer::default();
        let defs = facts
            .defs
            .iter()
            .filter(|d| !d.is_group_member())
            .map(|d| DefRow {
                name: text.add(&d.name),
                kind: d.kind.as_str(),
                nesting: text.nesting(&d.nesting),
                singleton: d.singleton,
                visibility: d.visibility.as_str(),
                params: text.add(&super::encode_params(&d.params)),
                via: d.via.as_deref().map(|s| text.add(s)),
                target: d.target.as_deref().map(|s| text.add(s)),
                sig_returns: d.sig_returns.as_deref().map(|s| text.add(s)),
                pos: d.pos,
                end_line: d.end_line,
                target_pos: d.target_pos,
            })
            .collect();
        let ancestry = facts
            .ancestry
            .iter()
            .map(|a| AncestryRow {
                owner: text.nesting(&a.owner),
                relation: a.relation.as_str(),
                target: text.add(&a.target),
                pos: a.pos,
            })
            .collect();
        let const_refs = facts
            .const_refs
            .iter()
            .map(|r| ConstRefRow {
                name: text.add(&r.name),
                nesting: text.nesting(&r.nesting),
                pos: r.pos,
            })
            .collect();
        let body_calls = facts
            .body_calls
            .iter()
            .map(|c| {
                let args: Vec<&str> = c.args.iter().map(|a| a.as_deref().unwrap_or("")).collect();
                BodyCallRow {
                    name: text.add(&c.name),
                    nesting: text.nesting(&c.nesting),
                    args: text.add(&args.join("\t")),
                    line: c.line,
                }
            })
            .collect();
        // One row per name, in the order of the table's key.
        let mut named: BTreeMap<&str, (i64, i64)> = BTreeMap::new();
        for c in &facts.calls {
            let counts = named.entry(c.name.as_str()).or_default();
            counts.0 += 1;
            counts.1 += i64::from(c.recv == RecvShape::Symbol);
        }
        let call_names = named
            .into_iter()
            .map(|(name, (calls, symbols))| CallNameRow {
                name: text.add(name),
                calls,
                symbols,
            })
            .collect();
        Rows {
            lines: facts.lines as i64,
            parse_errors: facts.parse_errors as i64,
            surface: facts.surface() as i64,
            namespace: facts.namespace() as i64,
            found: Found {
                defs: facts.defs.len(),
                refs: facts.const_refs.len(),
                calls: facts.calls.len(),
            },
            defs,
            ancestry,
            const_refs,
            body_calls,
            call_names,
            text: text.text,
        }
    }
}

/// [`Rows::text`] as it fills.
#[derive(Default)]
struct Buffer<'a> {
    text: String,
    /// The scope stack written last: the next row is mostly in the same one.
    last: Option<(&'a [String], Text)>,
}

impl<'a> Buffer<'a> {
    fn add(&mut self, s: &str) -> Text {
        let start = self.text.len();
        self.text.push_str(s);
        start..self.text.len()
    }

    fn nesting(&mut self, nesting: &'a [String]) -> Text {
        if let Some((last, at)) = &self.last
            && *last == nesting
        {
            return at.clone();
        }
        let at = self.add(&join_nesting(nesting));
        self.last = Some((nesting, at.clone()));
        at
    }
}
