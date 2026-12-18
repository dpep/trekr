//! What a definition is asked of at a position, beneath both fronts:
//! `--def FILE:LINE:COL` and Go to Definition take their [`Subject`] from
//! [`subject`], in one order (DEC-036, DEC-524), and each answers it its own
//! way — the CLI from disk and its index, the editor from its buffers and
//! resident tree. The two read a position differently, and only there: a
//! column names a character, and an editor's caret is read onto one first
//! ([`super::position::caret_reads`]).

use super::position::{self, Under};
use super::require::Require;
use crate::core::{Facts, Named, Pos, TemplateRef};
use crate::extract::vars::{Occurrence, Vars};
use crate::tree::Tree;
use std::ops::Deref;
use std::path::Path;

/// How often a name a route has, called on a `self` nothing says has the route
/// helpers and defined nowhere in the source, is the route's: all 84 of them on
/// the gold sets, so at least this often (the 95% bound, `1 - 3/84`).
const NAMED_FOR_A_ROUTE: f64 = 0.96;

/// A call nothing written defines, answered by the route Rails generates its
/// method from: `post_path`, by the line that draws the route and the action a
/// request to it runs (DEC-902). `None` where no route has the name, or where
/// something the source does define may be what runs.
fn route_answer(
    tree: &Tree,
    files: &super::members::CheckoutFiles<'_>,
    facts: &Facts,
    call: &crate::core::Call,
    answer: &crate::resolve::MethodAnswer,
    relative: &str,
) -> Option<crate::resolve::MethodAnswer> {
    use super::routes::{self, Set};
    use crate::core::RecvShape;
    use crate::tree::Status;
    if answer.status != Status::Residue {
        return None;
    }
    routes::route_name(&call.name)?;
    let drawn = files.routes();
    let on_self = matches!(call.recv, RecvShape::Implicit | RecvShape::SelfRecv);
    let mut url_only = false;
    let (sets, sure) = if on_self {
        // `include Billing::Engine.routes.url_helpers`.
        let mut sets: Vec<Set> = given_url_helpers(facts)
            .map(|u| url_helpers_of(facts, u))
            .collect();
        let on_class = on_class_itself(tree, facts, call, relative);
        let given = !on_class && !sets.is_empty();
        let by_rails = !on_class && rails_gives_helpers(tree, answer, relative);
        let sure = given || by_rails;
        // What a class includes is all it has, unless Rails gave it the app's.
        if by_rails {
            match subclassed(tree, answer) {
                Some(class) => {
                    sets.extend(given_by_subclassing(tree, drawn, class));
                    url_only = !given && mails(tree, class) && !given_above(tree, files, class);
                }
                None => sets.push(Set::Here),
            }
        } else if !given {
            sets.push(Set::Here);
        }
        let rivals = match sure {
            true => answer
                .candidates
                .iter()
                .any(|c| may_define_for(tree, c, answer, relative)),
            false => !answer.candidates.is_empty(),
        };
        if rivals {
            return None;
        }
        (sets, sure)
    } else {
        // `main_app.post_path`, an engine's `billing.invoice_path`.
        let receiver = received(facts, call)?;
        let set = match receiver.name.as_str() {
            "main_app" => Set::App,
            "url_helpers" => url_helpers_of(facts, receiver),
            "helpers" | "view_context" | "h" if answer.candidates.is_empty() => Set::Here,
            name => Set::Engine(drawn.engine_mounted_as(name)?),
        };
        (vec![set], true)
    };
    let found = sets.iter().find_map(|set| {
        let routes = drawn.drawn_for(&call.name, *set, relative);
        (!routes.is_empty()).then_some(routes)
    });
    let Some((route, others)) = found.as_ref().and_then(|routes| routes.split_first()) else {
        let unmade = sure && answer.candidates.is_empty() && drawn.files > 0;
        let said = "no route trekr read makes a helper by this name";
        let unread = sets.iter().find_map(|set| drawn.unread_for(*set, relative));
        let reason = match unread {
            Some(super::routes::Unread {
                at: (path, line),
                why,
                ..
            }) => format!("{said}, and some were not read ({why}, first at {path}:{line})"),
            None => said.to_string(),
        };
        return unmade.then(|| crate::resolve::MethodAnswer {
            reason: Some(reason),
            ..answer.clone()
        });
    };
    // Rails gives a mailer `RoutesHelpers.with(routes, false)`: no `_path`.
    if url_only && call.name.ends_with("_path") {
        let reason = format!(
            "a mailer has only the `_url` helpers of its routes, not `_path`: the route is \
             drawn at {}:{}",
            route.path, route.pos.line
        );
        return Some(crate::resolve::MethodAnswer {
            reason: Some(reason),
            ..answer.clone()
        });
    }
    let site_of = |route: &routes::Helper| crate::tree::Site {
        path: tree.site_path(&route.path),
        line: route.pos.line,
        col: route.pos.col,
        kind: "route".to_string(),
    };
    let drawn_at = crate::resolve::MethodSite::bare(site_of(route));
    let action = route.action(tree);
    let runs = action
        .as_ref()
        .map(|action| format!("A request to it runs `{}#{}`", action.owner, action.name));
    let guess = (!sure).then(|| "Nothing here says `self` has the route helpers".to_string());
    let branches = (!others.is_empty()).then(|| {
        let lines: Vec<String> = others
            .iter()
            .map(|o| format!("{}:{}", o.path, o.pos.line))
            .collect();
        let draw = if lines.len() == 1 { "draws" } else { "draw" };
        format!(
            "{} also {draw} this name: Rails keeps one, by a condition trekr does not evaluate",
            lines.join(", ")
        )
    });
    let sure = sure && branches.is_none();
    // Each other route, as `definition` gives this one: its line, then its action.
    let candidates = others.iter().flat_map(|other| {
        let action = other.action(tree);
        let drawn = crate::resolve::Candidate {
            owner: other.defined_on(),
            singleton: false,
            why: "another route draws this name, by a condition trekr does not evaluate",
            kind: crate::tree::Kind::Declaration,
            site: site_of(other),
        };
        let runs = action.map(|action| crate::resolve::Candidate {
            owner: action.owner.clone(),
            singleton: action.singleton,
            why: "a request to that route runs it",
            kind: action.kind(),
            site: action.site,
        });
        std::iter::once(drawn).chain(runs)
    });
    let candidates = candidates.collect();
    let reasons: Vec<String> = runs.into_iter().chain(guess).chain(branches).collect();
    let action = action.as_ref().map(crate::resolve::MethodSite::of);
    Some(crate::resolve::MethodAnswer {
        status: if sure {
            Status::Resolved
        } else {
            Status::Ambiguous
        },
        confidence: match (sure, others.len()) {
            (true, _) => 1.0,
            (false, 0) => NAMED_FOR_A_ROUTE,
            (false, n) => (100.0 / (n + 1) as f64).round() / 100.0,
        },
        resolved_via: Some("route".to_string()),
        kind: Some(crate::tree::Kind::Declaration),
        defined_via: Some(route.via.clone()),
        sites: std::iter::once(drawn_at).chain(action).collect(),
        agreement: None,
        candidates,
        unresolved_ancestors: Vec::new(),
        reason: (!reasons.is_empty()).then(|| reasons.join(". ")),
        ..answer.clone()
    })
}

/// The class at a call that Rails gives route helpers to as it is subclassed:
/// a controller's or a mailer's.
fn subclassed<'a>(tree: &Tree, answer: &'a crate::resolve::MethodAnswer) -> Option<&'a str> {
    const HOOKED: [&str; 3] = [
        "ActionController::Base",
        "ActionController::API",
        "ActionMailer::Base",
    ];
    let class = answer.receiver_type.as_deref()?;
    let ancestry = tree.ancestors(class);
    let hooked = |name: &str| HOOKED.contains(&name.trim_start_matches("::"));
    let is_one = ancestry.chain.iter().any(|a| hooked(a.as_str()))
        || ancestry.unresolved.iter().any(|a| hooked(a));
    (is_one && tree.kind_of(class) == Some("class")).then_some(class)
}

/// Does a class above `class`, or a module it mixes in, include
/// `url_helpers` (`ApplicationMailer`, a concern), giving it `_path` too?
fn given_above(tree: &Tree, files: &super::members::CheckoutFiles<'_>, class: &str) -> bool {
    use crate::resolve::members::Files;
    let chain = tree.ancestors(class);
    files.calling("url_helpers").iter().any(|path| {
        files.facts(path).is_some_and(|facts| {
            given_url_helpers(&facts).any(|given| {
                tree.scope_fqn(&given.nesting)
                    .is_some_and(|scope| chain.chain.iter().any(|a| *a == scope))
            })
        })
    })
}

/// Is `class` a mailer, which Rails gives its routes' `_url` helpers only?
fn mails(tree: &Tree, class: &str) -> bool {
    let ancestry = tree.ancestors(class);
    let mailer = |name: &str| name.trim_start_matches("::") == "ActionMailer::Base";
    ancestry.chain.iter().any(|a| mailer(a)) || ancestry.unresolved.iter().any(|a| mailer(a))
}

/// The route sets an instance of `class` has: those each class from it up
/// was given as it was subclassed, nearest first — the engine's for one in a
/// namespace an engine isolates, else the app's (`RoutesHelpers.with`).
fn given_by_subclassing<'r>(
    tree: &Tree,
    routes: &'r super::routes::Routes,
    class: &str,
) -> Vec<super::routes::Set<'r>> {
    use super::routes::Set;
    let mut sets = Vec::new();
    for class in tree.superclass_chain(class) {
        // Where the hook is defined, not a class it was handed.
        if ["ActionController::", "ActionMailer::"]
            .iter()
            .any(|framework| class.starts_with(framework))
        {
            break;
        }
        let set = routes.isolating(&class).map_or(Set::App, Set::Engine);
        if !sets.contains(&set) {
            sets.push(set);
        }
    }
    sets
}

/// The call a call is sent to what it returns: `url_helpers`, in
/// `url_helpers.post_path`.
fn received<'f>(facts: &'f Facts, call: &crate::core::Call) -> Option<&'f crate::core::Call> {
    match &call.recv_value {
        Some(crate::core::RecvValue::Call(at)) => facts.calls.iter().find(|c| c.pos == *at),
        _ => None,
    }
}

/// Whose route set `url_helpers` is: `Billing::Engine.routes.url_helpers` is
/// that engine's, and any other's the app's.
fn url_helpers_of<'f>(
    facts: &'f Facts,
    url_helpers: &'f crate::core::Call,
) -> super::routes::Set<'f> {
    use super::routes::{EngineRef, Set, engine_ref};
    let Some(routes) = received(facts, url_helpers) else {
        return Set::Here;
    };
    match routes.recv_text.as_deref().and_then(engine_ref) {
        // Its own, inside the engine.
        Some(EngineRef::Enclosing) => Set::Enclosing,
        Some(EngineRef::Named(engine)) => Set::Engine(engine),
        None => Set::App,
    }
}

/// The `url_helpers` a file includes in a class or module body: not one a
/// local holds, nor one a method includes when it runs.
fn given_url_helpers(facts: &Facts) -> impl Iterator<Item = &crate::core::Call> {
    use crate::core::RecvShape;
    let in_method = |line: u32| {
        facts.defs.iter().any(|def| {
            def.kind == crate::core::Kind::Method && (def.pos.line..=def.end_line).contains(&line)
        })
    };
    let included = move |given: &crate::core::Call| {
        facts.calls.iter().any(|mixin| {
            matches!(mixin.name.as_str(), "include" | "prepend")
                && matches!(mixin.recv, RecvShape::Implicit | RecvShape::SelfRecv)
                && mixin.pos.line == given.pos.line
                && mixin.nesting == given.nesting
        }) && !in_method(given.pos.line)
    };
    facts
        .calls
        .iter()
        .filter(move |c| c.name == "url_helpers" && included(c))
}

/// May the candidate be what runs on a `self` that has the route helpers? One
/// on a class that is the receiver's, or mixes it in; or, where the call is in
/// a module or a template, one of the helpers and controllers Rails puts
/// together with it.
fn may_define_for(
    tree: &Tree,
    candidate: &crate::resolve::Candidate,
    answer: &crate::resolve::MethodAnswer,
    relative: &str,
) -> bool {
    let is_one = answer.receiver_type.as_deref().is_some_and(|of| {
        let ancestry = tree.ancestors(&candidate.owner);
        ancestry.chain.iter().any(|a| a.as_str() == of)
    });
    let mixed = answer.receiver_kind.as_deref() == Some("module")
        || crate::tree::views::ViewTemplate::of(relative).is_some();
    let dirs: Vec<&str> = candidate.site.path.split('/').collect();
    let beside = dirs
        .windows(2)
        .any(|pair| matches!(pair, ["app", "helpers" | "controllers"]));
    is_one || (mixed && beside)
}

/// Is `self` at `call` the class and not an instance? Where no class says, as
/// it is written. A block handed to a macro no rule reads (`test "x" do`) is
/// taken for an instance's, as most that a class's body writes are.
fn on_class_itself(tree: &Tree, facts: &Facts, call: &crate::core::Call, relative: &str) -> bool {
    crate::resolve::receiver_type(tree, facts, call, relative)
        .map_or(call.singleton, |of| of.singleton)
        && !crate::resolve::self_unsettled(tree, facts, call, relative)
}

/// Does Rails give the instance `self` is the route helpers? It does to
/// controllers, views and their helpers, mailers, and the tests that make
/// requests; any other class includes `url_helpers`.
fn rails_gives_helpers(tree: &Tree, answer: &crate::resolve::MethodAnswer, relative: &str) -> bool {
    if crate::tree::views::ViewTemplate::of(relative).is_some() {
        return true;
    }
    const APP: [&str; 4] = ["controllers", "helpers", "mailers", "views"];
    const TESTS: [&str; 8] = [
        "controllers",
        "features",
        "helpers",
        "integration",
        "mailers",
        "requests",
        "system",
        "views",
    ];
    let dirs: Vec<&str> = relative.split('/').collect();
    let within = dirs.windows(2).any(|pair| match pair[0] {
        "app" => APP.contains(&pair[1]),
        "spec" | "test" => TESTS.contains(&pair[1]),
        _ => false,
    });
    let gives = |name: &str| {
        matches!(
            name.trim_start_matches("::"),
            "ActionController::Metal"
                | "ActionController::API"
                | "ActionController::Base"
                | "ActionMailer::Base"
                | "ActionView::Base"
                | "ActionDispatch::IntegrationTest"
        )
    };
    let inherits = answer.receiver_type.as_deref().is_some_and(|class| {
        let ancestry = tree.ancestors(class);
        ancestry.chain.iter().any(|a| gives(a.as_str()))
            || ancestry.unresolved.iter().any(|a| gives(a))
    });
    within || inherits
}

/// The method the call `call` in the file at `relative` runs (DEC-856): by
/// the receiver ladder, and in a shared group's body by what its includers
/// define (DEC-490), which only `files` can read.
pub(crate) fn method_answer(
    tree: &Tree,
    files: &super::members::CheckoutFiles<'_>,
    facts: &Facts,
    call: &crate::core::Call,
    relative: &str,
) -> crate::resolve::MethodAnswer {
    let answer = crate::resolve::method_at(tree, facts, call, relative);
    let included = crate::resolve::members::includers_may_answer(call, &answer);
    let answer = route_answer(tree, files, facts, call, &answer, relative).unwrap_or(answer);
    included
        .then(|| super::members::includer_answer(tree, files, relative, call, &answer))
        .flatten()
        .unwrap_or(answer)
}

/// The files a `render` or `extends` names, checkout-relative, and the class
/// its object was given (DEC-524).
pub(crate) struct Reached {
    pub(crate) files: Vec<String>,
    pub(crate) class: Option<String>,
}

/// What a definition is asked of.
pub(crate) enum Subject {
    /// A `require` string: the file it loads (DEC-053).
    Require(Require),
    /// A template a `render` or `extends` names. Its files are empty only
    /// where no variable is written there to answer instead.
    Template(Reached),
    /// A variable. `unreached` is the template a `render` written as it
    /// names, which reaches no file: said beside the variable's answer when
    /// that finds no value either.
    Variable {
        occurrence: Occurrence,
        unreached: Option<Reached>,
    },
    /// A definition, constant or call written there.
    Fact(Under),
    /// `super` with no fact behind it: its method's owner is not one the
    /// source names.
    Super,
    /// A symbol no rule reads as a method's name: a key or a value (DEC-343).
    Symbol(String),
    /// No name written there. The CLI snaps to the nearest on the line; an
    /// editor never does (DEC-036).
    Nothing,
}

/// What the character at `at` asks a definition of. A `require` string
/// comes first, wherever in it the character is, then a template, then a
/// variable, then a fact: `render @widgets` opens the partial, and a
/// variable is not a call. `requires` are the file's
/// ([`super::require::requires_in`]); `reach` finds a template's files,
/// `None` where the file is in no checkout to look in.
pub(crate) fn subject(
    facts: &Facts,
    source: &[u8],
    vars: &Vars,
    requires: &[Require],
    at: Pos,
    reach: impl FnOnce(&TemplateRef) -> anyhow::Result<Option<Reached>>,
) -> anyhow::Result<Subject> {
    let Pos { line, col } = at;
    if let Some(offset) = position::offset_of(source, line, col)
        && let Some(require) = requires.iter().find(|r| r.span.contains(&offset))
    {
        return Ok(Subject::Require(require.clone()));
    }
    let variable = || position::variable_at(facts, source, vars, line, col).cloned();
    if let Some(template) = position::template_at(facts, line, col)
        && let Some(reached) = reach(template)?
    {
        // One that reaches no file leaves the variable it is written as to
        // answer: `render item`, its class unknown.
        match (reached.files.is_empty(), variable()) {
            (true, Some(occurrence)) => {
                return Ok(Subject::Variable {
                    occurrence,
                    unreached: Some(reached),
                });
            }
            // `render :index` with no such template, in what is no controller.
            (true, None) if position::at_facts(facts, line, col).is_some() => {}
            _ => return Ok(Subject::Template(reached)),
        }
    }
    if let Some(occurrence) = variable() {
        return Ok(Subject::Variable {
            occurrence,
            unreached: None,
        });
    }
    if let Some(under) = position::at_facts(facts, line, col) {
        return Ok(Subject::Fact(under));
    }
    if position::word_at(source, line, col).as_deref() == Some("super") {
        return Ok(Subject::Super);
    }
    let Some((name, named)) = symbol_at(source, line, col) else {
        return Ok(Subject::Nothing);
    };
    // The whole written symbol answers as its name does: on the `:` of
    // `send(:go)` or `before_save :go`, the call it sends.
    Ok(position::at_facts(facts, named.line, named.col)
        .map_or(Subject::Symbol(name), Subject::Fact))
}

/// The symbol literal written over a character, its leading `:` included,
/// and where its name starts.
fn symbol_at(source: &[u8], line: u32, col: u32) -> Option<(String, Pos)> {
    crate::extract::symbol_literals(source)
        .into_iter()
        .find(|(_, pos, len)| {
            pos.line == line && opened_at(source, *pos) <= col && col < pos.col + *len as u32
        })
        .map(|(name, pos, _)| (name, pos))
}

/// The column a symbol whose name starts at `name` opens at: its leading
/// `:` (or `:"`), where it has one. A key's colon trails (`name:`), so
/// the character before the name is not the symbol's.
fn opened_at(source: &[u8], name: Pos) -> u32 {
    let Some(start) = position::offset_of(source, name.line, name.col) else {
        return name.col;
    };
    let before = &source[..start];
    let unquoted = before
        .strip_suffix(b"\"")
        .or_else(|| before.strip_suffix(b"'"))
        .unwrap_or(before);
    match unquoted.strip_suffix(b":") {
        Some(opened) => name.col - (start - opened.len()) as u32,
        None => name.col,
    }
}

/// The files a template reaches from the file at `relative` in the checkout
/// at `root`. Only an object's partial needs the tree, to name its class.
pub(crate) fn reach<T: Deref<Target = Tree>>(
    template: &TemplateRef,
    facts: &Facts,
    root: &Path,
    relative: &str,
    tree: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<Reached> {
    let class = match &template.names {
        Named::Object { value, .. } => {
            let tree = tree()?;
            crate::resolve::views::value_class(&tree, facts, value, template.pos, relative)
        }
        _ => None,
    };
    let files =
        crate::tree::views::template_files(root, relative, &template.names, class.as_deref());
    Ok(Reached { files, class })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = concat!(
        "class Widget < Base\n",          // 1
        "  def go(list, fields:)\n",      // 2
        "    a = list[0]\n",              // 3
        "    -a + b\n",                   // 4
        "    call(fields:, on: :save)\n", // 5
        "    render \"nope\"\n",          // 6
        "    render @widgets\n",          // 7
        "    render a\n",                 // 8
        "    Other::Thing.new\n",         // 9
        "  end\n",                        // 10
        "end\n",                          // 11
        "super\n",                        // 12
        "x(:\"quoted\")\n",               // 13
        "class Cb\n",                     // 14
        "  before_save :go\n",            // 15
        "  def run = send(:'go')\n",      // 16
        "end\n",                          // 17
        "y = :\"quoted\"\n",              // 18
        "require_relative \"lib/x\"\n",   // 19
    );

    /// A subject as a line of text, to compare and to read in a failure.
    fn said(subject: &Subject) -> String {
        match subject {
            Subject::Require(require) => format!("require {}", require.path),
            Subject::Template(reached) => format!("template {:?}", reached.files),
            Subject::Variable {
                occurrence,
                unreached,
            } => match unreached {
                Some(_) => format!("variable {} (no template)", occurrence.name),
                None => format!("variable {}", occurrence.name),
            },
            Subject::Fact(Under::Definition(def)) => format!("definition {}", def.name),
            Subject::Fact(Under::Constant(reference)) => format!("constant {}", reference.name),
            Subject::Fact(Under::Call(call)) => format!("call {}", call.name),
            Subject::Super => "super".to_string(),
            Subject::Symbol(name) => format!("symbol {name}"),
            Subject::Nothing => "nothing".to_string(),
        }
    }

    /// Both readings of every position in [`SOURCE`]: a column on the
    /// character, and an editor's caret just before it.
    struct Readings {
        facts: Facts,
        vars: Vars,
        requires: Vec<Require>,
    }

    impl Readings {
        fn new() -> Readings {
            let source = SOURCE.as_bytes();
            let facts = crate::extract::extract(source);
            let vars = crate::extract::vars::of_file(source, &facts.strings);
            let requires = crate::query::require::requires_in(source);
            Readings {
                facts,
                vars,
                requires,
            }
        }

        fn at(&self, at: Pos) -> String {
            // `@widgets` reaches its partial; the rest reach none.
            let reach = |template: &TemplateRef| {
                let files = match template.pos.line {
                    7 => vec!["app/views/widgets/_widget.html.erb".to_string()],
                    _ => Vec::new(),
                };
                Ok(Some(Reached { files, class: None }))
            };
            let subject = subject(
                &self.facts,
                SOURCE.as_bytes(),
                &self.vars,
                &self.requires,
                at,
                reach,
            );
            said(&subject.expect("no tree is asked"))
        }

        fn column(&self, line: u32, col: u32) -> String {
            self.at(Pos { line, col })
        }

        fn caret(&self, line: u32, col: u32) -> String {
            let read = position::caret_reads(SOURCE.as_bytes(), &self.vars, Pos { line, col });
            self.at(read)
        }
    }

    #[test]
    fn each_position_asks_one_subject_in_one_order() {
        let readings = Readings::new();
        // (line, col, a column on that character, the caret just before it)
        let cases = [
            (1, 7, "definition Widget", "definition Widget"),
            (1, 16, "constant Base", "constant Base"),
            (2, 7, "definition go", "definition go"),
            (3, 4, "nothing", "nothing"),
            (3, 5, "variable a", "variable a"),
            (3, 9, "variable list", "variable list"),
            // A column names `[`; a caret there sits just past `list`.
            (3, 13, "call []", "variable list"),
            (4, 5, "call -@", "call -@"),
            (4, 6, "variable a", "variable a"),
            (4, 7, "variable a", "variable a"),
            (4, 8, "call +", "call +"),
            (4, 10, "call b", "call b"),
            // Shorthand `fields:` reads the local, not a symbol.
            (5, 10, "variable fields", "variable fields"),
            (5, 24, "symbol save", "symbol save"),
            // A symbol's leading `:` is the symbol; the character before a
            // key, whose colon trails, is not.
            (5, 23, "symbol save", "symbol save"),
            (5, 9, "nothing", "nothing"),
            (5, 18, "nothing", "nothing"),
            (6, 13, "template []", "template []"),
            (
                7,
                12,
                "template [\"app/views/widgets/_widget.html.erb\"]",
                "template [\"app/views/widgets/_widget.html.erb\"]",
            ),
            // Just past `@widgets`: the line's end, where a caret reads the
            // argument and a column the variable it only touches.
            (
                7,
                20,
                "variable @widgets",
                "template [\"app/views/widgets/_widget.html.erb\"]",
            ),
            (
                8,
                12,
                "variable a (no template)",
                "variable a (no template)",
            ),
            (9, 5, "constant Other", "constant Other"),
            (9, 12, "constant Other::Thing", "constant Other::Thing"),
            (9, 18, "call new", "call new"),
            (12, 1, "super", "super"),
            // A symbol sent as a method's name is that call, its opening
            // included.
            (13, 3, "call quoted", "call quoted"),
            (13, 4, "call quoted", "call quoted"),
            (13, 5, "call quoted", "call quoted"),
            (15, 15, "call go", "call go"),
            (15, 16, "call go", "call go"),
            (16, 18, "call go", "call go"),
            (16, 19, "call go", "call go"),
            (16, 20, "call go", "call go"),
            (18, 5, "symbol quoted", "symbol quoted"),
            (18, 6, "symbol quoted", "symbol quoted"),
            // A require string is its file, quotes included; the call is the
            // call.
            (19, 1, "call require_relative", "call require_relative"),
            (19, 18, "require lib/x", "require lib/x"),
            (19, 22, "require lib/x", "require lib/x"),
            (19, 24, "require lib/x", "require lib/x"),
        ];
        for (line, col, column, caret) in cases {
            assert_eq!(readings.column(line, col), column, "column {line}:{col}");
            assert_eq!(
                readings.caret(line, col),
                caret,
                "caret before {line}:{col}"
            );
        }
    }

    /// Wherever the caret is, the editor answers what a column on one of
    /// the two characters beside it answers: the one to its right, unless
    /// a variable ends at the caret.
    #[test]
    fn a_caret_answers_what_a_column_beside_it_answers() {
        let readings = Readings::new();
        for (index, text) in SOURCE.lines().enumerate() {
            let line = index as u32 + 1;
            for col in 1..=text.len() as u32 + 1 {
                let caret = readings.caret(line, col);
                let right = readings.column(line, col);
                let left = (col > 1).then(|| readings.column(line, col - 1));
                assert!(
                    caret == right || Some(&caret) == left.as_ref(),
                    "caret before {line}:{col} answered `{caret}`, a column `{right}` or `{left:?}`"
                );
            }
        }
    }
}
