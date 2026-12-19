//! Position → fact. What is under the cursor?
//!
//! A single-file Prism reparse (PLAN §4) rather than a stored-span lookup: the
//! file on disk may be newer than the index, and reparsing one file costs
//! microseconds. The facts it produces are the same ones the blob layer stores,
//! so this shares the extractor rather than growing a second idea of what a
//! constant is.

use crate::core::text::last_segment;
use crate::core::{Call, ConstRef, Def, Kind, Pos, RecvShape};
use crate::extract::vars::{Occurrence, Vars};
use std::num::NonZeroU32;

/// What the cursor is on. Ordered by how much this engine can say about it.
pub(crate) enum Under {
    /// A class, module, or method definition — it *is* the answer.
    Definition(Def),
    /// A constant reference, which the tree layer can resolve exactly.
    Constant(ConstRef),
    /// A method call. Receiver shape is recorded, but narrowing it needs the
    /// method ladder, so this is honest residue for now.
    Call(Call),
}

impl Under {
    /// The name written there.
    pub(crate) fn name(&self) -> &str {
        match self {
            Under::Definition(def) => &def.name,
            Under::Constant(reference) => &reference.name,
            Under::Call(call) => &call.name,
        }
    }
}

/// Does a name starting at `pos` and `len` bytes long cover `(line, col)`?
///
/// Columns are 1-based and byte-oriented, matching what the extractor records.
fn covers(pos: Pos, len: usize, line: u32, col: u32) -> bool {
    pos.line == line && col >= pos.col && col < pos.col + len as u32
}

/// The last segment of a written constant path is what sits at its position:
/// `A::B` is recorded at `B`'s offset, so `B` is what the cursor can be on.
fn tail(name: &str) -> usize {
    last_segment(name).len()
}

/// Where a definition's own name is written. A compact `class A::B` is
/// recorded at the start of its path, but the name it opens is `B`, at the end.
pub(crate) fn name_pos(def: &Def) -> Pos {
    let shift = match def.kind {
        Kind::Class | Kind::Module => def.name.len() - tail(&def.name),
        _ => 0,
    };
    Pos {
        line: def.pos.line,
        col: def.pos.col + shift as u32,
    }
}

/// How many columns from `name_pos` the definition's name spans. A macro's
/// def is recorded at its symbol, so the `:` comes first.
pub(crate) fn name_len(def: &Def) -> usize {
    match def.written {
        Some(written) => written as usize,
        None => tail(&def.name) + usize::from(def.via.is_some()),
    }
}

/// Where a method's name is written on its line, and how long: the first
/// spelling of it at or after `name_pos` — the name, `:name`, or `"name"`
/// (a setter's without its `=`) — standing as a whole token. A macro's def
/// is recorded at the macro or its first argument, and a generated name
/// (`has_many`'s `_ids`, `enum`'s predicates) is written nowhere: `None`,
/// so no character of the line reads as it. `line` is the text of
/// `name_pos`'s line; without it the recorded length stands. A class,
/// module or constant is placed as recorded.
pub(crate) fn name_span(def: &Def, line: Option<&[u8]>) -> Option<(Pos, usize)> {
    let at = name_pos(def);
    let recorded = Some((at, name_len(def)));
    if def.kind != Kind::Method {
        return recorded;
    }
    if let Some(written) = def.written {
        return (written > 0).then_some(recorded).flatten();
    }
    // An unnamed `subject { … }` is recorded at its block, which stands for it.
    if def.name == "subject" && matches!(def.via.as_deref(), Some("subject" | "subject!")) {
        return recorded;
    }
    let Some(line) = line else { return recorded };
    written_from(line, at, &def.name)
}

/// The first spelling of method `name` standing as a whole token on `line`
/// at or after `at`, and its length.
fn written_from(line: &[u8], at: Pos, name: &str) -> Option<(Pos, usize)> {
    let from = (at.col as usize).checked_sub(1)?;
    let spellings = spellings(name);
    (from..line.len()).find_map(|start| {
        let rest = &line[start..];
        let before = start.checked_sub(1).map(|i| line[i]);
        if before.is_some_and(|b| ident_byte(b) || matches!(b, b':' | b'@' | b'$')) {
            return None;
        }
        spellings
            .iter()
            .find(|spelled| rest.starts_with(spelled.as_bytes()) && ends_token(rest, spelled))
            .map(|spelled| {
                let col = u32::try_from(start + 1).ok()?;
                Some((Pos { line: at.line, col }, spelled.len()))
            })?
    })
}

/// The member an `enum` def is made from, where its label is written: `on`
/// of `on: 0`, `:on`, or `"on"`. A prefixed or suffixed member's methods
/// spell no name of their own, and the label is what makes them.
fn enum_label(def: &Def, line: &[u8]) -> Option<(Pos, usize)> {
    if def.via.as_deref() != Some("enum") {
        return None;
    }
    let start = (def.pos.col as usize).checked_sub(1)?;
    let rest = line.get(start..)?;
    let quote = rest.first().filter(|b| matches!(b, b'"' | b'\'' | b':'));
    let open = usize::from(quote.is_some());
    let name = rest[open..].iter().take_while(|b| ident_byte(**b)).count();
    let close = usize::from(quote.is_some_and(|q| *q != b':') && rest.get(open + name) == quote);
    (name > 0).then_some((def.pos, open + name + close))
}

/// The old name of `alias new old`, as the call of it on `self` that Ruby
/// looks up there, when the caret is on it.
fn alias_target(def: &Def, line: &[u8], at_line: u32, col: u32) -> Option<Call> {
    if def.via.as_deref() != Some("alias") || def.pos.line != at_line {
        return None;
    }
    let target = def.target.as_deref()?;
    if !target.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        return None;
    }
    let (new, new_len) = name_span(def, Some(line))?;
    let after = Pos {
        line: new.line,
        col: new.col + new_len as u32,
    };
    let (mut pos, len) = written_from(line, after, target)?;
    if !covers(pos, len, at_line, col) {
        return None;
    }
    // `:old` or `"old"`: the name starts one in, as a symbol a macro is
    // handed is recorded.
    if len > target.len() {
        pos.col += 1;
    }
    Some(Call {
        name: target.to_string(),
        recv: RecvShape::Implicit,
        recv_text: None,
        nesting: def.nesting.as_slice().into(),
        singleton: def.singleton,
        recv_pos: None,
        recv_value: None,
        block_owner: None,
        in_example: false,
        group_body: false,
        in_scope: false,
        stands_for: None,
        written: None,
        argc: None,
        block: false,
        pos,
    })
}

/// How long the call of `name` written at `col` of `line` is, when what is
/// written there is that name as a whole token: the name, a setter's without
/// its `=` (`self.size = 3`), a unary operator's without its `@` (`-x`).
/// `None` for anything else — `x[0]`'s `[`, or a span a macro was recorded
/// at — so a caller never marks text that is not the name.
pub(crate) fn spelled_len(line: &[u8], col: u32, name: &str) -> Option<usize> {
    let start = (col as usize).checked_sub(1)?;
    let rest = line.get(start..)?;
    if start
        .checked_sub(1)
        .is_some_and(|i| ident_byte(line[i]) || matches!(line[i], b'@' | b'$'))
    {
        return None;
    }
    let unary = name
        .strip_suffix('@')
        .filter(|op| matches!(*op, "-" | "+" | "!" | "~"));
    spellings(name)
        .into_iter()
        .chain(unary.map(str::to_string))
        .find(|spelled| rest.starts_with(spelled.as_bytes()) && ends_token(rest, spelled))
        .map(|spelled| spelled.len())
}

/// How a method's name can be written where it is defined.
fn spellings(name: &str) -> Vec<String> {
    let mut names = vec![name.to_string()];
    // A setter is handed to `attr_writer` without its `=`.
    if let Some(base) = name.strip_suffix('=')
        && !base.is_empty()
        && base.chars().all(crate::core::text::is_ident)
    {
        names.push(base.to_string());
    }
    names
        .iter()
        .flat_map(|n| {
            [
                n.clone(),
                format!(":{n}"),
                format!("\"{n}\""),
                format!("'{n}'"),
            ]
        })
        .collect()
}

fn ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii()
}

/// Whether `spelled`, at the start of `rest`, is a whole token there: a
/// name that ends in a word character is not followed by another, nor by
/// the `?`, `!` or `=` that would make it a different name.
fn ends_token(rest: &[u8], spelled: &str) -> bool {
    let ends_word = spelled.bytes().last().is_some_and(ident_byte);
    match rest.get(spelled.len()) {
        Some(&next) if ends_word => {
            !(ident_byte(next)
                || matches!(next, b'?' | b'!')
                || next == b'='
                    && rest
                        .get(spelled.len() + 1)
                        .is_none_or(|b| !matches!(b, b'=' | b'>' | b'~')))
        }
        _ => true,
    }
}

/// The bytes of a 1-based line, without its newline.
pub(crate) fn line_bytes(source: &[u8], line: u32) -> Option<&[u8]> {
    let text = source
        .split(|b| *b == b'\n')
        .nth(line.checked_sub(1)? as usize)?;
    Some(text.strip_suffix(b"\r").unwrap_or(text))
}

/// On the `A` of a compact `class A::B`: the namespace it is opened in,
/// answered as the reference it is. The extractor records the path whole, so
/// the segment is read back out of the definition's name.
fn compact_prefix(def: &Def, line: u32, col: u32) -> Option<ConstRef> {
    if !matches!(def.kind, Kind::Class | Kind::Module) || def.pos.line != line {
        return None;
    }
    let prefix = def.name.len() - tail(&def.name);
    let offset = col.checked_sub(def.pos.col)? as usize;
    if prefix == 0 || offset >= prefix {
        return None;
    }
    let end = def
        .name
        .get(offset..)?
        .find("::")
        .map_or(prefix, |i| offset + i);
    Some(ConstRef {
        name: def.name.get(..end)?.to_string(),
        nesting: def.nesting.clone(),
        pos: def.pos,
    })
}

/// Each namespace a compact `class A::B::C` is opened in, as the reference
/// it is, placed at the segment that names it: `A`, then `A::B`.
pub(crate) fn namespaces(def: &Def) -> Vec<ConstRef> {
    if !matches!(def.kind, Kind::Class | Kind::Module) {
        return Vec::new();
    }
    let ends = def.name.match_indices("::").map(|(end, _)| end);
    let starts = std::iter::once(0).chain(ends.clone().map(|end| end + 2));
    starts
        .zip(ends)
        .filter(|&(_, end)| end > 0)
        .map(|(start, end)| ConstRef {
            name: def.name[..end].to_string(),
            nesting: def.nesting.clone(),
            pos: Pos {
                line: def.pos.line,
                col: def.pos.col + start as u32,
            },
        })
        .collect()
}

/// The innermost fact at a position, preferring the most specific reading.
///
/// Production goes through `at_or_snap`, which falls back to the nearest name
/// on the line; this is the exact-only reading, kept for the tests that pin it.
#[cfg(test)]
fn at(source: &[u8], line: u32, col: u32) -> Option<Under> {
    at_facts(&crate::extract::extract(source), line, col)
}

/// A name the query did not land on exactly, and where it really is.
pub(crate) struct Snapped {
    pub(crate) name: String,
    pub(crate) col: u32,
    /// The other names on that line, so a re-query can be exact.
    pub(crate) alternatives: Vec<(String, u32)>,
}

/// Every name on a line, left to right, with the column it starts at.
fn names_on_line(facts: &crate::core::Facts, line: u32) -> Vec<(String, u32)> {
    let mut found: Vec<(String, u32)> = Vec::new();
    let text = facts.source.as_deref().and_then(|s| line_bytes(s, line));
    // Where each def's name is written: `alias`'s is past the keyword.
    let written = |d: &Def| {
        (name_pos(d).line == line)
            .then(|| name_span(d, text))
            .flatten()
    };
    for (name, pos) in facts
        .defs
        .iter()
        .filter_map(|d| Some((d.name.as_str(), written(d)?.0)))
        .chain(facts.const_refs.iter().map(|r| (r.name.as_str(), r.pos)))
        .chain(facts.calls.iter().map(|c| (c.written_name(), c.pos)))
    {
        if pos.line == line {
            found.push((last_segment(name).to_string(), pos.col));
        }
    }
    found.sort_by_key(|(_, col)| *col);
    found.dedup_by(|a, b| a.1 == b.1);
    found
}

/// The position asked for, or the nearest name on the same line.
///
/// A column typed by hand is a guess, and landing one character into the
/// whitespace beside a method used to answer "nothing at that position" — a
/// true statement that helps nobody. Bounded to the line, because snapping
/// across lines answers a different question than the one asked, and always
/// disclosed: an answer about a name the caller did not type has to say so.
pub(crate) fn at_or_snap(
    facts: &crate::core::Facts,
    line: u32,
    col: Option<NonZeroU32>,
) -> Option<(Under, Option<Snapped>)> {
    if let Some(col) = col
        && let Some(under) = at_facts(facts, line, col.get())
    {
        return Some((under, None));
    }
    let names = names_on_line(facts, line);
    // Nearest by column, leftmost on a tie — so a bare `FILE:LINE` takes the
    // first name on the line. Only *interesting* names are recorded, so
    // `w = Widget.new` snaps to `Widget` rather than to the local `w`.
    let from = col.map_or(0, NonZeroU32::get);
    let (name, at_col) = names
        .iter()
        .min_by_key(|(_, c)| (c.abs_diff(from), *c))?
        .clone();
    let under = at_facts(facts, line, at_col)?;
    let alternatives = names
        .iter()
        .filter(|(_, c)| *c != at_col)
        .cloned()
        .collect();
    Some((
        under,
        Some(Snapped {
            name,
            col: at_col,
            alternatives,
        }),
    ))
}

/// The identifier the cursor is on, if it is on one. 1-based byte columns.
pub(crate) fn word_at(source: &[u8], line: u32, col: u32) -> Option<String> {
    let text = source
        .split(|b| *b == b'\n')
        .nth(line.checked_sub(1)? as usize)?;
    let at = (col as usize).checked_sub(1)?;
    let is_word = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_' || *b >= 0x80;
    if !text.get(at).is_some_and(is_word) {
        return None;
    }
    let start = text[..at]
        .iter()
        .rposition(|b| !is_word(b))
        .map_or(0, |i| i + 1);
    let end = text[at..]
        .iter()
        .position(|b| !is_word(b))
        .map_or(text.len(), |i| at + i);
    String::from_utf8(text[start..end].to_vec()).ok()
}

/// The same, against facts already parsed — which a resident front has, and a
/// one-shot CLI invocation does not.
pub(crate) fn at_facts(facts: &crate::core::Facts, line: u32, col: u32) -> Option<Under> {
    // A definition's own name wins over anything else at the same spot: on
    // `class Widget` the cursor is on the declaration, not on a reference.
    // A class side's `private_class_method :x` row is no answer: its symbol
    // names the method, which the call it is answers (DEC-913).
    let named = |d: &&Def| !crate::core::asserts_class_visibility(d.via.as_deref());
    let text = facts.source.as_deref().and_then(|s| line_bytes(s, line));
    // Only a def on this line can be under the caret; the rest are not read.
    let spans = |d: &Def| {
        (name_pos(d).line == line)
            .then(|| name_span(d, text))
            .flatten()
    };
    let under = |d: &&Def| spans(d).is_some_and(|(at, len)| covers(at, len, line, col));
    if let Some(def) = facts
        .defs
        .iter()
        .filter(named)
        .find(|d| under(d) && d.kind != Kind::Constant)
    {
        let span = spans(def).expect("just matched");
        return Some(
            written_inside(facts, span, line, col).unwrap_or(Under::Definition(def.clone())),
        );
    }
    if let Some(reference) = facts.defs.iter().find_map(|d| compact_prefix(d, line, col)) {
        return Some(Under::Constant(reference));
    }
    // The literal `include_context` is handed names a shared group (DEC-124).
    if let Some((pos, _, module)) = facts
        .shared_names
        .iter()
        .find(|(pos, len, _)| covers(*pos, *len as usize, line, col))
    {
        return Some(Under::Constant(ConstRef {
            name: module.clone(),
            nesting: Vec::new(),
            pos: *pos,
        }));
    }
    // Longest name wins among constants: on the `B` of `A::B` both `A::B` and a
    // bare `B` may be recorded, and the qualified one is what was written.
    if let Some(reference) = facts
        .const_refs
        .iter()
        .filter(|r| covers(r.pos, tail(&r.name), line, col))
        .max_by_key(|r| r.name.len())
    {
        return Some(Under::Constant(reference.clone()));
    }
    if let Some(def) = facts.defs.iter().filter(named).find(under) {
        return Some(Under::Definition(def.clone()));
    }
    if let Some(call) = facts
        .calls
        .iter()
        .find(|c| covers(c.pos, c.written_len(), line, col))
    {
        return Some(Under::Call(call.clone()));
    }
    let text = text?;
    let defs = || facts.defs.iter().filter(move |d| d.pos.line == line);
    if let Some(call) = defs().find_map(|d| alias_target(d, text, line, col)) {
        return Some(Under::Call(call));
    }
    defs()
        .find(|d| enum_label(d, text).is_some_and(|(at, len)| covers(at, len, line, col)))
        .cloned()
        .map(Under::Definition)
}

/// A call or constant written inside a definition's name, at the position:
/// the code in the `#{…}` of a name a string of code spells answers itself,
/// as a variable there does. Inside is past where the name begins; one
/// recorded at that same spot is the name itself, and so is the symbol a
/// macro is handed, recorded one past its `:`.
fn written_inside(
    facts: &crate::core::Facts,
    (at, len): (Pos, usize),
    line: u32,
    col: u32,
) -> Option<Under> {
    let inside = |pos: Pos, n: usize| {
        pos.line == at.line
            && pos.col > at.col
            && (pos.col - at.col) as usize + n <= len
            && covers(pos, n, line, col)
    };
    let constant = facts
        .const_refs
        .iter()
        .filter(|r| inside(r.pos, tail(&r.name)))
        .max_by_key(|r| r.name.len())
        .map(|r| Under::Constant(r.clone()));
    constant.or_else(|| {
        facts
            .calls
            .iter()
            .find(|c| c.recv != RecvShape::Symbol && inside(c.pos, c.written_len()))
            .map(|c| Under::Call(c.clone()))
    })
}

/// The template a `render` or `extends` names at a position (DEC-524). A
/// definition asked there opens it, before the variable it may be written as.
pub(crate) fn template_at(
    facts: &crate::core::Facts,
    line: u32,
    col: u32,
) -> Option<&crate::core::TemplateRef> {
    facts
        .templates
        .iter()
        .find(|t| covers(t.pos, t.len as usize, line, col))
}

/// The variable a character names: the one written over it, or one it is
/// just past where no name is written there. On `x[0]`'s `[` that is the
/// `[]` call, though `x` ends there; on the `n` of a `def #{n}_x` a string
/// makes, it is `n` (DEC-036 addendum).
pub(crate) fn variable_at<'v>(
    facts: &crate::core::Facts,
    source: &[u8],
    vars: &'v Vars,
    line: u32,
    col: u32,
) -> Option<&'v Occurrence> {
    let offset = offset_of(source, line, col)?;
    let found = vars.at(offset)?;
    (offset < found.span.end || at_facts(facts, line, col).is_none()).then_some(found)
}

/// The character an editor's caret reads, given the one to its right: that
/// one, unless the caret is just past a variable, which it reads on its last
/// character. At an identifier's boundary the identifier wins, as in
/// rust-analyzer, so `a+b` and `list[0]` read `a` and `list` with the caret
/// after them (DEC-036 addendum). A `FILE:LINE:COL` names a character and is
/// not read.
pub(crate) fn caret_reads(source: &[u8], vars: &Vars, right: Pos) -> Pos {
    let Some(offset) = offset_of(source, right.line, right.col) else {
        return right;
    };
    match vars.at(offset) {
        Some(found) if found.span.end == offset && found.span.start < offset => {
            // The last character's first byte: back over UTF-8 continuations.
            let last = (found.span.start..offset)
                .rev()
                .find(|&i| source[i] & 0xC0 != 0x80)
                .unwrap_or(found.span.start);
            crate::extract::LineIndex::new(source).pos(last)
        }
        _ => right,
    }
}

/// The byte offset of a 1-based line and column, clamped as the editor's
/// are: a column past the end of its line is the line's end, never a byte of
/// a later line. `None` past the last line, or at column 0.
pub(crate) fn offset_of(source: &[u8], line: u32, col: u32) -> Option<usize> {
    let mut lines = source.split_inclusive(|b| *b == b'\n');
    let start: usize = lines
        .by_ref()
        .take(line.checked_sub(1)? as usize)
        .map(<[u8]>::len)
        .sum();
    let text = lines.next()?;
    let len = text.strip_suffix(b"\n").unwrap_or(text).len();
    Some(start + (col as usize).checked_sub(1)?.min(len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_caret_just_past_a_variable_reads_its_last_character() {
        // The boundaries `query::def`'s table does not reach.
        let source = "a = b = 1\na+b\nhé = 1\nhé + 1\n".as_bytes();
        let vars = crate::extract::vars::analyze(source);
        let at = |line, col| Pos { line, col };
        // (the character to the caret's right, what it reads)
        let cases = [
            (at(2, 4), at(2, 3)), // `a+b|`: past the line's end, the `b`
            (at(4, 4), at(4, 2)), // `hé| + 1`: the `é`, two bytes back
            (at(9, 1), at(9, 1)), // past the last line: as given
        ];
        for (right, reads) in cases {
            assert_eq!(caret_reads(source, &vars, right), reads, "{right:?}");
        }
    }

    #[test]
    fn a_variable_answers_where_written_and_where_nothing_follows_it() {
        let source = b"x = [1]\nx[0]\nx.size\n-x\n";
        let facts = crate::extract::extract(source);
        let vars = crate::extract::vars::analyze(source);
        // (line, col, does `x` answer)
        let cases = [
            (2, 1, true),  // on `x`
            (2, 2, false), // `[`: the `[]` call, though the column touches `x`
            (3, 2, true),  // `.`: no name starts there
            (3, 3, false), // `size`
            (4, 1, false), // `-`: the unary `-@` call
            (4, 2, true),  // `x`: `-@` is written as one character
        ];
        for (line, col, want) in cases {
            let found = variable_at(&facts, source, &vars, line, col).is_some();
            assert_eq!(found, want, "{line}:{col}");
        }
    }

    #[test]
    fn finds_the_qualified_constant_rather_than_its_last_segment() {
        let source = b"module N\n  X = Foo::Bar\nend\n";
        // Column of `Bar` within `  X = Foo::Bar`.
        let Some(Under::Constant(reference)) = at(source, 2, 13) else {
            panic!("expected a constant under the cursor");
        };
        assert_eq!(reference.name, "Foo::Bar");
        assert_eq!(reference.nesting, ["N"]);
    }

    #[test]
    fn a_definitions_own_name_reads_as_the_definition_not_a_reference() {
        let source = b"class Widget\nend\n";
        let Some(Under::Definition(def)) = at(source, 1, 7) else {
            panic!("expected a definition");
        };
        assert_eq!(def.name, "Widget");
    }

    #[test]
    fn a_macros_symbol_reads_as_the_definition_it_makes() {
        let source = b"class W\n  attr_reader :count\n  alias_method :size?, :count\nend\n";
        for (line, col, name) in [(2, 15, "count"), (2, 20, "count"), (3, 19, "size?")] {
            let Some(Under::Definition(def)) = at(source, line, col) else {
                panic!("expected a definition at {line}:{col}");
            };
            assert_eq!(def.name, name);
        }
    }

    #[test]
    fn a_quoted_macro_symbol_reads_as_its_definition_to_the_closing_quote() {
        let source = b"class W\n  attr_reader :\"qattr\"\n  alias_method :\"went\", :go\nend\n";
        // (line, col, what it reads): `:` through the closing quote, not past it.
        let cases = [
            (2, 15, Some("qattr")),
            (2, 21, Some("qattr")),
            (2, 22, Some("qattr")),
            (2, 23, None),
            (3, 16, Some("went")),
            (3, 21, Some("went")),
        ];
        for (line, col, want) in cases {
            let found = match at(source, line, col) {
                Some(Under::Definition(def)) => Some(def.name),
                _ => None,
            };
            assert_eq!(found.as_deref(), want, "{line}:{col}");
        }
    }

    #[test]
    fn every_macro_argument_reads_as_its_definition_to_its_last_character() {
        let source = b"RSpec.describe W do
  let(:lx) { 1 }
  subject(:\"sq\") { 1 }
end
RSpec::Matchers.define :mm do
end
class K
  def self.mk(name)
    define_method(name) {}
  end
  mk \"ks\"
  store_accessor :st, :\"theme\"
end
";
        // (line, col, what it reads, by name prefix): through the argument's
        // last character, quote included, and not one past it.
        let cases = [
            (2, 9, Some("lx")),
            (2, 10, None),
            (3, 13, Some("sq")),
            (3, 15, Some("sq")),
            (3, 16, None),
            (5, 26, Some("mm")),
            (5, 27, None),
            (11, 8, Some("ks")),
            (11, 9, Some("ks")),
            (11, 10, None),
            (12, 23, Some("theme")),
            (12, 30, Some("theme")),
            (12, 31, None),
        ];
        for (line, col, want) in cases {
            let found = match at(source, line, col) {
                Some(Under::Definition(def)) => Some(def.name),
                _ => None,
            };
            assert_eq!(
                found.is_some(),
                want.is_some(),
                "{line}:{col} read {found:?}"
            );
            if let (Some(found), Some(want)) = (found, want) {
                assert!(found.starts_with(want), "{line}:{col} read {found}");
            }
        }
    }

    #[test]
    fn a_call_inside_a_made_names_interpolation_answers_itself() {
        let source = b"class W
  %w[up].each do |dir|
    class_eval(\"def #{dir.upcase}_shout(a); end\")
  end
end
";
        // `#`, `upcase`'s first and last letters, `}`, and the written suffix.
        let cases = [
            (21, "UP_shout"),
            (27, "upcase"),
            (32, "upcase"),
            (33, "UP_shout"),
            (35, "UP_shout"),
        ];
        for (col, want) in cases {
            let found = match at(source, 3, col) {
                Some(Under::Definition(def)) => def.name,
                Some(Under::Call(call)) => call.name,
                _ => String::new(),
            };
            assert_eq!(found, want, "3:{col}");
        }
    }

    #[test]
    fn a_symbol_handed_to_a_macro_is_the_name_not_a_call_inside_it() {
        let source = b"class K
  Pt = Struct.new(:xx, :yy)
  Dt = Data.define(:dd)
  has_many :dogs
  belongs_to :owner
  delegate :size, to: :owner
end
";
        // Each symbol's first letter and last: the call trekr records for the
        // symbol itself sits one past the `:`, inside the name it makes.
        let cases = [
            (2, 20, "xx"),
            (2, 21, "xx"),
            (2, 25, "yy"),
            (3, 21, "dd"),
            (4, 13, "dogs"),
            (4, 16, "dogs"),
            (5, 15, "owner"),
            (6, 13, "size"),
        ];
        for (line, col, want) in cases {
            let Some(Under::Definition(def)) = at(source, line, col) else {
                panic!("expected a definition at {line}:{col}");
            };
            assert!(def.name.starts_with(want), "{line}:{col} read {}", def.name);
        }
    }

    #[test]
    fn a_compact_path_answers_each_segment_for_what_it_is() {
        let source = b"class Outer::Mid::Inner\nend\nmodule Outer::Mixin\nend\n";
        // `Inner`: the class being opened.
        let Some(Under::Definition(def)) = at(source, 1, 19) else {
            panic!("expected the class definition");
        };
        assert_eq!(def.name, "Outer::Mid::Inner");
        let Some(Under::Definition(def)) = at(source, 3, 15) else {
            panic!("expected the module definition");
        };
        assert_eq!(def.name, "Outer::Mixin");
        // `Outer` and `Mid`: the namespaces it is opened in, as references.
        for (col, name) in [(7, "Outer"), (14, "Outer::Mid")] {
            let Some(Under::Constant(reference)) = at(source, 1, col) else {
                panic!("expected a reference at column {col}");
            };
            assert_eq!(reference.name, name);
        }
    }

    #[test]
    fn a_name_a_string_of_code_makes_spans_what_is_written() {
        let source = concat!(
            "class Widget\n",
            "  %w[a long_name].each do |name|\n",
            "    class_eval <<-RUBY\n",
            "      def #{name}(*args)\n",
            "        record(:\"#{name}\", args)\n",
            "      end\n",
            "    RUBY\n",
            "  end\n",
            "end\n",
        )
        .as_bytes();
        let named = |line, col| match at(source, line, col) {
            Some(Under::Definition(def)) => Some(def.name),
            Some(Under::Call(call)) => Some(call.name),
            _ => None,
        };
        // `def #{name}` is written over `#{name}`; every expansion's name
        // ends at its `}`, however long the value it spells.
        assert!(named(4, 11).is_some(), "on `#{{`");
        assert!(named(4, 17).is_some(), "on `}}`");
        assert_eq!(named(4, 18), None, "`(` after `}}`");
        assert_eq!(named(4, 19), None, "`*`");
        // `:"#{name}"`'s value is `#{name}`, the `"` after it no name's.
        assert!(named(5, 18).is_some(), "on `#{{`");
        assert!(named(5, 24).is_some(), "on `}}`");
        assert_eq!(named(5, 25), None, "`\"` after `}}`");
        assert_eq!(named(5, 26), None, "`,`");
    }

    #[test]
    fn an_alias_keywords_old_name_reads_as_a_call_of_it_on_self() {
        let source = b"class W\n  def go; end\n  alias went go\n  alias :ran :go\n  class << self\n    alias made new\n  end\nend\n";
        // (line, col, the call read, on the class side)
        let cases = [
            (3, 14, Some(("go", false))),
            (3, 15, Some(("go", false))),
            (4, 14, Some(("go", false))),
            (4, 15, Some(("go", false))),
            (6, 16, Some(("new", true))),
            (3, 3, None),  // the keyword
            (3, 13, None), // the space between
        ];
        for (line, col, want) in cases {
            let found = match at(source, line, col) {
                Some(Under::Call(call)) => Some((call.name, call.singleton, call.recv)),
                _ => None,
            };
            let want = want.map(|(n, s)| (n.to_string(), s, RecvShape::Implicit));
            assert_eq!(found, want, "{line}:{col}");
        }
    }

    #[test]
    fn a_prefixed_enum_member_reads_as_the_methods_it_makes() {
        let source = b"class W\n  enum :mode, { on: 0, \"off\" => 1 }, prefix: true\n  enum :level, [:low, :high], suffix: true, scopes: false\nend\n";
        // (line, col, the name the def read starts with)
        let cases = [
            (2, 17, Some("mode_on")),
            (2, 18, Some("mode_on")),
            (2, 19, None), // `:` after the label
            (2, 24, Some("mode_off")),
            (2, 28, Some("mode_off")), // the closing quote
            (2, 29, None),
            (3, 17, Some("low_level")),
            (3, 20, Some("low_level")),
            (3, 21, None),
            (3, 24, Some("high_level")),
        ];
        for (line, col, want) in cases {
            let found = match at(source, line, col) {
                Some(Under::Definition(def)) => Some(def.name),
                _ => None,
            };
            assert_eq!(
                found.is_some(),
                want.is_some(),
                "{line}:{col} read {found:?}"
            );
            if let (Some(found), Some(want)) = (found, want) {
                assert!(found.starts_with(want), "{line}:{col} read {found}");
            }
        }
    }

    #[test]
    fn a_column_snaps_to_where_a_name_is_written() {
        let facts = crate::extract::extract(b"class W\n  def go; end\n  alias went go\nend\n");
        let col = NonZeroU32::new(3);
        let Some((Under::Definition(def), Some(snapped))) = at_or_snap(&facts, 3, col) else {
            panic!("expected to snap to the alias");
        };
        assert_eq!((def.name.as_str(), snapped.col), ("went", 9));
    }

    #[test]
    fn a_method_call_is_found_and_carries_its_receiver_shape() {
        let source = b"class W\n  def go\n    helper\n  end\nend\n";
        let Some(Under::Call(call)) = at(source, 3, 5) else {
            panic!("expected a call");
        };
        assert_eq!(call.name, "helper");
        assert_eq!(call.recv, crate::core::RecvShape::Implicit);
    }

    #[test]
    fn the_word_under_the_cursor_is_read_whole() {
        let source = b"x = 5\n  normalize(super(value))\n";
        assert_eq!(word_at(source, 2, 15).as_deref(), Some("super"));
        assert_eq!(word_at(source, 2, 5).as_deref(), Some("normalize"));
        assert_eq!(word_at(source, 1, 2), None, "whitespace");
        assert_eq!(word_at(source, 9, 1), None, "past the end");
    }

    #[test]
    fn whitespace_is_not_a_fact() {
        assert!(at(b"class W\nend\n", 1, 1).is_none());
    }

    #[test]
    fn a_column_past_its_line_is_the_lines_end() {
        let source = b"ab\ncount = 1\nlast";
        for (line, col, offset) in [
            (1, 1, Some(0)),
            (1, 2, Some(1)),
            (1, 99, Some(2)),
            (2, 99, Some(12)),
            (3, 99, Some(17)),
            (4, 1, None),
            (1, 0, None),
        ] {
            assert_eq!(offset_of(source, line, col), offset, "{line}:{col}");
        }
    }
}
