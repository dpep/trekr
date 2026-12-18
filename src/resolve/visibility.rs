//! Whether Ruby refuses a call for the visibility of the method it finds
//! (DEC-913): a private method answers only an implicit receiver or
//! `self.`, a protected one an explicit receiver only where `self` is a
//! kind of the method's owner.

use super::self_is;
use crate::core::{Call, Facts, RecvShape, RecvValue, Visibility};
use crate::tree::Tree;

/// Why Ruby refuses a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    Private,
    Protected,
}

impl Refusal {
    /// The reason a reference is ruled out, in words.
    pub(crate) fn why(self) -> &'static str {
        match self {
            Refusal::Private => {
                "Ruby refuses the call: the method is private, and the receiver is written"
            }
            Refusal::Protected => {
                "Ruby refuses the call: the method is protected, and `self` here is no kind of its owner"
            }
        }
    }
}

/// Is the receiver one Ruby checks visibility against: written, and not
/// `self`? A `send` is no call of the name, so its symbol is not either.
pub(crate) fn explicit(call: &Call) -> bool {
    matches!(
        call.recv,
        RecvShape::Const | RecvShape::Local | RecvShape::Ivar | RecvShape::Other
    ) && !matches!(call.recv_value, Some(RecvValue::Held { .. }))
}

/// Why Ruby refuses `call` on a receiver of type `fqn` (on its class side
/// when `singleton`), if it does: by the visibility of the entry its lookup
/// finds there.
pub(crate) fn refusal(
    tree: &Tree,
    facts: &Facts,
    call: &Call,
    fqn: &str,
    singleton: bool,
) -> Option<Refusal> {
    if !explicit(call) {
        return None;
    }
    let (visibility, owner) = tree.visibility_at(fqn, singleton, &call.name)?;
    refused(tree, facts, call, visibility, &owner)
}

/// `refusal`, given the visibility found and the owner holding it.
pub(crate) fn refused(
    tree: &Tree,
    facts: &Facts,
    call: &Call,
    visibility: Visibility,
    owner: &str,
) -> Option<Refusal> {
    match visibility {
        Visibility::Public => None,
        Visibility::Private => Some(Refusal::Private),
        Visibility::Protected => {
            (!may_be_kind_of(tree, facts, call, owner)).then_some(Refusal::Protected)
        }
    }
}

/// May `self`, where `call` is written, be a kind of `owner`? Where the
/// index cannot say what `self` is, it may.
fn may_be_kind_of(tree: &Tree, facts: &Facts, call: &Call, owner: &str) -> bool {
    // A block in a class body runs with whatever `self` the method it is
    // handed to picks: a callback's record, say (DEC-918).
    if call.block_owner.is_some() && call.singleton && !self_is::in_own_singleton_def(facts, call) {
        return true;
    }
    let Some(is) = self_is::self_is(tree, facts, call) else {
        return true;
    };
    let classes = is.classes(tree);
    classes.is_empty()
        || classes.iter().any(|(class, singleton)| match singleton {
            // A class object is a kind of what its class side's chain holds
            // as instance methods: Class, Module, Object, Kernel.
            true => tree
                .lookup_chain(class, true)
                .iter()
                .any(|(o, side)| !side && o == owner),
            // An instance of `class`, or of a subclass, which may include a
            // module `class` does not.
            false => {
                class == owner
                    || tree.inherits(class, owner)
                    || tree.kind_of(owner) == Some("module")
                        && tree
                            .holders_of(owner)
                            .iter()
                            .any(|(holder, side)| !side && tree.inherits(holder, class))
            }
        })
}

/// What `--def` says of a refused call, in words.
pub(crate) fn reason(
    tree: &Tree,
    call: &Call,
    fqn: &str,
    singleton: bool,
    refusal: Refusal,
) -> String {
    let name = &call.name;
    let words = match refusal {
        Refusal::Private => format!(
            "Ruby refuses the call: `{name}` is private, and only a call with no receiver, or on \
             `self`, may run it"
        ),
        Refusal::Protected => format!(
            "Ruby refuses the call: `{name}` is protected, and `self` here is no kind of its owner"
        ),
    };
    // A refused call goes to `method_missing`, which one the class writes
    // may answer.
    match tree.lookup(fqn, singleton, "method_missing") {
        Some(handler) if handler.owner != "BasicObject" => format!(
            "{words}; it goes to {}'s `method_missing`",
            crate::tree::public_name(&handler.owner)
        ),
        _ => words,
    }
}
