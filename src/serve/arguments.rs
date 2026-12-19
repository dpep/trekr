//! The call whose argument list the cursor is in: which of its keywords can
//! still be written (completion), and which parameter is being written
//! (`textDocument/signatureHelp`). DEC-895.
//!
//! The list is mid-edit, so a stand-in is put where an argument is missing
//! and Prism's recovery does the rest; the call is then read off the tree and
//! resolved as any other.

// Scans Ruby as text: a str slice must say why its offset is a char boundary (DEC-835).
#![deny(clippy::string_slice)]

use super::handlers::{self, Landed};
use super::state::{Located, Session};
use super::{convert, doc};
use crate::core::text::is_ident;
use crate::core::{Def, Facts, Param, ParamKind, Pos, RecvShape};
use crate::prism::Offsets as _;
use lsp_types::{
    Documentation, MarkupContent, MarkupKind, ParameterInformation, ParameterLabel, SignatureHelp,
    SignatureHelpParams, SignatureInformation,
};
use ruby_prism::{Node, Visit};
use std::ops::Range;

/// Stands in for an argument not written yet. A name nothing defines.
const PLACEHOLDER: &str = "trekr_argument_placeholder";

/// A call, and where in its arguments the cursor is.
#[derive(Debug, PartialEq)]
struct OpenCall {
    /// Where the method's name is written, in bytes.
    name: usize,
    slot: Slot,
    /// The keywords already written, the one at the cursor aside.
    given: Vec<String>,
    /// How many arguments are positional; unknown past a splat.
    positional: Option<usize>,
    /// A positional argument follows the keywords, which Ruby refuses.
    out_of_order: bool,
    /// The bare word at the cursor, which may be a keyword's name half typed.
    word: Option<String>,
}

#[derive(Debug, PartialEq)]
enum Slot {
    Positional(usize),
    /// In the keywords, which start at this argument.
    Keyword(usize, Key),
    /// After a splat, or on a block argument: no one parameter.
    Unknown,
}

#[derive(Debug, PartialEq)]
enum Key {
    Named(String),
    /// Past those written: the next is not named yet.
    Next,
    /// `"a" => 1`, or a `**splat`.
    Other,
}

/// The innermost call whose argument list holds `offset`. A block's body, or
/// a `def`'s, is not its caller's arguments.
fn open_call(source: &[u8], offset: usize) -> Option<OpenCall> {
    let parsed = crate::prism::parse(source);
    let mut finder = Finder {
        offset,
        found: None,
    };
    finder.visit(&parsed.node());
    finder.found
}

struct Finder {
    offset: usize,
    found: Option<OpenCall>,
}

impl Finder {
    fn holds(&self, range: Range<usize>) -> bool {
        range.contains(&self.offset)
    }

    fn consider<'pr>(
        &mut self,
        name: usize,
        parens: (Option<Range<usize>>, Option<Range<usize>>),
        arguments: Option<ruby_prism::ArgumentsNode<'pr>>,
        block: Option<Node<'pr>>,
    ) {
        let written = arguments.as_ref().map(|a| span(&a.location()));
        let region = match parens {
            (Some(open), Some(close)) if !close.is_empty() => open.end..close.start,
            // Not closed yet: as far as its last argument goes.
            (Some(open), _) => {
                let block = block
                    .filter(|b| b.as_block_argument_node().is_some())
                    .map(|b| b.location().end_offset());
                let end = written.map(|w| w.end).max(block).unwrap_or(open.end);
                open.end..end
            }
            (None, _) => match written {
                Some(written) => written,
                None => return,
            },
        };
        if !self.holds(region) {
            return;
        }
        let arguments: Vec<Node<'pr>> = arguments
            .map(|a| a.arguments().iter().collect())
            .unwrap_or_default();
        self.found = Some(self.read(name, &arguments));
    }

    fn read(&self, name: usize, arguments: &[Node<'_>]) -> OpenCall {
        let mut given = Vec::new();
        let mut keywords_from = None;
        let mut splat = false;
        let mut positional = 0;
        let mut out_of_order = false;
        let mut slot = Slot::Unknown;
        let mut word = None;
        for (index, argument) in arguments.iter().enumerate() {
            let here = self.holds(span(&argument.location()));
            if let Some(hash) = argument.as_keyword_hash_node() {
                keywords_from.get_or_insert(index);
                if here {
                    slot = Slot::Keyword(index, Key::Next);
                }
                for element in hash.elements().iter() {
                    let key = element.as_assoc_node().map(|a| a.key());
                    let named = key.as_ref().and_then(symbol);
                    // A positional here is read as a key with no `=>`.
                    out_of_order |= named.is_none()
                        && element.as_assoc_node().is_some_and(|a| {
                            a.operator_loc().is_none_or(|l| l.as_slice().is_empty())
                        })
                        && !key.as_ref().is_some_and(is_placeholder);
                    match (self.holds(span(&element.location())), named) {
                        (true, Some(name)) => slot = Slot::Keyword(index, Key::Named(name)),
                        // Prism takes the stand-in for a key with no value.
                        (true, None) if key.as_ref().is_some_and(is_placeholder) => {}
                        (true, None) => {
                            slot = Slot::Keyword(index, Key::Other);
                            word = key.as_ref().and_then(bare_word);
                        }
                        (false, Some(key)) => given.push(key),
                        (false, None) => {}
                    }
                }
                continue;
            }
            splat |= argument.as_splat_node().is_some();
            positional += 1;
            // An argument not named yet, after the keywords, is the next one.
            out_of_order |= keywords_from.is_some() && !is_placeholder(argument);
            if here {
                word = bare_word(argument);
                slot = match keywords_from {
                    Some(from) => Slot::Keyword(from, Key::Next),
                    None if splat => Slot::Unknown,
                    None => Slot::Positional(index),
                };
            }
        }
        OpenCall {
            name,
            slot,
            given,
            positional: (!splat).then_some(positional),
            out_of_order,
            word,
        }
    }

    /// A body runs on its own: what is written there is no argument.
    fn body(&mut self, location: &ruby_prism::Location<'_>) {
        if self.holds(span(location)) {
            self.found = None;
        }
    }
}

fn span(location: &ruby_prism::Location<'_>) -> Range<usize> {
    location.start_offset()..location.end_offset()
}

fn is_placeholder(node: &Node<'_>) -> bool {
    node.as_call_node()
        .is_some_and(|c| c.name().as_slice() == PLACEHOLDER.as_bytes())
}

/// A name alone — `su`, not `su.x` or `su(1)` — as a keyword's is typed.
fn bare_word(node: &Node<'_>) -> Option<String> {
    let name = match (node.as_local_variable_read_node(), node.as_call_node()) {
        (Some(local), _) => local.name(),
        (None, Some(call))
            if call.receiver().is_none()
                && call.arguments().is_none()
                && call.opening_loc().is_none()
                && call.block().is_none() =>
        {
            call.name()
        }
        _ => return None,
    };
    String::from_utf8(name.as_slice().to_vec())
        .ok()
        .filter(|name| name != PLACEHOLDER)
}

fn symbol(node: &Node<'_>) -> Option<String> {
    String::from_utf8(node.as_symbol_node()?.unescaped().to_vec()).ok()
}

impl<'pr> Visit<'pr> for Finder {
    fn visit_call_node(&mut self, node: &ruby_prism::CallNode<'pr>) {
        // `a + b`, `h[k]` and `x.y = z` are calls with arguments, but not
        // with an argument list.
        let named = node
            .message_loc()
            .filter(|m| matches!(m.as_slice().first(), Some(b) if b.is_ascii_alphabetic() || *b == b'_' || !b.is_ascii()))
            .filter(|_| !node.name().as_slice().ends_with(b"="));
        if let Some(message) = named {
            self.consider(
                message.start_offset(),
                (
                    node.opening_loc().map(|l| span(&l)),
                    node.closing_loc().map(|l| span(&l)),
                ),
                node.arguments(),
                node.block(),
            );
        }
        ruby_prism::visit_call_node(self, node);
    }

    fn visit_super_node(&mut self, node: &ruby_prism::SuperNode<'pr>) {
        self.consider(
            node.keyword_loc().start_offset(),
            (
                node.lparen_loc().map(|l| span(&l)),
                node.rparen_loc().map(|l| span(&l)),
            ),
            node.arguments(),
            node.block(),
        );
        ruby_prism::visit_super_node(self, node);
    }

    fn visit_block_node(&mut self, node: &ruby_prism::BlockNode<'pr>) {
        self.body(&node.location());
        ruby_prism::visit_block_node(self, node);
    }

    fn visit_lambda_node(&mut self, node: &ruby_prism::LambdaNode<'pr>) {
        self.body(&node.location());
        ruby_prism::visit_lambda_node(self, node);
    }

    fn visit_def_node(&mut self, node: &ruby_prism::DefNode<'pr>) {
        self.body(&node.location());
        ruby_prism::visit_def_node(self, node);
    }
}

/// The Ruby of `text` at its own offsets, a template's markup and every
/// comment blanked: what is left before the cursor is code.
fn code_of(path: &str, text: &str) -> Option<String> {
    let mut code = crate::extract::ruby_source(path, text.as_bytes()).into_owned();
    if code.len() != text.len() {
        return None;
    }
    let comments: Vec<Range<usize>> = crate::prism::parse(&code)
        .comments()
        .map(|c| span(&c.location()))
        .collect();
    for byte in comments.into_iter().flatten() {
        if let Some(byte) = code.get_mut(byte).filter(|b| **b != b'\n') {
            *byte = b' ';
        }
    }
    String::from_utf8(code).ok()
}

/// `text` with `new` written over `range`.
fn with(text: &str, range: Range<usize>, new: &str) -> String {
    let mut text = text.to_string();
    text.replace_range(range, new);
    text
}

/// The definition an open call lands on, read from its file.
fn definition_of(
    session: &mut Session,
    located: &Located,
    path: &str,
    text: &str,
    open: &OpenCall,
    note: fn(&crate::resolve::MethodAnswer),
) -> anyhow::Result<Option<(Landed, handlers::Described)>> {
    let facts: Facts = crate::extract::extract_file(path, text.as_bytes());
    let before = text.as_bytes().get(..open.name).unwrap_or_default();
    let line = before.iter().filter(|&&b| b == b'\n').count() as u32 + 1;
    let line_start = before
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |n| n + 1);
    let at = Pos {
        line,
        col: (open.name - line_start) as u32 + 1,
    };
    let Some(mut call) = facts
        .calls
        .iter()
        .find(|c| c.pos == at && c.recv != RecvShape::Symbol)
        .cloned()
    else {
        return Ok(None);
    };
    // More may follow, so the count so far rules no method out.
    call.argc = None;
    let Ok(landed) = handlers::landed(session, located, &facts, &call, note)? else {
        return Ok(None);
    };
    let described = landed.describe(session, &located.root);
    Ok(described.map(|d| (landed, d)))
}

/// A keyword a call takes and has not been given.
pub(super) struct Keyword {
    pub(super) name: String,
    pub(super) required: bool,
    /// The method that takes it, as Ruby's docs name one.
    pub(super) of: String,
    /// The method is a best guess, so its keywords are too.
    pub(super) guess: bool,
}

/// The keywords that can be written at `start..offset`, the word there being
/// one: directly in a call's arguments, not in a value, a hash or an array.
pub(super) fn keywords(
    session: &mut Session,
    located: &Located,
    path: &str,
    text: &str,
    start: usize,
    offset: usize,
) -> anyhow::Result<Vec<Keyword>> {
    let none = Ok(Vec::new());
    // Most words are written elsewhere, and the line says so unparsed.
    let line = text.get(..start).and_then(|t| t.rsplit('\n').next());
    if line.is_none_or(|l| !l.trim().is_empty() && !may_start_an_argument(l)) {
        return none;
    }
    let Some(code) = code_of(path, text) else {
        return none;
    };
    let (Some(lead), Some(rest)) = (code.get(..start), code.get(offset..)) else {
        return none;
    };
    let after = rest.trim_start_matches(is_ident);
    let word = start..offset + (rest.len() - after.len());
    let labelled = after.starts_with(':') && !after.starts_with("::");
    let next = after.trim_start_matches([' ', '\t']);
    if !may_start_an_argument(lead) || labelled || starts_an_argument(next) {
        return none;
    }
    let argument = format!("{PLACEHOLDER}: nil ");
    let Some(open) = open_call(with(&code, word.clone(), &argument).as_bytes(), start) else {
        return none;
    };
    let Slot::Keyword(from, Key::Named(key)) = &open.slot else {
        return none;
    };
    if key != PLACEHOLDER || open.out_of_order {
        return none;
    }
    let patched = with(text, word, &argument);
    let Some((landed, described)) = definition_of(session, located, path, &patched, &open, |_| ())?
    else {
        return none;
    };
    let takes = &described.takes;
    let members = by_member(takes) && *from == 0;
    Ok(takes
        .params
        .iter()
        .filter(|p| takes_by_name(p, members))
        .filter(|p| !open.given.contains(&p.name))
        .map(|p| Keyword {
            name: p.name.clone(),
            required: p.kind == ParamKind::Keyreq || takes.via.as_deref() == Some("Data.define"),
            of: described.qualified.clone(),
            guess: landed.caveat.is_some(),
        })
        .collect())
}

/// The `initialize` of a `Struct` or a `Data` takes its members in order or
/// by name.
fn by_member(def: &Def) -> bool {
    matches!(def.via.as_deref(), Some("Struct.new" | "Data.define"))
}

fn takes_by_name(param: &Param, members: bool) -> bool {
    matches!(param.kind, ParamKind::Keyreq | ParamKind::Key)
        || (members && param.kind == ParamKind::Opt)
}

/// After `(` or `,`, or a method's name and a space (`link_to na`).
fn may_start_an_argument(lead: &str) -> bool {
    let same_line = lead.trim_end_matches([' ', '\t']);
    lead.trim_end().ends_with(['(', ','])
        || (same_line.len() < lead.len()
            && same_line.ends_with(|c| is_ident(c) || matches!(c, '?' | '!')))
}

/// `textDocument/signatureHelp`: the method the cursor's call runs, and the
/// parameter being written. Nothing for a call trekr cannot place.
pub(crate) fn signature_help(
    session: &mut Session,
    params: SignatureHelpParams,
) -> anyhow::Result<Option<SignatureHelp>> {
    let at = params.text_document_position_params;
    let Some(path) = convert::uri_to_path(at.text_document.uri.as_str()) else {
        return Ok(None);
    };
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let Some(text) = session.document(&path).map(|d| d.text.clone()) else {
        return Ok(None);
    };
    let name = path.to_string_lossy();
    let offset = convert::offset_of(&text, at.position);
    let Some((patched, open)) = call_at(&name, &text, offset) else {
        return Ok(None);
    };
    let Some(located) = session.locate_query(&path) else {
        return Ok(None);
    };
    let Some((landed, described)) = definition_of(
        session,
        &located,
        &name,
        &patched,
        &open,
        handlers::note_uncertain,
    )?
    else {
        return Ok(None);
    };
    // What a macro made says nothing of the arguments it takes.
    if described.takes.params.is_empty() && described.takes.via.is_some() {
        return Ok(None);
    }
    let Some(text) = session.document(&described.file).map(|d| d.text.clone()) else {
        return Ok(None);
    };
    let (label, spans) = doc::call_signature(&described.takes, &described.qualified, &text);
    let active = active(&described.takes, &open).filter(|&i| i < spans.len());
    let parameters: Vec<ParameterInformation> = spans
        .iter()
        .map(|span| ParameterInformation {
            label: label_of(&label, span, session.label_offsets),
            documentation: None,
        })
        .collect();
    let card = handlers::Card {
        caveat: landed.caveat,
        doc: described.doc,
        ..Default::default()
    };
    let documentation = card.markdown();
    Ok(Some(SignatureHelp {
        // VS Code highlights none for an index past the last parameter, and
        // the first when it is left out.
        active_parameter: Some(active.unwrap_or(parameters.len()) as u32),
        active_signature: Some(0),
        signatures: vec![SignatureInformation {
            label,
            documentation: (!documentation.is_empty()).then_some(Documentation::MarkupContent(
                MarkupContent {
                    kind: MarkupKind::Markdown,
                    value: documentation,
                },
            )),
            parameters: Some(parameters),
            active_parameter: None,
        }],
    }))
}

#[expect(
    clippy::string_slice,
    reason = "a parameter's span starts and ends beside ASCII punctuation"
)]
fn label_of(label: &str, span: &Range<usize>, offsets: bool) -> ParameterLabel {
    let utf16 = |upto: usize| label[..upto].encode_utf16().count() as u32;
    match offsets {
        true => ParameterLabel::LabelOffsets([utf16(span.start), utf16(span.end)]),
        false => ParameterLabel::Simple(label[span.clone()].to_string()),
    }
}

/// The call being written at `offset`, and the text it was read from: with
/// an argument where the cursor waits for one.
fn call_at(path: &str, text: &str, offset: usize) -> Option<(String, OpenCall)> {
    let code = code_of(path, text)?;
    let as_written = |at| Some((text.to_string(), open_call(code.as_bytes(), at)?));
    let written = code.get(..offset)?.trim_end();
    let last = written.chars().next_back()?;
    // The cursor follows an argument, or is inside one.
    if !matches!(
        last,
        '(' | ','
            | ':'
            | '='
            | '&'
            | '|'
            | '+'
            | '-'
            | '*'
            | '/'
            | '%'
            | '<'
            | '>'
            | '['
            | '{'
            | '.'
    ) {
        return as_written(written.len() - last.len_utf8());
    }
    let next = code.get(offset..)?.trim_start_matches([' ', '\t']);
    if starts_an_argument(next) {
        return as_written(code.len() - next.len());
    }
    let open = open_call(with(&code, offset..offset, PLACEHOLDER).as_bytes(), offset)?;
    Some((with(text, offset..offset, PLACEHOLDER), open))
}

/// Is `next`, on the cursor's line, an argument already written? What ends a
/// list, or follows one, is not.
fn starts_an_argument(next: &str) -> bool {
    let word = next.split(|c| !is_ident(c)).next().unwrap_or_default();
    let follows = matches!(
        word,
        "do" | "end" | "if" | "unless" | "while" | "until" | "and" | "or" | "rescue" | "then"
    );
    let ends = [')', ',', ']', '}', ';', '\n', '\r'];
    !(next.is_empty() || follows || next.starts_with(ends) || next.starts_with(": "))
}

/// Which parameter the cursor's argument fills, as far as the call says.
fn active(def: &Def, open: &OpenCall) -> Option<usize> {
    let params = &def.params;
    let find = |test: &dyn Fn(&Param) -> bool| params.iter().position(test);
    let rest_of_keywords = || find(&|p| p.kind == ParamKind::Keyrest);
    let named = |members: bool, test: &dyn Fn(&Param) -> bool| {
        find(&|p| takes_by_name(p, members) && test(p)).or_else(rest_of_keywords)
    };
    let next = |members: bool| named(members, &|p| !open.given.contains(&p.name));
    // A keyword's name being typed, before its colon.
    let members = by_member(def) && matches!(open.slot, Slot::Keyword(0, _) | Slot::Positional(0));
    let typing = open.word.as_deref().and_then(|word| {
        find(&|p| {
            takes_by_name(p, members) && !open.given.contains(&p.name) && p.name.starts_with(word)
        })
    });
    if typing.is_some() {
        return typing;
    }
    match &open.slot {
        Slot::Positional(index) => {
            filled_by(params, *index, open.positional).or_else(|| next(false))
        }
        Slot::Keyword(from, key) => {
            let members = by_member(def) && *from == 0;
            let found = match key {
                Key::Named(name) => named(members, &|p| p.name == *name),
                Key::Next => next(members),
                Key::Other => rest_of_keywords(),
            };
            // A method without keywords takes them as one last Hash.
            let takes_any = params
                .iter()
                .any(|p| takes_by_name(p, members) || p.kind == ParamKind::Keyrest);
            found.or_else(|| {
                (!takes_any)
                    .then(|| filled_by(params, *from, Some(from + 1)))
                    .flatten()
            })
        }
        Slot::Unknown => None,
    }
}

/// The parameter that positional argument `index` of `count` binds to.
/// Ruby fills the required ones at both ends first, then the optional ones,
/// and a splat takes what is left.
fn filled_by(params: &[Param], index: usize, count: Option<usize>) -> Option<usize> {
    let of = |kind: ParamKind| -> Vec<usize> {
        let places = params.iter().enumerate();
        places
            .filter(|(_, p)| p.kind == kind)
            .map(|(i, _)| i)
            .collect()
    };
    let (lead, post) = (of(ParamKind::Req), of(ParamKind::Post));
    let mut order = lead;
    let spare = count
        .unwrap_or(usize::MAX)
        .saturating_sub(order.len() + post.len());
    let optional = of(ParamKind::Opt);
    let rest = of(ParamKind::Rest);
    let left = spare.saturating_sub(optional.len());
    order.extend(optional.into_iter().take(spare));
    if let Some(&rest) = rest.first() {
        // Only as far as `index`: the rest may be without end.
        let wanted = (index + 1).saturating_sub(order.len());
        order.extend(std::iter::repeat_n(rest, left.min(wanted)));
    }
    order.extend(post);
    order.get(index).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The call at `|`, as signature help asks: its name, slot and keywords.
    fn at(marked: &str) -> Option<(String, Slot, Vec<String>)> {
        let offset = marked.find('|').expect("a cursor");
        let text = marked.replacen('|', "", 1);
        let (patched, open) = call_at("a.rb", &text, offset)?;
        let name = patched
            .get(open.name..)?
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        Some((name, open.slot, open.given))
    }

    fn slot(marked: &str) -> Option<(String, Slot)> {
        at(marked).map(|(name, slot, _)| (name, slot))
    }

    fn positional(name: &str, index: usize) -> Option<(String, Slot)> {
        Some((name.into(), Slot::Positional(index)))
    }

    #[test]
    fn finds_the_call_in_an_unfinished_list() {
        assert_eq!(slot("foo(|"), positional("foo", 0));
        assert_eq!(slot("foo(|)"), positional("foo", 0));
        assert_eq!(slot("foo(a, |"), positional("foo", 1));
        assert_eq!(slot("foo(a|, b)"), positional("foo", 0));
        assert_eq!(slot("foo(|a, b)"), positional("foo", 0));
        assert_eq!(slot("foo(a + |"), positional("foo", 0));
        assert_eq!(slot("foo a, |"), positional("foo", 1));
        assert_eq!(slot("super(a, |"), positional("super", 1));
        assert_eq!(slot("foo('a, |b')"), positional("foo", 0));
        assert_eq!(
            slot("def x\n  w.foo(a, |\n  bar\nend\n"),
            positional("foo", 1)
        );
        assert_eq!(slot("foo(\n  a,\n  |\n)\n"), positional("foo", 1));
        // The arguments go on below the cursor, or other code does.
        for after in [
            "\n  a,\n  b\n)\n",
            "\n  a, k: 1,\n)\n",
            "\n  bar 1\n  baz(2)\nend\n",
            "\nend\n",
            "\n\n  def y\n  end\nend\n",
            "\n  x = 1\nend\nend\n",
            "\n  if a\n    b\n  end\nend\n",
        ] {
            for (before, index) in [("foo(|", 0), ("foo(z, |", 1)] {
                let text = format!("class A\ndef x\n  {before}{after}");
                assert_eq!(slot(&text), positional("foo", index), "{text}");
            }
        }
    }

    #[test]
    fn the_innermost_list_wins_and_a_closed_one_is_left() {
        assert_eq!(slot("foo(a, bar(|"), positional("bar", 0));
        assert_eq!(slot("foo(a, bar(b)|"), positional("foo", 1));
        assert_eq!(slot("foo(a)|"), None);
        assert_eq!(slot("foo(h[|"), positional("foo", 0));
    }

    #[test]
    fn a_body_is_not_its_callers_arguments() {
        assert_eq!(
            slot("foo(a) { |x| b + | }".replacen("|x| ", "", 1).as_str()),
            None
        );
        assert_eq!(slot("foo(-> { b + | })"), None);
        assert_eq!(slot("foo(bar { b + | })"), None);
    }

    #[test]
    fn keywords_are_read_by_name() {
        let keyword = |name: &str, key: Option<&str>| {
            let key = key.map_or(Key::Next, |k| Key::Named(k.into()));
            Some((name.to_string(), Slot::Keyword(0, key)))
        };
        assert_eq!(slot("foo(a: |"), keyword("foo", Some("a")));
        assert_eq!(slot("foo(a: 1|"), keyword("foo", Some("a")));
        let (_, slot, given) = at("foo(a: 1, |").unwrap();
        assert_eq!(slot, Slot::Keyword(0, Key::Next));
        assert_eq!(given, ["a"]);
    }

    #[test]
    fn a_positional_after_the_keywords_is_out_of_order() {
        let of = |source: &str| open_call(source.as_bytes(), 4).unwrap().out_of_order;
        assert!(of("foo(a: nil , 2)"));
        assert!(of("foo(a: nil , b)"));
        assert!(!of("foo(a: nil , b: 2, 'c' => 1, **d, &e)"));
        assert!(!of("foo(a: nil , b:)"));
    }

    #[test]
    fn a_splat_hides_which_argument_comes_next() {
        assert_eq!(slot("foo(*a, |"), Some(("foo".into(), Slot::Unknown)));
        assert_eq!(slot("foo(a, &b|"), Some(("foo".into(), Slot::Unknown)));
    }

    #[test]
    fn what_is_not_an_argument_is_read_past() {
        assert_eq!(slot("foo(1, # one\n  |\n)"), positional("foo", 1));
        assert_eq!(slot("foo(1, # one\n  |2)"), positional("foo", 1));
        assert_eq!(slot("foo(1,\n  # two\n  |\n)"), positional("foo", 1));
        assert_eq!(slot("foo 1, | do |x|\nend"), positional("foo", 1));
        assert_eq!(slot("foo 1, | if x"), positional("foo", 1));
        assert_eq!(slot("x ? foo(1, | : 2"), positional("foo", 1));
        assert_eq!(slot("foo 1, |done"), positional("foo", 1));
    }

    /// The parameter highlighted at `|`, in a call to the first method of
    /// `source`.
    fn highlighted(source: &str, marked: &str) -> Option<String> {
        let facts = crate::extract::extract_file("a.rb", source.as_bytes());
        let called = |d: &&Def| matches!(d.name.as_str(), "foo" | "initialize");
        let def = facts.defs.iter().find(called).unwrap();
        let text = marked.replacen('|', "", 1);
        let (_, open) = call_at("a.rb", &text, marked.find('|')?)?;
        active(def, &open).map(|i| def.params[i].name.clone())
    }

    /// Each expectation is what Ruby 3.4 binds, the call being whole as it
    /// stands at the cursor.
    #[test]
    fn the_parameter_an_argument_fills() {
        let is = |params: &str, marked: &str, want: Option<&str>| {
            assert_eq!(
                highlighted(&format!("def foo({params}); end"), marked).as_deref(),
                want,
                "foo({params}) at {marked}"
            );
        };
        is("a, b = 1, *c", "foo(1, |", Some("b"));
        is("a, b = 1, *c", "foo(1, 2, 3, 4, |", Some("c"));
        is("a", "foo(1, |", None);
        is("a = 1, b", "foo(|5)", Some("b"));
        is("a = 1, b", "foo(|5, 6)", Some("a"));
        is("a, b = 1, c", "foo(1, |2)", Some("c"));
        is("a, b = 1, c", "foo(1, |2, 3)", Some("b"));
        is("*a, z", "foo(1, |2, 3)", Some("a"));
        is("*a, z", "foo(1, 2, |3)", Some("z"));
        is("a, k:, o: 1", "foo(1, |", Some("k"));
        is("a, k:, o: 1", "foo(1, k: 2, |", Some("o"));
        is("a, k:, o: 1", "foo(1, o: |", Some("o"));
        is("a, k:, **r", "foo(1, z: |", Some("r"));
        is("a, k:, **r", "foo(1, 'z' => |1)", Some("r"));
        is("a, k:", "foo(1, **|h)", None);
        is("a, opts", "foo(1, z: |", Some("opts"));
        is("a, k:", "foo(1, z: |", None);
        is("a, k:", "foo(*x, |", None);
    }

    #[test]
    fn a_keyword_half_typed_is_the_one_it_starts() {
        let is = |params: &str, marked: &str, want: Option<&str>| {
            assert_eq!(
                highlighted(&format!("def foo({params}); end"), marked).as_deref(),
                want,
                "foo({params}) at {marked}"
            );
        };
        is(
            "to:, subject:, body: nil",
            "foo(to: 1, su|",
            Some("subject"),
        );
        is(
            "to:, subject:, body: nil",
            "foo(to: 1, subject|",
            Some("subject"),
        );
        is("to:, subject:, body: nil", "foo(bo|", Some("body"));
        is("a, punct: '!'", "foo('hi', pu|", Some("punct"));
        is("a, punct: '!'", "foo('hi', punct|", Some("punct"));
        is("a, b, punct: '!'", "foo('hi', x|", Some("b"));
        is("a, punct: '!'", "foo(pu|", Some("punct"));
        is("a, punct: '!'", "foo(punct.size|", Some("a"));
    }

    #[test]
    fn a_struct_and_a_data_take_members_by_name() {
        for made in ["P = Data.define(:a, :b)", "P = Struct.new(:a, :b)"] {
            let at = |marked| highlighted(made, marked);
            assert_eq!(at("P.new(a: 1, b: |").as_deref(), Some("b"), "{made}");
            assert_eq!(at("P.new(a: 1, |").as_deref(), Some("b"), "{made}");
            assert_eq!(at("P.new(1, |").as_deref(), Some("b"), "{made}");
        }
    }
}
