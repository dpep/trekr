//! What `self` is for a call on it, and which classes that reaches
//! (DEC-903). The one owner of the question: `--def`, `--refs`, `--dead`
//! and `--dead`'s `const_get` all ask it.

use super::{Made, made_side};
use crate::core::{Call, Facts, RecvShape, RecvValue, ruby};
use crate::tree::Tree;

/// The mixin hook whose block a call is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Hook {
    Included,
    Prepended,
}

/// What `self` is where a call on it is written.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SelfIs {
    /// A class, as itself (`singleton`) or an instance of it.
    Class { fqn: String, singleton: bool },
    /// A module as itself: its body, a block there, and its own
    /// `def self.x` or `class << self`.
    Module { fqn: String },
    /// Whatever holds `module`: only the classes holding it on side `held`,
    /// when given, and as side `runs`, when given — else each on the side
    /// it holds it. An `included` block runs on an includer's class. And
    /// the module `itself`, when its own singleton holds the method the
    /// call is in (`extend self`, `module_function`). A hook's block runs
    /// only on the classes that mix the module in its way: `included` on
    /// an include, `prepended` on a prepend.
    Holders {
        module: String,
        held: Option<bool>,
        runs: Option<bool>,
        itself: bool,
        hook: Option<Hook>,
    },
    /// The top of a file: `main`, an Object.
    Main,
}

impl SelfIs {
    /// Each class `self` may be, and on which side: as written, not the
    /// subclasses a class's own `self` may also be.
    pub(crate) fn classes(&self, tree: &Tree) -> Vec<(String, bool)> {
        match self {
            SelfIs::Class { fqn, singleton } => vec![(fqn.clone(), *singleton)],
            SelfIs::Module { fqn } => vec![(fqn.clone(), true)],
            SelfIs::Holders {
                module,
                held,
                runs,
                itself,
                hook,
            } => tree
                .holders_of(module)
                .into_iter()
                .filter(|(_, side)| held.is_none_or(|held| held == *side))
                .filter(|(class, _)| {
                    hook.is_none_or(|hook| tree.mixes_in_by(class, module, hook == Hook::Prepended))
                })
                .map(|(class, side)| (class, runs.unwrap_or(side)))
                .chain(itself.then(|| (module.clone(), true)))
                .collect(),
            SelfIs::Main => vec![("Object".to_string(), false)],
        }
    }
}

/// The scope a call on `self` is read in, and its side: where it is
/// written, unless a block around it runs elsewhere (DEC-260, DEC-390).
pub(super) fn written(tree: &Tree, facts: &Facts, call: &Call) -> Option<(String, bool)> {
    read_in(tree, facts, call).map(|(fqn, singleton, _)| (fqn, singleton))
}

/// `written`, and whether a block around the call set its side.
fn read_in(tree: &Tree, facts: &Facts, call: &Call) -> Option<(String, bool, bool)> {
    if let Some(class) = evaluated_on(tree, facts, call, None) {
        return Some((class.to_string(), false, true));
    }
    Some(match made_side(tree, facts, call) {
        Some(Made::Side(side)) if call.singleton => (tree.scope_fqn(&call.nesting)?, side, true),
        Some(Made::IncludersInstance) => (tree.scope_fqn(&call.nesting[1..])?, false, true),
        _ => (tree.scope_fqn(&call.nesting)?, call.singleton, false),
    })
}

/// The class of the object a library evaluates the call on (DEC-956), when
/// the index holds it: without the library, `self` stays unknown.
pub(crate) fn evaluated_on(
    tree: &Tree,
    facts: &Facts,
    call: &Call,
    path: Option<&str>,
) -> Option<&'static str> {
    evaluated_class(tree, facts, call, path).filter(|class| tree.is_known(class))
}

/// The class of the object a library evaluates the call on: the nearest
/// block around it handed to a call that names one (`routes.draw`), or else
/// the file, at `path`, when a library reads it to evaluate on one — unless
/// a block nearer the call changes `self` first, by Ruby's rule or the
/// library's.
pub(crate) fn evaluated_class(
    tree: &Tree,
    facts: &Facts,
    call: &Call,
    path: Option<&str>,
) -> Option<&'static str> {
    let mut top = call;
    for owner in owners(facts, call) {
        let chain = written_chain(facts, owner);
        let named = chain
            .as_deref()
            .and_then(|on| ruby::evaluated_on(on, &owner.name));
        if named.is_some() {
            return named
                .filter(|_| !routes_elsewhere(tree, facts, owner, path.unwrap_or_default()));
        }
        if chain.is_some_and(|on| ruby::evaluated_elsewhere(&on, &owner.name)) {
            return None;
        }
        if super::block_self(owner) != ruby::BlockSelf::Unknown {
            return None;
        }
        top = owner;
    }
    path.filter(|_| top.nesting.is_empty() && top.block_owner.is_none())
        .and_then(ruby::file_evaluated_on)
}

/// Is the `routes` a block's `draw` is sent to something the index knows
/// as other than Rails': the type the ladder gives it, when it gives one,
/// and otherwise the `routes` it finds on `self` or a constant. Knowing
/// neither leaves it Rails'.
fn routes_elsewhere(tree: &Tree, facts: &Facts, draw: &Call, path: &str) -> bool {
    let Some(RecvValue::Call(at)) = draw.recv_value else {
        return false;
    };
    let Some(routes) = facts
        .calls
        .iter()
        .find(|c| c.pos == at && c.recv != RecvShape::Symbol && c.name == "routes")
    else {
        return false;
    };
    let is = |fqn: &str, class: &str| fqn == class || tree.inherits(fqn, class);
    if let Some(typed) = super::receiver_of(tree, facts, draw, path).filter(|r| !r.ambiguous) {
        return !is(&typed.fqn, ruby::ROUTE_SET);
    }
    let on = match routes.recv {
        RecvShape::Implicit => match self_is(tree, facts, routes) {
            Some(SelfIs::Class { fqn, singleton }) => Some((fqn, singleton)),
            Some(SelfIs::Module { fqn }) => Some((fqn, true)),
            _ => None,
        },
        RecvShape::Const => routes
            .recv_text
            .as_deref()
            .and_then(|name| tree.resolve(name, &routes.nesting).fqn)
            .and_then(|written| tree.namespace_named(&written))
            .map(|fqn| (fqn, true)),
        _ => None,
    };
    on.and_then(|(fqn, singleton)| tree.lookup(&fqn, singleton, "routes"))
        .is_some_and(|found| !is(&found.owner, ruby::ENGINE))
}

/// A call's receiver as written, when it is a chain of calls with no
/// arguments from a constant or `self`: `Rails.application.routes`.
fn written_chain(facts: &Facts, call: &Call) -> Option<String> {
    match (call.recv, &call.recv_value) {
        (RecvShape::Const, _) => call.recv_text.clone(),
        (RecvShape::Implicit, _) => Some(String::new()),
        (RecvShape::Other, Some(RecvValue::Call(at))) => {
            let sent = facts
                .calls
                .iter()
                .find(|c| c.pos == *at && c.recv != RecvShape::Symbol)
                .filter(|c| c.argc == Some(0) && !c.block)?;
            Some(match written_chain(facts, sent)? {
                on if on.is_empty() => sent.name.clone(),
                on => format!("{on}.{}", sent.name),
            })
        }
        _ => None,
    }
}

/// What `self` is for a call on it. `None` where the scope it is written
/// in is not one the index knows.
pub(crate) fn self_is(tree: &Tree, facts: &Facts, call: &Call) -> Option<SelfIs> {
    if call.nesting.is_empty() && call.block_owner.is_none() {
        return Some(SelfIs::Main);
    }
    let (fqn, singleton, made) = read_in(tree, facts, call)?;
    if tree.kind_of(&fqn) != Some("module") {
        return Some(SelfIs::Class { fqn, singleton });
    }
    // A `def self.x` in a concern's `included` block is filed as its
    // `ClassMethods`' method, which runs on whatever holds that.
    if let Some(module) = routed_def(tree, facts, call) {
        return Some(SelfIs::Holders {
            module,
            held: None,
            runs: None,
            itself: false,
            hook: None,
        });
    }
    let hook = (singleton && !made)
        .then(|| in_hook_block(facts, call))
        .flatten();
    if singleton && hook.is_none() && (in_own_singleton_def(facts, call) || !made) {
        return Some(SelfIs::Module { fqn });
    }
    // A method of the module runs on whatever holds it, on the side it is
    // held: an `extend`, or a `ClassMethods` a concern's include extends,
    // is the class itself. Its `included` block, and a block a macro there
    // makes a method of, run on an includer.
    let (held, runs) = match singleton || made {
        true => (Some(false), Some(singleton)),
        false => (None, None),
    };
    let itself = !singleton && !made && own_singleton_holds(tree, facts, call, &fqn);
    Some(SelfIs::Holders {
        module: fqn,
        held,
        runs,
        itself,
        hook,
    })
}

/// Is the call in a block that runs on an includer's class: one a concern's
/// `included` or `prepended` hands to the module (DEC-127), or one the
/// module's `included`/`prepended` hook hands to its parameter's
/// `class_eval`, `class_exec`, `instance_eval` or `instance_exec`?
fn in_hook_block(facts: &Facts, call: &Call) -> Option<Hook> {
    let hook = |name: &str| match name {
        "prepended" => Hook::Prepended,
        _ => Hook::Included,
    };
    let base = hook_parameter(facts, call);
    let mut current = call;
    // Each step goes to an enclosing block, which is earlier in the file.
    for _ in 0..facts.calls.len() {
        let at = current.block_owner?;
        let owner = facts
            .calls
            .iter()
            .find(|c| c.pos == at && c.recv != RecvShape::Symbol)?;
        if matches!(owner.recv, RecvShape::Implicit | RecvShape::SelfRecv)
            && owner.singleton
            && matches!(owner.name.as_str(), "included" | "prepended")
        {
            return Some(hook(&owner.name));
        }
        if owner.recv == RecvShape::Local
            && let Some((name, base)) = base
            && owner.recv_text.as_deref() == Some(base)
            && EVALUATORS.contains(&owner.name.as_str())
        {
            return Some(hook(name));
        }
        current = owner;
    }
    None
}

/// The parameter of the module's `def self.included(base)` or
/// `def self.prepended(base)` the call is written in, the includer, with
/// the hook's name.
fn hook_parameter<'f>(facts: &'f Facts, call: &Call) -> Option<(&'f str, &'f str)> {
    let def = enclosing_def(facts, call, &call.nesting, true)?;
    matches!(def.name.as_str(), "included" | "prepended")
        .then(|| def.params.first())
        .flatten()
        .map(|param| (def.name.as_str(), param.name.as_str()))
}

/// The innermost method on `side`, in scope `nesting`, the call is written in.
fn enclosing_def<'f>(
    facts: &'f Facts,
    call: &Call,
    nesting: &[String],
    singleton: bool,
) -> Option<&'f crate::core::Def> {
    facts
        .defs
        .iter()
        .filter(|def| {
            def.kind == crate::core::Kind::Method
                && def.singleton == singleton
                && def.nesting == nesting
                && (def.pos.line..=def.end_line).contains(&call.pos.line)
        })
        .max_by_key(|def| def.pos.line)
}

/// Is `self` at a call on it the module itself, which no includer
/// inherits: nothing below it overrides what its singleton runs.
/// Not in a block Ruby's own evaluators may run on another object.
pub(crate) fn module_itself(tree: &Tree, facts: &Facts, call: &Call) -> bool {
    matches!(self_is(tree, facts, call), Some(SelfIs::Module { .. }))
        && !in_evaluated_block(facts, call)
}

/// Ruby's ways to run a block with another `self`.
const EVALUATORS: [&str; 6] = [
    "class_eval",
    "class_exec",
    "module_eval",
    "module_exec",
    "instance_eval",
    "instance_exec",
];

/// Is the call in a block an evaluator runs on something other than `self`?
fn in_evaluated_block(facts: &Facts, call: &Call) -> bool {
    owners(facts, call).any(|owner| {
        !matches!(owner.recv, RecvShape::Implicit | RecvShape::SelfRecv)
            && EVALUATORS.contains(&owner.name.as_str())
    })
}

/// The calls whose blocks a call is written in, innermost first.
fn owners<'f>(facts: &'f Facts, call: &'f Call) -> impl Iterator<Item = &'f Call> {
    let mut current = call;
    // Each step goes to an enclosing block, which is earlier in the file.
    (0..facts.calls.len()).map_while(move |_| {
        let at = current.block_owner?;
        current = facts
            .calls
            .iter()
            .find(|c| c.pos == at && c.recv != RecvShape::Symbol)?;
        Some(current)
    })
}

/// The module a class-side call's method was filed in, when the method is
/// written in a concern's `included` block (`def self.x`, or one in
/// `class << self`): the extractor routes it to a module one scope in,
/// its `ClassMethods`, which no other call's scope can be. Not the method
/// a macro makes (`scope :x, -> {}`): its name follows the call that makes it.
fn routed_def(tree: &Tree, facts: &Facts, call: &Call) -> Option<String> {
    if !call.singleton {
        return None;
    }
    let def = facts
        .defs
        .iter()
        .filter(|def| {
            def.kind == crate::core::Kind::Method
                && !def.singleton
                && def.nesting.len() == call.nesting.len() + 1
                && def.nesting[1..] == call.nesting[..]
                && def.pos < call.pos
                && call.pos.line <= def.end_line
        })
        .max_by_key(|def| def.pos.line)?;
    tree.scope_fqn(&def.nesting)
}

/// Does the module's own singleton hold the instance method the call is
/// written in — by `extend self`, or `module_function`'s copy?
fn own_singleton_holds(tree: &Tree, facts: &Facts, call: &Call, module: &str) -> bool {
    let Some(def) = enclosing_def(facts, call, &call.nesting, false) else {
        return false;
    };
    tree.lookup(module, true, &def.name)
        .is_some_and(|found| found.owner == module && found.site.line == def.pos.line)
}

/// Is `owner` in a method of a module the module around it brings to each
/// class whose class side holds it — a concern's `ClassMethods`, held yet or
/// not, or one a hook's `base.extend` brings? A block that method makes a
/// method of then runs on an instance of the outer module's includers.
pub(super) fn brought_in(tree: &Tree, owner: &Call) -> bool {
    if owner.singleton || owner.nesting.len() < 2 {
        return false;
    }
    let (Some(module), Some(outer)) = (
        tree.scope_fqn(&owner.nesting),
        tree.scope_fqn(&owner.nesting[1..]),
    ) else {
        return false;
    };
    if tree.is_concern_class_methods(&module) {
        return true;
    }
    let extenders: Vec<String> = tree
        .holders_of(&module)
        .into_iter()
        .filter_map(|(class, singleton)| singleton.then_some(class))
        .collect();
    let includers = tree.includers_of(&outer);
    !extenders.is_empty() && extenders.iter().all(|class| includers.contains(class))
}

/// Is the call in a `def self.x` (or `class << self`) of its own scope,
/// where `self` is the scope? A concern's `included do` block is recorded on
/// the class side too, and runs on each includer (DEC-127).
pub(super) fn in_own_singleton_def(facts: &Facts, call: &Call) -> bool {
    call.singleton
        && facts.defs.iter().any(|def| {
            def.kind == crate::core::Kind::Method
                && def.singleton
                && def.nesting == call.nesting
                && (def.pos.line..=def.end_line).contains(&call.pos.line)
        })
}
