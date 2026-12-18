//! What `self` is for a call on it, and which classes that reaches
//! (DEC-903). The one owner of the question: `--def`, `--refs`, `--dead`
//! and `--dead`'s `const_get` all ask it.

use super::{Made, made_side};
use crate::core::{Call, Facts};
use crate::tree::Tree;

/// What `self` is where a call on it is written.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SelfIs {
    /// A class, as itself (`singleton`) or an instance of it.
    Class { fqn: String, singleton: bool },
    /// A module as itself: in its own `def self.x` or `class << self`.
    Module { fqn: String },
    /// Whatever holds `module`: only the classes holding it on side `held`,
    /// when given, and as side `runs`, when given — else each on the side
    /// it holds it. An `included` block runs on an includer's class.
    Holders {
        module: String,
        held: Option<bool>,
        runs: Option<bool>,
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
            SelfIs::Holders { module, held, runs } => tree
                .holders_of(module)
                .into_iter()
                .filter(|(_, side)| held.is_none_or(|held| held == *side))
                .map(|(class, side)| (class, runs.unwrap_or(side)))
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
    Some(match made_side(tree, facts, call) {
        Some(Made::Side(side)) if call.singleton => (tree.scope_fqn(&call.nesting)?, side, true),
        Some(Made::IncludersInstance) => (tree.scope_fqn(&call.nesting[1..])?, false, true),
        _ => (tree.scope_fqn(&call.nesting)?, call.singleton, false),
    })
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
    if singleton && in_own_singleton_def(facts, call) {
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
    Some(SelfIs::Holders {
        module: fqn,
        held,
        runs,
    })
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
