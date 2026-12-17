//! The call whose argument list the cursor is in: which of its keywords can
//! still be written (completion), and which parameter is being written
//! (`textDocument/signatureHelp`). DEC-895.
//!
//! The list is mid-edit, so a stand-in is put where an argument is missing
//! and Prism's recovery does the rest; the call is then read off the tree and
//! resolved as any other.

// Scans Ruby as text: a str slice must say why its offset is a char boundary (DEC-835).
#![deny(clippy::string_slice)]

use super::convert;
use super::handlers::{self, Landed};
use super::state::{Located, Session};
use crate::core::{Facts, Param, ParamKind, Pos, RecvShape};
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
}

#[derive(Debug, PartialEq)]
enum Slot {
    Positional(usize),
    /// In the keywords, which start at this argument; on the one named, or
    /// past them all.
    Keyword(usize, Option<String>),
    /// After a splat, or on a block argument: no one parameter.
    Unknown,
}

/// The innermost call whose argument list holds `offset`. A block's body, or
/// a `def`'s, is not its caller's arguments.
fn open_call(source: &[u8], offset: usize) -> Option<OpenCall> {
    let parsed = ruby_prism::parse(source);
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
        let mut slot = Slot::Unknown;
        for (index, argument) in arguments.iter().enumerate() {
            let here = self.holds(span(&argument.location()));
            if let Some(hash) = argument.as_keyword_hash_node() {
                keywords_from.get_or_insert(index);
                if here {
                    slot = Slot::Keyword(index, None);
                }
                for element in hash.elements().iter() {
                    let key = element.as_assoc_node().and_then(|a| symbol(&a.key()));
                    match (self.holds(span(&element.location())), key) {
                        (true, key) => slot = Slot::Keyword(index, key),
                        (false, Some(key)) => given.push(key),
                        (false, None) => {}
                    }
                }
            } else if here {
                slot = match keywords_from {
                    Some(from) => Slot::Keyword(from, None),
                    None if splat => Slot::Unknown,
                    None => Slot::Positional(index),
                };
            }
            splat |= argument.as_splat_node().is_some();
        }
        OpenCall { name, slot, given }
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

/// Prism's view of `text`, a template's Ruby blanked around.
fn call_in(path: &str, text: &str, offset: usize) -> Option<OpenCall> {
    open_call(&crate::extract::ruby_source(path, text.as_bytes()), offset)
}

/// The definition an open call lands on, read from its file.
fn definition_of(
    session: &mut Session,
    located: &Located,
    path: &str,
    text: &str,
    open: &OpenCall,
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
    let Ok(landed) = handlers::landed(session, located, &facts, &call)? else {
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
#[expect(
    clippy::string_slice,
    reason = "start and offset are the completed word's own bounds"
)]
pub(super) fn keywords(
    session: &mut Session,
    located: &Located,
    path: &str,
    text: &str,
    start: usize,
    offset: usize,
) -> anyhow::Result<Vec<Keyword>> {
    let (lead, rest) = (&text[..start], &text[offset..]);
    if !may_start_an_argument(lead) || (rest.starts_with(':') && !rest.starts_with("::")) {
        return Ok(Vec::new());
    }
    let patched = format!("{lead}{PLACEHOLDER}: nil {rest}");
    let Some(open) = call_in(path, &patched, start) else {
        return Ok(Vec::new());
    };
    if !matches!(&open.slot, Slot::Keyword(_, Some(key)) if key == PLACEHOLDER) {
        return Ok(Vec::new());
    }
    let Some((landed, described)) = definition_of(session, located, path, &patched, &open)? else {
        return Ok(Vec::new());
    };
    Ok(described
        .takes
        .params
        .iter()
        .filter(|p| matches!(p.kind, ParamKind::Keyreq | ParamKind::Key))
        .filter(|p| !open.given.contains(&p.name))
        .map(|p| Keyword {
            name: p.name.clone(),
            required: p.kind == ParamKind::Keyreq,
            of: described.qualified.clone(),
            guess: landed.caveat.is_some(),
        })
        .collect())
}

/// After `(` or `,`, or a method's name and a space (`link_to na`).
fn may_start_an_argument(lead: &str) -> bool {
    let name_byte = |c: char| c.is_alphanumeric() || matches!(c, '_' | '?' | '!');
    let same_line = lead.trim_end_matches([' ', '\t']);
    lead.trim_end().ends_with(['(', ','])
        || (same_line.len() < lead.len() && same_line.ends_with(name_byte))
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
    let Some((landed, described)) = definition_of(session, &located, &name, &patched, &open)?
    else {
        return Ok(None);
    };
    // What a macro made says nothing of the arguments it takes.
    if described.takes.params.is_empty() && described.takes.via.is_some() {
        return Ok(None);
    }
    let (label, spans) = described.for_a_call;
    let active = active(&described.takes.params, &open).filter(|&i| i < spans.len());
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
        // An index past the last parameter highlights none; leaving it out
        // means the first.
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
#[expect(
    clippy::string_slice,
    reason = "offset_of answers a char boundary, and trimming keeps to them"
)]
fn call_at(path: &str, text: &str, offset: usize) -> Option<(String, OpenCall)> {
    let as_written = |offset| Some((text.to_string(), call_in(path, text, offset)?));
    let (before, after) = (&text[..offset], &text[offset..]);
    let written = before.trim_end();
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
    let next = after.trim_start_matches([' ', '\t']);
    let ends = [")", ",", "]", "}", ";", "\n", "\r", "#", "%>", "-%>"];
    if !next.is_empty() && !ends.iter().any(|end| next.starts_with(end)) {
        return as_written(text.len() - next.len());
    }
    let patched = format!("{before}{PLACEHOLDER}{after}");
    let open = call_in(path, &patched, offset)?;
    Some((patched, open))
}

/// Which parameter the cursor's argument fills, as far as the call says.
fn active(params: &[Param], open: &OpenCall) -> Option<usize> {
    let keyword = |p: &Param| matches!(p.kind, ParamKind::Keyreq | ParamKind::Key);
    let place = |test: &dyn Fn(&Param) -> bool| params.iter().position(test);
    let rest_of_keywords = || place(&|p| p.kind == ParamKind::Keyrest);
    let next_keyword =
        || place(&|p| keyword(p) && !open.given.contains(&p.name)).or_else(rest_of_keywords);
    let positional = |index: usize| {
        let mut slots = params.iter().enumerate().filter(|(_, p)| {
            matches!(
                p.kind,
                ParamKind::Req | ParamKind::Opt | ParamKind::Rest | ParamKind::Post
            )
        });
        let rest = place(&|p| p.kind == ParamKind::Rest);
        slots
            .nth(index)
            .map(|(i, _)| i)
            .filter(|&i| rest.is_none_or(|rest| i <= rest))
            .or(rest)
    };
    match &open.slot {
        Slot::Positional(index) => positional(*index).or_else(next_keyword),
        // A method without keywords takes them as one last Hash.
        Slot::Keyword(from, name) => name
            .as_ref()
            .and_then(|name| place(&|p| keyword(p) && p.name == *name))
            .or_else(|| match name {
                Some(_) => rest_of_keywords(),
                None => next_keyword(),
            })
            .or_else(|| {
                let takes = params
                    .iter()
                    .any(|p| keyword(p) || p.kind == ParamKind::Keyrest);
                (!takes).then(|| positional(*from)).flatten()
            }),
        Slot::Unknown => None,
    }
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
            Some((name.to_string(), Slot::Keyword(0, key.map(String::from))))
        };
        assert_eq!(slot("foo(a: |"), keyword("foo", Some("a")));
        assert_eq!(slot("foo(a: 1|"), keyword("foo", Some("a")));
        let (_, slot, given) = at("foo(a: 1, |").unwrap();
        assert_eq!(slot, Slot::Keyword(0, None));
        assert_eq!(given, ["a"]);
    }

    #[test]
    fn a_splat_hides_which_argument_comes_next() {
        assert_eq!(slot("foo(*a, |"), Some(("foo".into(), Slot::Unknown)));
        assert_eq!(slot("foo(a, &b|"), Some(("foo".into(), Slot::Unknown)));
    }

    /// The parameter highlighted at `|`, in a call to a method taking `params`.
    fn highlighted(params: &str, marked: &str) -> Option<String> {
        let source = format!("def foo({params}); end");
        let facts = crate::extract::extract_file("a.rb", source.as_bytes());
        let params = &facts.defs[0].params;
        let (_, slot, given) = at(marked)?;
        let open = OpenCall {
            name: 0,
            slot,
            given,
        };
        active(params, &open).map(|i| params[i].name.clone())
    }

    #[test]
    fn the_parameter_an_argument_fills() {
        let is = |params: &str, marked: &str, want: Option<&str>| {
            assert_eq!(
                highlighted(params, marked).as_deref(),
                want,
                "foo({params}) at {marked}"
            );
        };
        is("a, b = 1, *c", "foo(1, |", Some("b"));
        is("a, b = 1, *c", "foo(1, 2, 3, 4, |", Some("c"));
        is("a", "foo(1, |", None);
        is("a, k:, o: 1", "foo(1, |", Some("k"));
        is("a, k:, o: 1", "foo(1, k: 2, |", Some("o"));
        is("a, k:, o: 1", "foo(1, o: |", Some("o"));
        is("a, k:, **r", "foo(1, z: |", Some("r"));
        is("a, opts", "foo(1, z: |", Some("opts"));
        is("a, k:", "foo(1, z: |", None);
        is("a, k:", "foo(*x, |", None);
    }
}
