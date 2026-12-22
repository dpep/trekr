//! Ruby's own vocabulary, read by extraction and resolution alike: what a
//! block's `self` is by the call it is handed to, and which calls send a
//! method by its name. One table, so the next DSL that `instance_exec`s a
//! block is one row here rather than a row in each layer.

/// Run their block with their receiver as `self`.
const EVALUATES: [&str; 6] = [
    "instance_eval",
    "instance_exec",
    "class_eval",
    "class_exec",
    "module_eval",
    "module_exec",
];

/// Run the method whose name they are handed: `send(:x)`, and
/// ActiveSupport's `try(:x)`, which a `nil` receiver skips.
pub(crate) const SENDS: [&str; 5] = ["send", "public_send", "__send__", "try", "try!"];

/// Whether Ruby makes a method of the name private wherever it is defined:
/// these instance methods are (`rb_method_entry_make`).
pub(crate) fn always_private(name: &str, singleton: bool) -> bool {
    const NAMES: [&str; 5] = [
        "initialize",
        "initialize_copy",
        "initialize_dup",
        "initialize_clone",
        "respond_to_missing?",
    ];
    !singleton && NAMES.contains(&name)
}

/// Run a method by the name they are handed, now or later: `SENDS`, and
/// `method`, whose answer is called.
pub(crate) const BY_NAME: [&str; 7] = [
    "send",
    "public_send",
    "__send__",
    "try",
    "try!",
    "method",
    "public_method",
];

/// Name a method of their receiver without running it.
const NAMES: [&str; 3] = ["method", "public_method", "respond_to?"];

/// The test doubles that replace a method of their receiver, named by
/// their symbol (DEC-960): Minitest's `stub`, Mocha's `stubs`/`expects`.
const DOUBLES: [&str; 3] = ["stub", "stubs", "expects"];

/// Does this call's first symbol name a method of its receiver (DEC-093)?
pub(crate) fn names_a_method(name: &str) -> bool {
    SENDS.contains(&name) || NAMES.contains(&name) || is_test_double(name)
}

/// Does this call replace the method its symbol names, as a test double?
pub(crate) fn is_test_double(name: &str) -> bool {
    DOUBLES.contains(&name)
}

/// The receiver a call is written with, as far as a block's `self` cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Recv<'a> {
    /// None, or a literal `self`.
    OnSelf,
    /// A constant, as written, without a leading `::`.
    Const(&'a str),
    /// Anything else.
    Other,
}

/// What `self` is in a block handed to a call, by the call's name and
/// receiver alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlockSelf {
    /// `x.instance_eval`, `x.class_exec` and kin: the receiver. On `self`,
    /// that is `self` again, so the block keeps it.
    Receiver,
    /// `Class.new`, `Module.new`, `Struct.new`, `Data.define`: the class or
    /// module the call makes.
    Made,
    /// `define_method`, `define_singleton_method`: the object the method it
    /// defines is called on.
    Method,
    /// A class-level Rails callback that `instance_exec`s what it is handed
    /// (DEC-342, DEC-401): `before_action`, `after_commit`, `around_perform`,
    /// a model's own `define_model_callbacks`, `validate`, `rescue_from`. Its
    /// body is ActiveSupport's, which builds the call at runtime, so it is
    /// known by its name rather than read.
    Instance,
    /// Nothing the name says: whatever the method does with it.
    Unknown,
}

impl BlockSelf {
    /// Does the block run with a `self` other than the caller's own, by
    /// Ruby's own means: an evaluation on another object, or the body of a
    /// class it makes?
    pub(crate) fn elsewhere(self) -> bool {
        matches!(self, BlockSelf::Receiver | BlockSelf::Made)
    }
}

pub(crate) fn block_self(recv: Recv<'_>, name: &str) -> BlockSelf {
    match (recv, name) {
        (Recv::OnSelf, name) if EVALUATES.contains(&name) => BlockSelf::Unknown,
        (_, name) if EVALUATES.contains(&name) => BlockSelf::Receiver,
        (Recv::Const("Class" | "Module" | "Struct"), "new") | (Recv::Const("Data"), "define") => {
            BlockSelf::Made
        }
        (_, "define_method" | "define_singleton_method") => BlockSelf::Method,
        (Recv::OnSelf, name) if is_callback(name) => BlockSelf::Instance,
        _ => BlockSelf::Unknown,
    }
}

/// The class of the object a library evaluates a block on, by the call it is
/// handed to: its receiver as written, a chain of calls with no arguments
/// (`Rails.application.routes`), and its name. Each builds that object
/// calls away, through a block passed on as a value and a local, which no
/// rule reads, so each is known by its shape (DEC-956).
pub(crate) fn evaluated_on(receiver: &str, name: &str) -> Option<&'static str> {
    let last = receiver.rsplit('.').next().unwrap_or(receiver);
    match (receiver.trim_start_matches("::"), last, name) {
        // `RouteSet#draw` and the blocks `append` and `prepend` keep run in
        // `eval_block`, on `Mapper.new(self)`.
        (_, "routes", "draw" | "append" | "prepend") => Some(MAPPER),
        // `Railtie#configure` is `instance_eval(&block)`, on the app.
        ("Rails.application", _, "configure") => Some("Rails::Application"),
        _ => None,
    }
}

/// Does a library run the block handed to this call on another object of
/// its own, inside one `evaluated_on` names: a route set's `direct` and
/// `resolve` on its URL helpers, `config.to_prepare` as the reloader's
/// callback, an `on_load` hook on the class it loads. `after_initialize`
/// and its kin yield theirs, which keeps `self`.
pub(crate) fn evaluated_elsewhere(receiver: &str, name: &str) -> bool {
    let last = receiver.rsplit('.').next().unwrap_or(receiver);
    matches!(
        (receiver.trim_start_matches("::"), last, name),
        ("", _, "direct" | "resolve")
            | (_, "config", "to_prepare")
            | ("ActiveSupport", _, "on_load")
    )
}

/// The class of the object a library evaluates a whole file on, by the
/// file's path: a routes file `draw :name` reads from `config/routes/`.
pub(crate) fn file_evaluated_on(path: &str) -> Option<&'static str> {
    let drawn = path.starts_with("config/routes/") || path.contains("/config/routes/");
    (drawn && path.ends_with(".rb")).then_some(MAPPER)
}

/// What a route set evaluates its routes on.
const MAPPER: &str = "ActionDispatch::Routing::Mapper";

/// What `draw` is sent to for the Mapper: a route set, or what an engine's
/// `routes` returns, the app's among them. Anything else the index finds
/// there is another object's `draw`.
pub(crate) const ROUTE_SET: &str = "ActionDispatch::Routing::RouteSet";
pub(crate) const ENGINE: &str = "Rails::Engine";

/// Does a call run its block before it returns, in the caller's own scope,
/// so a bare `private` in the block reaches the body after it? Core's
/// iterators and `tap`/`then`/`loop` do; any other block may run later or
/// in another scope, and is taken not to (DEC-917).
pub(crate) fn runs_where_written(name: &str) -> bool {
    matches!(
        name,
        "each"
            | "each_with_index"
            | "each_with_object"
            | "each_pair"
            | "each_key"
            | "each_value"
            | "map"
            | "flat_map"
            | "collect"
            | "select"
            | "filter"
            | "reject"
            | "times"
            | "upto"
            | "downto"
            | "step"
            | "tap"
            | "then"
            | "yield_self"
            | "loop"
    )
}

/// Does a test class's macro run its block on an instance: `setup do`,
/// `test "x" do`, and shoulda's, minitest/spec's and RSpec's? Their own code does it
/// with an `instance_exec` no rule here reads, so they are known by name.
pub(crate) fn runs_in_a_test(name: &str) -> bool {
    matches!(name, "setup" | "teardown" | "test" | "should")
        || super::rspec::EXAMPLE_METHODS.contains(&name)
}

fn is_callback(name: &str) -> bool {
    matches!(name, "validate" | "rescue_from")
        || ["before_", "after_", "around_"]
            .iter()
            .any(|prefix| name.len() > prefix.len() && name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocks_self_is_read_from_the_call_it_is_handed_to() {
        use BlockSelf::*;
        let cases = [
            (Recv::Other, "instance_eval", Receiver),
            (Recv::Const("Widget"), "class_exec", Receiver),
            (Recv::OnSelf, "class_eval", Unknown),
            (Recv::Const("Struct"), "new", Made),
            (Recv::Const("Data"), "define", Made),
            (Recv::Const("Data"), "new", Unknown),
            (Recv::Const("Widget"), "new", Unknown),
            (Recv::OnSelf, "define_method", Method),
            (Recv::OnSelf, "before_save", Instance),
            (Recv::OnSelf, "rescue_from", Instance),
            (Recv::Other, "before_save", Unknown),
            (Recv::OnSelf, "before_", Unknown),
            (Recv::OnSelf, "each", Unknown),
        ];
        for (recv, name, expected) in cases {
            assert_eq!(block_self(recv, name), expected, "{recv:?} {name}");
        }
    }
}
