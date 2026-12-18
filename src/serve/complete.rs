//! `textDocument/completion` — what can be written here, ranked by where it
//! comes from (DEC-040).
//!
//! Four contexts, read off the text before the cursor:
//!
//! * **`recv.`** — the members of whatever the receiver ladder says `recv` is:
//!   its own methods first, then each ancestor's in lookup order, private ones
//!   only when the receiver is `self`. An untyped receiver gets a short,
//!   disclosed list of same-prefix names rather than a flood.
//! * **`Scope::`** — the constants declared inside that namespace.
//! * **`@`, `@@`** — the variables set on the object `self` is there.
//! * **a bare word** — in a call's arguments, the keywords it still takes;
//!   then locals and parameters in scope, then the enclosing
//!   class's methods up its chain, then constants from the innermost lexical
//!   scope outward.
//!
//! The buffer is mid-edit and often does not parse where the cursor is, so the
//! word being typed is swapped for a placeholder identifier before parsing:
//! `foo.` becomes `foo.trekr_…`, a call the extractor records with its
//! receiver, nesting and singleton-ness — exactly what the ladder needs.

// Scans Ruby as text: a str slice must say why its offset is a char boundary (DEC-835).
#![deny(clippy::string_slice)]

use super::handlers;
use super::state::Session;
use crate::core::text::trailing_run;
use crate::core::{Facts, RecvShape, Visibility};
use crate::query::position::{self, Under};
use crate::tree::Tree;
use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionItemLabelDetails, CompletionList,
    CompletionParams, CompletionResponse,
};
use std::collections::{HashMap, HashSet};

/// What the cursor is completing.
#[derive(Debug, PartialEq)]
enum Context {
    /// After `.` or `&.`.
    Member,
    /// After `Scope::` — the scope as written, empty for a leading `::`.
    Scope(String),
    /// After `@` or `@@`, which the prefix carries.
    Variable,
    /// A word on its own.
    Bare,
}

/// The most items one answer carries. A Rails model's chain has thousands of
/// methods; past this the list is marked incomplete and the client asks again
/// as the prefix narrows it.
const MAX_ITEMS: usize = 300;

/// How many names an untyped receiver is offered — enough to be useful, few
/// enough that it cannot pass for knowledge.
const MAX_GUESSES: usize = 20;

/// Stands in for the word being typed so the buffer parses there. A method
/// name nothing defines, so it never matches a real lookup.
const PLACEHOLDER: &str = "trekr_completion_placeholder";
const CONST_PLACEHOLDER: &str = "TrekrCompletionPlaceholder";

/// A checkout's tree listed for completion: namespaces by scope, methods by
/// owner. Built once per tree.
pub(crate) struct Members {
    methods: HashMap<(String, bool), Box<[Member]>>,
    /// The names an owner asserts a visibility of (`private :x`, DEC-004),
    /// and whether it lets an explicit receiver call them: rows, not
    /// methods, which a lookup meets first (DEC-913).
    asserted: HashMap<(String, bool), Vec<(String, bool)>>,
    /// Scope FQN (empty for top level) → its direct constants and their kinds.
    children: HashMap<String, Vec<(String, String)>>,
    /// Every method name and how many definitions carry it, sorted by name —
    /// the pool for an untyped receiver, and what a member's `name` indexes.
    names: Vec<(String, usize)>,
    /// The macros that make methods, which a member's `via` indexes.
    vias: Vec<String>,
}

/// What a completion item needs of a method, and no more: a checkout holds
/// hundreds of thousands, so its strings are indices into `Members`' pools.
struct Member {
    name: u32,
    via: Option<u32>,
    private: bool,
    rbi: bool,
}

impl Members {
    /// Nothing listed: what completion offers while the listing is made.
    fn empty() -> Members {
        Members {
            methods: HashMap::new(),
            asserted: HashMap::new(),
            children: HashMap::new(),
            names: Vec::new(),
            vias: Vec::new(),
        }
    }

    fn name(&self, member: &Member) -> &str {
        &self.names[member.name as usize].0
    }

    fn via(&self, member: &Member) -> Option<&str> {
        member.via.map(|via| self.vias[via as usize].as_str())
    }

    pub(crate) fn of(tree: &Tree) -> Members {
        let mut methods: HashMap<(String, bool), Vec<Member>> = HashMap::new();
        let mut asserted: HashMap<(String, bool), Vec<(String, bool)>> = HashMap::new();
        // Names and vias numbered as first met; names renumbered by name below.
        let mut name_pool: Vec<String> = Vec::new();
        let mut name_ids: HashMap<String, u32> = HashMap::new();
        let mut vias: Vec<String> = Vec::new();
        let mut via_ids: HashMap<String, u32> = HashMap::new();
        let intern = |pool: &mut Vec<String>, ids: &mut HashMap<String, u32>, s: &str| -> u32 {
            if let Some(&id) = ids.get(s) {
                return id;
            }
            pool.push(s.to_string());
            ids.insert(s.to_string(), (pool.len() - 1) as u32);
            (pool.len() - 1) as u32
        };
        tree.each_method(|owner, singleton, method| {
            // `private :puts` is a row of its own (DEC-004), not a method.
            if crate::core::asserts_visibility(method.via.as_deref()) {
                asserted
                    .entry((owner.to_string(), singleton))
                    .or_default()
                    .push((
                        method.name.clone(),
                        method.visibility != Visibility::Private,
                    ));
                return;
            }
            let name = intern(&mut name_pool, &mut name_ids, &method.name);
            let member = Member {
                private: method.met_visibility() == Visibility::Private
                    || crate::core::ruby::always_private(&method.name, singleton),
                rbi: method.site.is_rbi(),
                via: method
                    .via
                    .as_deref()
                    .map(|via| intern(&mut vias, &mut via_ids, via)),
                name,
            };
            methods
                .entry((owner.to_string(), singleton))
                .or_default()
                .push(member);
        });
        drop(name_ids);
        let mut children: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for (fqn, kind) in tree.declared() {
            let (scope, name) = match fqn.rsplit_once("::") {
                Some((scope, name)) => (scope.to_string(), name.to_string()),
                None => (String::new(), fqn.clone()),
            };
            children.entry(scope).or_default().push((name, kind));
        }
        // Number the names in name order, so a member's id sorts as its name.
        let mut counts = vec![0usize; name_pool.len()];
        for member in methods.values().flatten() {
            counts[member.name as usize] += 1;
        }
        let mut sorted: Vec<(String, usize, u32)> = (name_pool.into_iter().zip(counts).zip(0..))
            .map(|((name, count), first_met)| (name, count, first_met))
            .collect();
        sorted.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let mut renumber = vec![0u32; sorted.len()];
        for ((_, _, first_met), id) in sorted.iter().zip(0..) {
            renumber[*first_met as usize] = id;
        }
        // By name, so the list cut at `MAX_ITEMS` is the same list every time
        // and the one the client's own sort puts first. The table is a hash
        // map, and its order changed from one process to the next. Stable,
        // so a name's definitions keep the order a lookup would see them in.
        let methods = methods
            .into_iter()
            .map(|(owner, mut members)| {
                for member in &mut members {
                    member.name = renumber[member.name as usize];
                }
                members.sort_by_key(|member| member.name);
                (owner, members.into_boxed_slice())
            })
            .collect();
        for constants in children.values_mut() {
            constants.sort();
        }
        Members {
            methods,
            asserted,
            children,
            names: sorted
                .into_iter()
                .map(|(name, count, _)| (name, count))
                .collect(),
            vias,
        }
    }
}

/// How many classes that mix a module in lend their methods to a bare word
/// in it. Past this the list is every class's, and says it is incomplete.
const MIXERS_OFFERED: usize = 4;

#[expect(
    clippy::string_slice,
    reason = "offset_of answers a char boundary, and a run's start or end is one"
)]
pub(crate) fn completion(
    session: &mut Session,
    params: CompletionParams,
) -> anyhow::Result<Option<CompletionResponse>> {
    let uri = params.text_document_position.text_document.uri;
    let position = params.text_document_position.position;
    let Some(path) = super::convert::uri_to_path(uri.as_str()) else {
        return Ok(None);
    };
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let Some(text) = session.document(&path).map(|d| d.text.clone()) else {
        return Ok(None);
    };
    let offset = super::convert::offset_of(&text, position);
    // A template's markup is no Ruby: an attribute's quote opens no string.
    let code = crate::extract::ruby_source(&path.to_string_lossy(), text.as_bytes());
    let code = match std::str::from_utf8(&code) {
        Ok(code) if code.len() == text.len() => code,
        _ => &text,
    };
    let Some((start, prefix, context)) = context(code, offset) else {
        return Ok(Some(empty(false)));
    };
    let Some(located) = session.locate_query(&path) else {
        return Ok(Some(empty(false)));
    };

    if context == Context::Variable {
        return variables_at(session, &path, &text, start..offset, &located.root).map(Some);
    }
    let keywords = match context {
        Context::Bare => {
            let path = path.to_string_lossy();
            super::arguments::keywords(session, &located, &path, &text, start, offset)?
        }
        _ => Vec::new(),
    };
    let placeholder = match context {
        Context::Scope(_) => CONST_PLACEHOLDER,
        _ => PLACEHOLDER,
    };
    let patched = format!("{}{placeholder}{}", &text[..start], &text[offset..]);
    let facts = crate::extract::extract_file(&path.to_string_lossy(), patched.as_bytes());
    let line = text[..start].matches('\n').count() as u32 + 1;
    let col = (start - text[..start].rfind('\n').map_or(0, |n| n + 1)) as u32 + 1;
    let under = position::at_facts(&facts, line, col);

    // A partial index lists what it has read: the client asks again as the
    // word grows, and by then more may be in (DEC-320).
    let warming = session.warming(&located.root).is_some();
    let (tree, listed) = session.members(&located.root)?;
    // Not listed yet: what needs no listing — the locals, or the last tree's
    // listing — and the client asks again (DEC-323).
    let unlisted = Members::empty();
    let members = listed.map_or(&unlisted, |(members, _)| members);
    let mut list = Ranked::new(&prefix, &located.root);
    if prefix.ends_with(['!', '?']) {
        list.word = Some(super::convert::LineIndex::new(&text).range(start..offset));
    }
    let mut incomplete = warming || !listed.is_some_and(|(_, current)| current);
    for keyword in &keywords {
        add_keyword(&mut list, keyword);
        incomplete |= keyword.guess;
    }
    match (&context, under) {
        (Context::Member, Some(Under::Call(call))) => {
            match crate::resolve::receiver_type(tree, &facts, &call, &located.relative) {
                Some(receiver) => {
                    let private = call.recv == RecvShape::SelfRecv;
                    add_methods(
                        &mut list,
                        tree,
                        members,
                        &receiver.fqn,
                        receiver.singleton,
                        private,
                        1,
                    );
                    // One reading of several: the client must ask again.
                    incomplete |= receiver.ambiguous;
                }
                // A String, or nil where the match failed.
                None if code[..start].strip_suffix('.').is_some_and(match_group) => {
                    add_methods(&mut list, tree, members, "String", false, false, 1);
                }
                None => {
                    // Untyped: a few names that fit, said to be guesses, and
                    // never on an empty prefix — that would be the whole index.
                    if prefix.is_empty() {
                        return Ok(Some(empty(true)));
                    }
                    add_guesses(&mut list, members, &prefix);
                    return Ok(Some(list.finish(true)));
                }
            }
        }
        (Context::Scope(written), Some(Under::Constant(reference))) => {
            let scope = if written.is_empty() {
                Some(String::new())
            } else {
                tree.resolve(written, &reference.nesting).fqn
            };
            if let Some(scope) = scope {
                add_constants(&mut list, tree, members, &scope, 0);
            }
        }
        (Context::Bare, Some(Under::Call(call))) => {
            add_locals(&mut list, &facts, line);
            // An `on_load` block runs on the classes that run the hook
            // (DEC-214).
            if let Some(hooked) = crate::resolve::on_load_receiver(tree, &facts, &call) {
                let bases =
                    std::iter::once(&hooked.fqn).chain(hooked.rivals.iter().map(|(f, _)| f));
                for class in bases.clone().take(MIXERS_OFFERED) {
                    add_methods(&mut list, tree, members, class, hooked.singleton, true, 1);
                }
                incomplete |= bases.count() > MIXERS_OFFERED;
            } else if call.nesting.is_empty()
                && let Some(class) = tree.sidecar_class(&located.relative)
            {
                add_methods(&mut list, tree, members, &class, false, true, 1);
            } else if call.nesting.is_empty()
                && let Some(engine) = view_self(&located.relative)
            {
                // A template's `self` is its view context (DEC-521): what
                // the controllers expose, the app's helpers, ActionView.
                add_view_context(&mut list, tree, members, engine);
            } else if let Some(fqn) = tree.scope_fqn(&call.nesting) {
                let fqn = tree.variant_at(&fqn, &located.relative);
                // A callback's block is in the class body and runs on an
                // instance.
                let singleton =
                    crate::resolve::receiver_type(tree, &facts, &call, &located.relative)
                        .filter(|receiver| receiver.fqn == fqn)
                        .map_or(call.singleton, |receiver| receiver.singleton);
                add_methods(&mut list, tree, members, &fqn, singleton, true, 1);
                // In a module `self` is what mixes it in — an `included do`
                // block, an `on_load` hook's body, a module method — so the
                // mixers' methods are callable too, after the module's own
                // (DEC-127). A module half the index mixes in offers a few.
                if tree.kind_of(&fqn) == Some("module") {
                    let mixers = tree.mixers_of(&fqn);
                    for class in mixers.iter().take(MIXERS_OFFERED) {
                        add_methods(&mut list, tree, members, class, singleton, true, 2);
                    }
                    incomplete |= mixers.len() > MIXERS_OFFERED;
                }
            } else {
                // Top level: `self` is `main`, an Object.
                add_methods(&mut list, tree, members, "Object", false, true, 1);
            }
            if prefix.is_empty() || prefix.starts_with(|c: char| c.is_ascii_uppercase()) {
                // Innermost lexical scope first, then outward to the top.
                for depth in 0..=call.nesting.len() {
                    let scope = if depth == call.nesting.len() {
                        Some(String::new())
                    } else {
                        tree.scope_fqn(&call.nesting[depth..])
                    };
                    if let Some(scope) = scope {
                        add_constants(&mut list, tree, members, &scope, depth as u32);
                    }
                }
            }
        }
        _ => {}
    }
    Ok(Some(list.finish(incomplete)))
}

/// The variables that can be written over `word`, its sigil included.
#[expect(
    clippy::string_slice,
    reason = "the word starts at its ASCII sigil and ends at the cursor"
)]
fn variables_at(
    session: &mut Session,
    path: &std::path::Path,
    text: &str,
    word: std::ops::Range<usize>,
    root: &std::path::Path,
) -> anyhow::Result<CompletionResponse> {
    let prefix = &text[word.clone()];
    let sigil = &prefix[..prefix.len() - prefix.trim_start_matches('@').len()];
    let name = format!("{sigil}{PLACEHOLDER}");
    // The cursor may be inside a name already there.
    let rest = text[word.end..].trim_start_matches(crate::core::text::is_ident);
    let patched = format!("{}{name}{rest}", &text[..word.start]);
    let source = crate::extract::ruby_source(&path.to_string_lossy(), patched.as_bytes());
    let vars = crate::extract::vars::analyze(&source);
    let mut list = Ranked::new(prefix, root);
    if let Some(at) = vars.occurrences.iter().find(|o| o.name == name) {
        let found = super::variables::settable(session, path, &vars, at);
        // An editor's word stops at the `@`, so what to replace is said.
        let range = super::convert::LineIndex::new(text).range(word);
        for variable in found {
            let depth = u32::from(!variable.near);
            let kind = CompletionItemKind::VARIABLE;
            if let Some(item) = list.add(0, depth, &variable.name, kind, variable.place, None, None)
            {
                item.text_edit = Some(lsp_types::CompletionTextEdit::Edit(lsp_types::TextEdit {
                    range,
                    new_text: variable.name,
                }));
            }
        }
    }
    let warming = session.warming(root).is_some();
    Ok(list.finish(warming))
}

/// A keyword argument, written with its colon, ahead of everything else.
fn add_keyword(list: &mut Ranked, keyword: &super::arguments::Keyword) {
    let need = match keyword.required {
        true => "required keyword",
        false => "optional keyword",
    };
    let label = format!("{}:", keyword.name);
    let added = list.add(
        0,
        u32::from(!keyword.required),
        &label,
        CompletionItemKind::FIELD,
        format!("{need} of {}", keyword.of),
        None,
        None,
    );
    if let Some(item) = added {
        item.insert_text = Some(format!("{label} "));
    }
}

/// `completionItem/resolve`: the chosen item's signature as written and its
/// doc comment, read now for this one item — never for the whole list, which
/// would read a file per item on every keystroke.
pub(crate) fn resolve(
    session: &mut Session,
    mut item: CompletionItem,
) -> anyhow::Result<CompletionItem> {
    let Some(data) = item.data.clone() else {
        return Ok(item);
    };
    let Some(root) = data["root"].as_str().map(std::path::PathBuf::from) else {
        return Ok(item);
    };
    let tree = session.tree(&root)?;
    let found = if let Some(owner) = data["owner"].as_str() {
        let singleton = data["singleton"].as_bool().unwrap_or(false);
        tree.lookup(owner, singleton, &item.label).map(|method| {
            (
                method.site.clone(),
                method.owner.clone(),
                Some(method.singleton),
                method.declared_via(),
            )
        })
    } else if let Some(fqn) = data["fqn"].as_str() {
        tree.sites(fqn)
            .first()
            .map(|site| (site.clone(), fqn.to_string(), None, None))
    } else {
        None
    };
    let Some((site, qualified, singleton, declared_via)) = found else {
        return Ok(item);
    };
    let described = handlers::describe(
        session,
        &root,
        &site,
        &item.label,
        Some(&qualified),
        singleton,
    );
    let line = described.as_ref().map_or(site.line, |d| d.line);
    let location = handlers::declared_location(
        session,
        &root,
        &site.path,
        line,
        &item.label,
        declared_via.as_deref(),
    );
    let mut card = handlers::Card {
        location: Some(location),
        ..Default::default()
    };
    if let Some(described) = described {
        item.detail = Some(described.signature);
        card.doc = described.doc;
    }
    item.documentation = Some(lsp_types::Documentation::MarkupContent(
        lsp_types::MarkupContent {
            kind: lsp_types::MarkupKind::Markdown,
            value: card.markdown(),
        },
    ));
    Ok(item)
}

/// Read the context off the text before the cursor: where the word being
/// typed starts, the word so far, and what precedes it. `None` where nothing
/// should be offered — a comment, a string, a symbol.
#[expect(
    clippy::string_slice,
    reason = "offset_of answers a char boundary, and a run's start or end is one"
)]
fn context(text: &str, offset: usize) -> Option<(usize, String, Context)> {
    let before = &text[..offset];
    let line_start = before.rfind('\n').map_or(0, |n| n + 1);
    if in_comment_or_string(&before[line_start..]) {
        return None;
    }
    // `publish!` and `valid?` end in their mark; `!x` starts with no word.
    let marked = before
        .strip_suffix(['!', '?'])
        .filter(|word| word.ends_with(crate::core::text::is_ident));
    let word = trailing_run(marked.unwrap_or(before), crate::core::text::is_ident);
    let prefix = before[before.len() - word.len() - usize::from(marked.is_some())..].to_string();
    let start = offset - prefix.len();
    if prefix.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let lead = &before[..start];
    // A dot that ends a line goes on to the next: `x.title.` then `  up`.
    let joined = lead.trim_end();
    let lead = match joined.strip_suffix('.') {
        Some(rest)
            if joined.len() < lead.len()
                && !rest.ends_with('.')
                && !in_comment_or_string(&joined[joined.rfind('\n').map_or(0, |n| n + 1)..]) =>
        {
            joined
        }
        _ => lead,
    };
    let context = if let Some(rest) = lead.strip_suffix("::") {
        let path = trailing_run(rest, |c| crate::core::text::is_ident(c) || c == ':');
        Context::Scope(path.trim_start_matches("::").to_string())
    } else if let Some(receiver) = lead.strip_suffix('.') {
        // `1.` is a float being typed, and `..` a range; `u2.` is a variable,
        // and `$1.` a match's group.
        let number = trailing_run(receiver, crate::core::text::is_ident)
            .starts_with(|c: char| c.is_ascii_digit());
        if receiver.ends_with('.') || (number && !match_group(receiver)) {
            return None;
        }
        Context::Member
    } else if lead.ends_with('@') {
        let sigil = if lead.ends_with("@@") { 2 } else { 1 };
        let start = start - sigil;
        return Some((start, before[start..].to_string(), Context::Variable));
    } else if lead.ends_with(':') || lead.ends_with('$') {
        // A symbol, or a global variable — not ours to list.
        return None;
    } else {
        Context::Bare
    };
    Some((start, prefix, context))
}

/// Does `text` end in a match's numbered group: `$1`?
fn match_group(text: &str) -> bool {
    let digits = trailing_run(text, |c| c.is_ascii_digit());
    !digits.is_empty()
        && text
            .strip_suffix(digits)
            .is_some_and(|rest| rest.ends_with('$'))
}

/// Is the end of this line prefix inside a comment or a string literal? The
/// code in a string's `#{…}` is neither.
/// Deliberately simple — quotes and `#` outside them — because a wrong "no"
/// costs a missing list and a wrong "yes" costs one in a comment.
fn in_comment_or_string(line: &str) -> bool {
    let mut quote: Option<char> = None;
    // The strings whose `#{` is open, and the braces open inside it.
    let mut interpolated: Vec<(char, u32)> = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == '\\' {
                    chars.next();
                } else if c == q {
                    quote = None;
                } else if c == '#' && q != '\'' && chars.next_if_eq(&'{').is_some() {
                    interpolated.push((q, 0));
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' | '`' => quote = Some(c),
                '#' => return true,
                '{' => {
                    if let Some((_, braces)) = interpolated.last_mut() {
                        *braces += 1;
                    }
                }
                '}' => match interpolated.last_mut() {
                    Some((q, 0)) => {
                        quote = Some(*q);
                        interpolated.pop();
                    }
                    Some((_, braces)) => *braces -= 1,
                    None => {}
                },
                _ => {}
            },
        }
    }
    quote.is_some()
}

/// Items collected with their rank, filtered by the prefix as they arrive.
struct Ranked {
    prefix: String,
    /// The checkout the items come from, carried in each item's `data` so
    /// `completionItem/resolve` can find its definition again.
    root: String,
    seen: HashSet<String>,
    items: Vec<CompletionItem>,
    truncated: bool,
    /// The word each item replaces, when an editor's own word would stop
    /// short of it: at the `!` of `publish!`.
    word: Option<lsp_types::Range>,
}

impl Ranked {
    fn new(prefix: &str, root: &std::path::Path) -> Ranked {
        Ranked {
            prefix: prefix.to_string(),
            root: root.to_string_lossy().into_owned(),
            seen: HashSet::new(),
            items: Vec::new(),
            truncated: false,
            word: None,
        }
    }

    /// First come wins: an override shadows what it overrides, and a local
    /// shadows a method of the same name. `find` says where the definition
    /// is — `{"owner", "singleton"}` or `{"fqn"}` — for `resolve`.
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        tier: u32,
        depth: u32,
        name: &str,
        kind: CompletionItemKind,
        detail: String,
        from: Option<String>,
        find: Option<serde_json::Value>,
    ) -> Option<&mut CompletionItem> {
        if !matches(name, &self.prefix) || self.seen.contains(name) {
            return None;
        }
        if self.items.len() >= MAX_ITEMS {
            self.truncated = true;
            return None;
        }
        self.seen.insert(name.to_string());
        self.items.push(CompletionItem {
            label: name.to_string(),
            kind: Some(kind),
            detail: Some(detail),
            label_details: from.map(|description| CompletionItemLabelDetails {
                detail: None,
                description: Some(description),
            }),
            sort_text: Some(format!("{tier}{depth:04}{name}")),
            data: find.map(|mut find| {
                find["root"] = self.root.clone().into();
                find
            }),
            text_edit: self.word.map(|range| {
                lsp_types::CompletionTextEdit::Edit(lsp_types::TextEdit {
                    range,
                    new_text: name.to_string(),
                })
            }),
            ..Default::default()
        });
        self.items.last_mut()
    }

    fn finish(self, incomplete: bool) -> CompletionResponse {
        CompletionResponse::List(CompletionList {
            is_incomplete: incomplete || self.truncated,
            items: self.items,
        })
    }
}

fn empty(incomplete: bool) -> CompletionResponse {
    CompletionResponse::List(CompletionList {
        is_incomplete: incomplete,
        items: Vec::new(),
    })
}

/// The client filters fuzzily; this only has to keep what it could match.
/// The first character must agree (ignoring case), the rest must appear in
/// order — the same rule an editor's own filter starts from.
fn matches(name: &str, prefix: &str) -> bool {
    let mut wanted = prefix.chars().map(|c| c.to_ascii_lowercase());
    let Some(first) = wanted.next() else {
        return true;
    };
    let mut have = name.chars().map(|c| c.to_ascii_lowercase());
    if have.next() != Some(first) {
        return false;
    }
    let mut want = wanted.peekable();
    for c in have {
        if want.peek() == Some(&c) {
            want.next();
        }
    }
    want.peek().is_none()
}

/// A method name someone could type after a dot: not an operator, not a
/// setter (`name=` is written `name = …`).
fn typeable(name: &str) -> bool {
    let body = name.trim_end_matches(['?', '!']);
    !body.is_empty()
        && body.chars().all(crate::core::text::is_ident)
        && !body.starts_with(|c: char| c.is_ascii_digit())
}

/// Methods reachable on `fqn`, in lookup order: its own, then each ancestor's.
fn add_methods(
    list: &mut Ranked,
    tree: &Tree,
    members: &Members,
    fqn: &str,
    singleton: bool,
    private: bool,
    tier: u32,
) {
    // Whether an explicit receiver may call each name, by the first owner
    // in the chain that defines it or asserts its visibility, a public row
    // there winning (DEC-913).
    let mut callable: HashMap<String, bool> = HashMap::new();
    for (depth, (owner, owner_singleton)) in tree.lookup_chain(fqn, singleton).iter().enumerate() {
        // A Singleton's hook makes `new` and `allocate` private on the
        // class it extends.
        if crate::tree::is_singleton_hook(owner) {
            for name in ["new", "allocate"] {
                callable.entry(name.to_string()).or_insert(false);
            }
        }
        let key = (owner.clone(), *owner_singleton);
        let methods = members.methods.get(&key).map_or(&[][..], |m| &m[..]);
        let asserted = members.asserted.get(&key).map_or(&[][..], Vec::as_slice);
        let mut here: HashMap<&str, bool> = HashMap::new();
        let rows = methods.iter().map(|m| (members.name(m), !m.private));
        for (name, open) in rows.chain(asserted.iter().map(|(n, open)| (n.as_str(), *open))) {
            *here.entry(name).or_default() |= open;
        }
        for (name, open) in here {
            callable.entry(name.to_string()).or_insert(open);
        }
        // Real source before a Sorbet declaration of the same method, as a
        // lookup would prefer it.
        let mut methods: Vec<&Member> = methods.iter().collect();
        methods.sort_by_key(|m| m.rbi);
        for method in methods {
            let name = members.name(method);
            let open = callable.get(name).copied().unwrap_or(true);
            if !typeable(name) || (!private && !open) {
                continue;
            }
            let marker = if *owner_singleton { "." } else { "#" };
            let owner = crate::tree::public_name(owner);
            let detail = match members.via(method) {
                Some(via) => format!("{owner}{marker}{name} ({via})"),
                None => format!("{owner}{marker}{name}"),
            };
            list.add(
                tier,
                depth as u32,
                name,
                CompletionItemKind::METHOD,
                detail,
                Some(owner.to_string()),
                Some(serde_json::json!({"owner": owner, "singleton": owner_singleton})),
            );
        }
    }
}

/// The class a template's `self` is first, when the file is a view
/// template: `ActionView::Base`, or a RABL template's engine ahead of it.
fn view_self(relative: &str) -> Option<&'static str> {
    use crate::tree::views::ViewTemplate;
    Some(match ViewTemplate::of(relative)? {
        ViewTemplate::View => crate::tree::views::ACTION_VIEW,
        ViewTemplate::Rabl => crate::resolve::RABL_ENGINE,
    })
}

/// The names a view's `self` answers, in the order a call finds them.
fn add_view_context(list: &mut Ranked, tree: &Tree, members: &Members, engine: &str) {
    if engine != crate::tree::views::ACTION_VIEW {
        add_methods(list, tree, members, engine, false, true, 1);
    }
    let (exposed, helpers) = tree.view_context();
    for (name, owner) in exposed {
        if typeable(&name) {
            list.add(
                1,
                0,
                &name,
                CompletionItemKind::METHOD,
                format!("{owner}#{name} (helper_method)"),
                Some(owner.clone()),
                Some(serde_json::json!({"owner": owner, "singleton": false})),
            );
        }
    }
    for helper in helpers {
        add_methods(list, tree, members, &helper, false, true, 1);
    }
    add_methods(
        list,
        tree,
        members,
        crate::tree::views::ACTION_VIEW,
        false,
        true,
        1,
    );
}

/// Constants declared directly in `scope`, and in its ancestors — `Foo::X`
/// finds an `X` Foo inherits, as Ruby's lookup does.
fn add_constants(list: &mut Ranked, tree: &Tree, members: &Members, scope: &str, depth: u32) {
    let scopes: Vec<String> = if scope.is_empty() {
        vec![String::new()]
    } else {
        tree.ancestors(scope)
            .chain
            .iter()
            .map(String::from)
            .collect()
    };
    for (step, owner) in scopes.iter().enumerate() {
        let owner = crate::tree::public_name(owner);
        let Some(children) = members.children.get(owner) else {
            continue;
        };
        for (name, kind) in children {
            let item_kind = match kind.as_str() {
                "class" => CompletionItemKind::CLASS,
                "module" => CompletionItemKind::MODULE,
                _ => CompletionItemKind::CONSTANT,
            };
            let fqn = if owner.is_empty() {
                name.clone()
            } else {
                format!("{owner}::{name}")
            };
            let find = serde_json::json!({ "fqn": fqn });
            list.add(
                2,
                depth * 100 + step as u32,
                name,
                item_kind,
                fqn,
                None,
                Some(find),
            );
        }
    }
}

/// Locals rank after the keywords an argument list is waiting for.
const LOCALS: u32 = 2;

/// Locals assigned above the cursor, and the enclosing method's parameters.
fn add_locals(list: &mut Ranked, facts: &Facts, line: u32) {
    let enclosing = facts
        .defs
        .iter()
        .filter(|d| d.kind == crate::core::Kind::Method && d.pos.line <= line && line <= d.end_line)
        .min_by_key(|d| d.end_line - d.pos.line);
    let (from, to) = enclosing.map_or((1, line), |d| (d.pos.line, line));
    if let Some(def) = enclosing {
        for param in &def.params {
            if typeable(&param.name) {
                list.add(
                    0,
                    LOCALS,
                    &param.name,
                    CompletionItemKind::VARIABLE,
                    "parameter".into(),
                    None,
                    None,
                );
            }
        }
    }
    for assign in facts.assigns.iter().rev() {
        if assign.pos.line < from || assign.pos.line > to || !typeable(&assign.target) {
            continue;
        }
        if assign.target.starts_with(PLACEHOLDER) {
            continue;
        }
        list.add(
            0,
            LOCALS,
            &assign.target,
            CompletionItemKind::VARIABLE,
            "local".into(),
            None,
            None,
        );
    }
}

/// An untyped receiver: the names that fit, most-defined first, each saying
/// it is a guess.
fn add_guesses(list: &mut Ranked, members: &Members, prefix: &str) {
    let lower = prefix.to_ascii_lowercase();
    let mut fits: Vec<&(String, usize)> = members
        .names
        .iter()
        .filter(|(name, _)| typeable(name) && name.to_ascii_lowercase().starts_with(&lower))
        .collect();
    fits.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (rank, (name, count)) in fits.into_iter().take(MAX_GUESSES).enumerate() {
        list.add(
            3,
            rank as u32,
            name,
            CompletionItemKind::METHOD,
            format!("receiver type unknown — {count} definitions of this name"),
            Some("?".into()),
            None,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_end(text: &str) -> Option<(String, Context)> {
        context(text, text.len()).map(|(_, prefix, context)| (prefix, context))
    }

    #[test]
    fn reads_the_context_off_the_text_before_the_cursor() {
        assert_eq!(at_end("w.sa"), Some(("sa".into(), Context::Member)));
        assert_eq!(at_end("w&."), Some(("".into(), Context::Member)));
        assert_eq!(
            at_end("A::B::Wi"),
            Some(("Wi".into(), Context::Scope("A::B".into())))
        );
        assert_eq!(
            at_end("::Wi"),
            Some(("Wi".into(), Context::Scope("".into())))
        );
        assert_eq!(at_end("  sav"), Some(("sav".into(), Context::Bare)));
        assert_eq!(at_end("x = @wi"), Some(("@wi".into(), Context::Variable)));
        assert_eq!(at_end("@@"), Some(("@@".into(), Context::Variable)));
    }

    #[test]
    fn offers_nothing_in_a_comment_a_string_or_a_symbol() {
        assert_eq!(at_end("x = 1 # w."), None);
        assert_eq!(at_end("puts \"w."), None);
        assert_eq!(at_end("before_save :sa"), None);
        assert_eq!(at_end("$wid"), None);
        assert_eq!(at_end("x = 1."), None, "a float being typed");
        // The code a string interpolates is code.
        assert_eq!(at_end("\"a #{@wi"), Some(("@wi".into(), Context::Variable)));
        assert_eq!(at_end("\"#{x.map { |y| y }} w."), None);
        assert_eq!(
            at_end("\"#{x.map { \"}\" }.fi"),
            Some(("fi".into(), Context::Member))
        );
        assert_eq!(at_end("'#{w."), None);
        assert_eq!(at_end("\"#{w} # w."), None);
        // A `#` inside a string is not a comment.
        assert!(at_end("puts '#'; w.").is_some());
    }

    #[test]
    fn a_word_ends_in_its_mark_and_a_receiver_in_a_digit() {
        assert_eq!(
            at_end("@post.publish!"),
            Some(("publish!".into(), Context::Member))
        );
        assert_eq!(at_end("  valid?"), Some(("valid?".into(), Context::Bare)));
        assert_eq!(at_end("x = !"), Some(("".into(), Context::Bare)));
        assert_eq!(at_end("u2."), Some(("".into(), Context::Member)));
        assert_eq!(at_end("@user1.na"), Some(("na".into(), Context::Member)));
        assert_eq!(at_end("x = 1_000."), None);
        assert_eq!(at_end("x = 0x1f."), None);
        assert_eq!(at_end("$1.up"), Some(("up".into(), Context::Member)));
        assert_eq!(at_end("$~."), Some(("".into(), Context::Member)));
    }

    #[test]
    fn a_chain_goes_on_after_a_dot_that_ends_a_line() {
        assert_eq!(
            at_end("@post.title.\n      up"),
            Some(("up".into(), Context::Member))
        );
        assert_eq!(at_end("x = (1..\n  up"), Some(("up".into(), Context::Bare)));
        assert_eq!(
            at_end("# a sentence.\nup"),
            Some(("up".into(), Context::Bare))
        );
    }

    #[test]
    fn keeps_what_a_fuzzy_filter_could_match() {
        assert!(matches("find_by_name", "fbn"));
        assert!(matches("Widget", "wid"));
        assert!(!matches("save", "ave"), "the first character has to agree");
        assert!(matches("anything", ""));
    }

    #[test]
    fn operators_and_setters_are_not_offered_after_a_dot() {
        assert!(typeable("valid?"));
        assert!(typeable("save!"));
        assert!(!typeable("=="));
        assert!(!typeable("name="));
        assert!(!typeable("[]"));
    }
}
