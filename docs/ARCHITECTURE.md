# trekr architecture

The design contract. [PLAN.md](PLAN.md) says *why*; this says *what is built*.
Change them in the same commit as the code, per [CLAUDE.md](../CLAUDE.md).

Status: **All three layers built**, with the CLI and the LSP front over them.
Ruby core, its stdlib and the checkout's gems are indexed. What is not handled
yet is under [Known gaps](#known-gaps).

## The one idea

> **A blob's facts are a pure function of its bytes.**

Everything else is a consequence. Facts are keyed by git blob OID, so N
worktrees of a repo cost one index, a branch switch reparses only genuinely new
content, and a reindex with no edits parses nothing at all. The moment a fact
knows what path it came from, that property is gone — which is why the layer
boundary below is stated as a prohibition rather than a preference.

## Layers

```text
┌─ 3. resolve + rank ──────────────────────── BUILT ─┐
│    resolve/  receiver ladder, ranked residue       │
├─ 2. tree layer ──────────────────────────── BUILT ─┤
│    tree/     per checkout: constant namespace,     │
│              ancestor linearization, method tables │
├─ 1. blob layer ───────────────────────── BUILT ────┤
│    scan/     checkout → path→OID map               │
│    extract/  bytes → facts       (pure)            │
│    store/    OID → facts, SQLite WAL               │
└────────────────────────────────────────────────────┘
```

The CLI (`cli/`) and the LSP (`serve/`) are fronts over these layers. What
both ask — the fact under a position, what a definition is asked of there,
an example group's members, how a call site is tiered for references, a
constant's mentions by Ruby's lookup, which file a `require` string names, which files a member variable's class spans — lives in `query/`, beneath either. What both
share at run time sits beneath them too: `background.rs`, the index child's
side of a spawned `--index` (its hints and its lowered priority), and
`log.rs`, the ndjson log the server writes and `--usage --misses` reads.
`lib.rs` hands `--lsp` from the CLI to the server, so neither front imports
the other and no layer imports a front; `tests/layers.rs` fails on a leak.

**Memory.** The `trekr` binary allocates with jemalloc (`src/main.rs`):
freed pages go back to the OS at once and four arenas serve every thread
(DEC-924), and SQLite's allocations are handed to it too, thread caches on
(DEC-940). Prism allocates each parse from its own arena on the system
allocator (DEC-941). The library and its unit tests keep the system
allocator; e2e tests drive the binary.

### `scan/` — the only module that knows a path exists

`git ls-files -s` yields path→OID for every tracked file in ~100 ms at 100k
files. Files the working tree has changed and files git has never seen — both
from one `git status`, which uses git's untracked cache where it is enabled
(DEC-043) — are hashed the way git does —
`sha1("blob <len>\0" + bytes)` — so an uncommitted edit keys identically to the
commit that will later contain it. A file that has vanished from the worktree is
simply absent from the map; there is no deletion case to handle downstream.

Submodule (`160000`) and symlink (`120000`) entries are dropped: their OIDs name
a commit and a path string, not Ruby.

The readers beside the index — `--dead`'s views, config, routes and
scripts, `--dead Gemfile`'s files — list what they read through
`scan::listed`, by the same rule: tracked, and untracked but not ignored
(DEC-845).

**A git repository is required.** Content addressing is the product, and git is
what makes it nearly free (DEC-001).

Ruby files, and one kind that is not: an app's schema dumped as SQL,
`db/structure.sql` (or a second database's `db/<name>_structure.sql`), read
for its tables (DEC-480). An app that commits both it and `db/schema.rb`
keeps one current, and only the one Rails loads is in the map: `schema.rb`,
unless `config/application.rb` sets `schema_format = :sql`.

A checkout's view templates are in the map too: ERB (`*.erb`), read for
the Ruby its tags run, Haml (`*.haml`), read for its scripts, attributes and
interpolations (DEC-658), and RABL (`*.rabl`), which is Ruby (DEC-520). A gem's
are not.

`scan/near.rs` guesses which files a few files most likely need — a
constant's file by the autoloader's convention (`Admin::UserReport` →
`admin/user_report.rb` under any root, each enclosing scope tried first), and
the gem whose `lib/` holds it. From the superclasses and mixins it climbs
on, file by file, through the checkout and into the gems (DEC-963). It only
orders a first index (DEC-322).

### `extract/` — bytes in, facts out

Prism (`ruby-prism`, vendored C, no Ruby toolchain) via the `Visit` trait, with a
lexical scope stack on the visitor: push a frame, call the free `visit_*`
function to descend, pop. **Every parse goes through `prism::parse`, at Ruby
4.0's syntax** (DEC-941): a fact is a function of the bytes alone, so the
syntax cannot follow the newest Prism knows or the checkout's Ruby.
`clippy.toml` refuses `ruby_prism::parse` and `parse_with_options`, and
`ruby-prism` and `ruby-prism-sys` are pinned exactly, so the syntax, and the
C code `prism.rs`'s shared options rely on, move only by decision — one
that bumps the store. Semantics are lifted from Shopify's Rubydex (MIT) —
`docs/ruby-behaviors.md` is the conformance spec — but the crate is not a
dependency (PLAN §8).

The fact set:

| fact | carries |
|---|---|
| **definition** | name, kind (class/module/method/constant), lexical nesting, singleton, visibility, parameters, `via`, `target`, Sorbet `sig` return |
| **ancestry edge** | nesting, relation (superclass/include/prepend/extend), target as written — **only when written in a class or module body**, never inside a `def`, where the mixin runs against whatever `self` is at call time |
| **constant reference** | name as written, the nesting that will resolve it |
| **call site** | name, **receiver shape**, receiver text, arity, block |

Receiver shape — `implicit | self | const | local | ivar | other | symbol |
super` — is the fact
Rubydex does not carry and the reason this engine is not a wrapper around it.
53–66% of Ruby call sites are implicit self and need no inference at all.

`define_method` with a literal name — or an interpolated one a literal loop
spells out — defines it; the block is read as that method's body, where `self`
is an instance and `super` looks up the defined name. Handed a method object
instead of a block, it is a declaration.

`Point = Struct.new(:x, :y)`, `Data.define`, `Class.new(Base)` and
`Module.new` assigned to a constant declare a class or module — the parent as
its superclass, Struct's members as readers and writers, Data's as readers,
and the `initialize` and `[]` that take them — and a block handed to them is
its body. `class X < Struct.new(:a)` declares the same on `X` (DEC-643).

Macros are expanded at extraction, so no later layer needs to know they exist:
`attr_accessor :x` becomes `x` and `x=`; Forwardable's `def_delegator(s)`
become the methods they forward; `module_function` turns one `def` into a
public singleton method and a private instance one; `alias` and `alias_method`
become methods with a `target` — and, when the aliased method is a `def`
written above them in the same scope, the position of that body
(`target_line`, `target_col`) and its parameters. Ruby binds an alias to the
method as it is then, so a later `def` of the name does not move it, and
lookup answers a bound alias with the body it copied.

**A schema's columns are attribute methods on the model** (DEC-022), made by
Rails' `posts` → `Post` convention: a reader typed from the column's SQL type
(an `array: true` or `bigint[]` column is an Array), a writer, a predicate,
and the dirty-tracking family, each written at the column's name. `schema/`
reads both dumps into one `Table` — columns with type, null and default, the
primary key, the indexes — `ruby.rs` from `create_table` (the extractor hands
it the call as it visits), `sql.rs` from `CREATE TABLE`, `CREATE INDEX` and
`ALTER TABLE … PRIMARY KEY` in a `pg_dump` or `mysqldump`. A SQL dump is
not Ruby, so `extract_file` picks the reader by path (DEC-480); the primary key is left to `ActiveRecord::Base`, as `schema.rb`
leaves it by not listing it.

**An ERB template is read in place** (DEC-520). `extract_file` hands
`extract` the template with every byte outside a tag's code blanked to a
space (newlines kept) and a `;` where each tag's `<` and `>` were, so its
facts sit at the template's own offsets and a block opened in one tag closes
in another, as Erubi compiles it. `<%#` comments and `<%%` literals are not
code. Each template a call names — `render "row"`, `partial:`, `render
@post`, `extends` — is recorded with the locals it hands
(`Facts::templates`, resolve-time), which go to definition on the name
answers with the files Rails' naming rules reach (DEC-524), and which type
a partial's locals (DEC-525).

**A Haml template is read in place too** (DEC-658, `extract::haml`): a
script's code, an attribute hash, a `(name=value)` value and a `#{…}` keep
their bytes, a `;` goes in the markup byte before each, and the rest is
blank. Haml closes a block by indentation, where blanking leaves no room
for an `end`, so an `if`/`unless`/`case` chain is read flat (its keywords
blanked) and a `do` block is rewritten to braces — Prism finds the call the
`do` belongs to, and its unparenthesized arguments get the parentheses that
keep the brace on it — so its close is one `}` in the markup before the next
Ruby. Where that markup has room for fewer closes than are due, the
innermost blocks close there and the rest close after the next block opened
since, never inside it. The buffer is longer than the template only by the
`}`s of blocks open at its end, after its last line.

### `tree/` — a checkout's namespace, rebuilt not patched

Blob facts are deliberately ignorant of each other: `class Widget < Base`
records the string `Base` and stops. This layer turns a checkout's facts into a
constant namespace and an ancestor order.

**Constant lookup** is Ruby's own ladder, in order:

1. every enclosing lexical scope's **own** constants (never their ancestors);
2. the **ancestors of the innermost scope** only;
3. the top level: Object and its ancestors, so a module's lookup reaches
   Kernel's constants too, as a class's does through its chain.

A path `A::B::C` uses that ladder for `A` alone. Every later segment descends
through the previous one's ancestors — lexical nesting never applies past the
head — and a hit on Object there is a miss unless the scope is Object itself
(`Box::TOP` raises NameError).

**Object's constants are the top level's.** `class Object; OBJC = 1; end` is
stored as `OBJC`, the name `OBJC`, `::OBJC` and `Object::OBJC` all reach, so
one constant has one name and one set of mentions (`tree::qualify`, and
`tree::whole_name` for a whole name asked).

**Linearization** is `[prepends, self, includes, superclass's whole chain]`,
built as Ruby builds it (`tree::mix_in`, DEC-899): each module of a mixed-in
chain goes in after the one before it, and one already there stays put and
moves the insertion point past it. Prepend and include are **not**
symmetrical, for an *include* looks for a module in the whole chain, and a
*prepend* only among the prepends.

So `prepend A; include A` gives `[A, Foo]` while `include A; prepend A` gives
`[A, Foo, A]`. A single "seen" set gets that wrong and looks right on every
simple case; the ported Rubydex torture tests in `src/tree/mod.rs` pin it.
A class side is built by the same rule, its superclass's side being what an
`extend` finds already there. Edges reach the tree in the order Ruby applies
them, which is the order they were recorded and not their positions:
`include A, B` applies B first.

Every name's chain is memoized, sub-chains included, so a checkout is
linearized once however many classes share a parent (DEC-200). A cycle —
a name asked again while it is being linearized — answers empty through a
superclass or mixin edge (not valid Ruby), and **the chain so far** through a
path lookup: `include Widget::Helpers` inside `class Widget::Parser::Widget`
names the class itself, and finds `Helpers` through the `::Widget` it included
a line earlier, as Ruby does. A chain is always the one its name gets when it
is asked first: one built against an outer frame's partial chain is not
memoized, and one that closed its own cycle is reused only when nothing else
is in flight.

Two things the blob layer cannot know, resolved here:

- **`Module.nesting`.** The blob layer records nesting *as written* (`["B", "A"]`
  inside `module A; module B`) because that is all the bytes determine. Only a
  namespace can qualify it to `["A::B", "A"]`, since a compact `module A::B`
  inside `module X` may land under `X` or at the top level.
- **A scope opened by a lookup** (DEC-241, DEC-653). `class << Time` and
  `Target.class_eval do` (or `instance_eval`) inside another scope push the
  name as written, as `class Target` would. Placed, it is `Probe::Target`;
  when nothing declares that, `Tree::opened` looks the name up as Ruby
  would: the enclosing scopes, their ancestors, the top level. A method's
  owner and a call's `self` go through it, so they agree. A mixin there is
  sent to the name (as `Target.include(M)` is), so a lookup that finds
  nothing makes no edge and no name; and a constant written in the block
  is the enclosing scope's, since a block opens no lexical scope.
- **Constant aliases.** `Bar = Foo` keeps its own declaration site — that is
  where go-to-definition on `Bar` belongs — but anywhere a *namespace* is
  wanted (`Bar::Baz`, `class Foo < Bar`) the alias is followed through.
- **A mixin sent to a constant** (DEC-097). `Widget.include(Helpers)` and
  `Widget.send(:prepend, Patch)` are edges whose owner nesting starts with a
  `(sent Widget)` segment: the blob layer records the constant as written,
  and the tree looks it up in the rest of the nesting — lexical scopes and the
  top level, no ancestors, since no chain is complete while edges attach. A
  receiver the tree does not hold drops the edge. One under a conditional,
  inside a method, or in a block handed to a call is not recorded, since it
  may not have run. A literal list's `each` is not such a call: its block
  parameter is each constant in turn, and the mixin one edge per constant
  (DEC-100). Nor is a block Rails runs at boot: `after_initialize`,
  `to_prepare` (DEC-901).
- **A mixin into a singleton class** (DEC-101). `class << self; include M`
  and `singleton_class.include(M)` are `extend` edges; `singleton_class.
  prepend(M)` is a `singleton_prepend` edge, which the class-method chain
  walks ahead of the class's own singleton methods.
- **A singleton class's constants** (DEC-647). A constant, class or module
  written in `class << self` (or `class << x`) is the singleton class's, so
  the blob layer nests it, and every constant mention in that body, under a
  `singleton_class` segment: `Widget::singleton_class::LIMIT`, Ruby's own
  spelling. The lookup from inside goes out through the class and its
  enclosing scopes, as Ruby's does, and no further: not the class's
  ancestors, and never from the class's own body or `Widget::LIMIT`. A
  method or call written there keeps the class's nesting — it is the
  class's singleton method — and a scope opened there carries the segment
  into its whole body, so its methods' owner is
  `Widget::singleton_class::Job`, which `--refs` takes as written.
- **A hook's mixins** (DEC-102). A mixin sent to the `base` of `def
  self.included(base)` (or `extended`, `prepended`), or written in its
  `base.class_eval` body, has an owner starting `(mixed include)` (or
  `prepend`, `extend`) before the module's nesting. The tree sets those edges
  aside and, once every other edge is attached, gives them to each scope
  whose own mixins name the module that way — an include right after the
  module, as Ruby inserts it — repeating for what they add until nothing new
  applies. A concern's `included do` sends its `include` and `prepend` the
  same way (DEC-103); its `extend` is an `includer_extend` edge on the
  concern's `ClassMethods`, which the tree puts on each includer's class
  side after that module, and in no ancestor chain. Tapioca writes those includes as the concern's own,
  so an `.rbi`'s include of a source concern in a source concern is no
  mixin of it (DEC-937).
- **An `on_load` hook's mixins** (DEC-098). `ActiveSupport.run_load_hooks(
  :active_record, Base)` is an edge of relation `load_hooks`, owner `Base`
  (sent) or the class body it is written in (`self`), target the hook's name.
  A mixin in `ActiveSupport.on_load(:active_record) { … }` has an owner
  starting `(on_load active_record)`, and the tree attaches it to every class
  that runs that hook. Sent and hooked edges attach after every body's, since
  they run once the class exists.
  The block's parameter is the class too, and a `def` in the block is a
  method of a module `on_load(:name)` that each such class prepends (DEC-104).
  A call in the block, or in a `def` there, is typed as that class
  (`Tree::hooked`, read from the `load_hooks` edges on first need; DEC-214).

**A class macro's mixin lands on its callers** (DEC-313). An `include`,
`prepend` or `extend` of a constant written in a method, unconditionally,
writes an `ancestry` row of relation `macro` on the method's owner
(`core::MacroMixin`). Assembly never sees it; `Tree::build` places each on
the classes whose body calls the method and whose class-side lookup lands on
it, after the snapshot, and linearization reads them beside the class's own.

**A scope that makes methods from unnamed names is marked** (DEC-130).
`define_method` whose name nothing literal spells, and a `class_eval` string,
write an `ancestry` row of relation `dynamic`. Assembly drops it; the tree
reads the marks from the store only when an answer is about to say a chain
lacks a method (`Tree::dynamic_in_chain`), and that answer hedges instead.
The target is the maker, and when the source says more, the side it makes
methods on and the shape of their names (`define_method|instance|_render_*`,
`core::Maker`); a mark counts only for a name of its shape on its side, and
a mark sent to a constant is that constant's (DEC-160). A `method_missing`
that sends its name on to another object is a mark by `method_missing`
(`core::FORWARDER`) of every name on its side, which `--refs` lets reach a
method of any class (`Tree::forwarder_in_chain`, DEC-261).
A mark written in an instance method carries the method (`via`): a macro,
whose methods land on each class whose body calls it (`body_call`) and whose
class-side lookup of the name lands on it; `{k}` in its shape is the `k`th
name that call hands it, `{k*}` each from the `k`th on (DEC-162). A macro
that hands its own `&block` to `define_method` says so (`|&`), and a call in
a block a class body hands that macro runs on the side the made method does
(`Tree::block_side`, DEC-260); so does one in a block handed to a
callback, `validate` or `rescue_from`, which Rails runs on the instance —
written in a concern's `ClassMethods`, its includers' instance (DEC-390) —
and a call in an `if:`/`unless:` lambda is recorded on the instance side
(DEC-342). A block handed to anything but Ruby's own methods may run on
another object, so a call on `self` in it that the scope lacks is
`possible` in `--refs`, never ruled out (`resolve::self_unsettled`,
DEC-391). A string
macro's `def` whose name a caller in another file spells whole is a method
of that caller, at the macro's `class_eval`, where the caller's chain
otherwise finds nothing (`Tree::made_along`, DEC-212), worked out per name
for only the macros whose shape could spell it (DEC-235); the string itself is
not stored, so its calls are read only at a caller in its own file (DEC-163).
Each string read keeps its rendered text and a byte map to the file
(`Facts::strings`, resolve-time only), which the LSP's variable answers parse
as part of the file (DEC-167).

**A name declared with two superclasses is split** (DEC-072). Ruby raises
"superclass mismatch" when both load, so a checkout holding `class Post <
ActiveRecord::Base` and a test fake's `Post = Struct.new` holds two programs.
Each superclass becomes a variant entry, `Post@1`, `Post@2`, holding that
superclass and the mixins, extends and methods written nearest its
declarations. `Post` keeps its sites and namespace and no ancestry. Queries map
the name to the variant nearest the calling file (`Tree::variant_at`), with
the file named for the class breaking a tie. Output names a variant by its
name (`public_name`). An `.rbi` superclass never splits a name.

Of the superclasses one class's declarations write — which Ruby requires to
be the same class — the first that names a class is taken, so a computed one
(`Impl = case …`) gives way to an `.rbi`'s literal whatever order the layers
put them in (DEC-210).

**Flat once assembled** (DEC-060). Assembly writes a map, because placing a
declaration reads the namespace still being written. The finished namespace is
laid out as one flat byte layout ([`tree/snapshot.rs`](../src/tree/snapshot.rs))
and every query reads it in place: strings interned once, names sorted by FQN,
sites, mixins and extends as `u32` ranges into flat arrays, a target as an
interned name plus an interned nesting list, and an open-addressed FQN index.
Nothing points at anything, so the same bytes can be a file. Names are written
sorted and strings interned in first-met order, so one namespace always encodes
to the same bytes. Whatever assembly memoized against the half-built namespace
is dropped with it.

**Persisted per checkout, and mapped** (DEC-065). `Tree::build` first looks
for the checkout's snapshot beside the store — `trekr.trees/<checkout>-<key>.tree`
next to `trekr.db` — and maps it read-only when its header checks out, so a
query's namespace costs a validation instead of an assembly, and its pages
are the page cache's, shared by every process on the store. Methods are not
in it; they stay demand-loaded from SQL.

- **The key is everything the namespace is a function of**: each root's
  namespace key — its files' declarations and ancestry, not their methods
  (DEC-194) — and path in tree order (checkout plus every gem), the key of
  the signatures core is stubbed from (DEC-240), the schema version, the
  format number, and the source text of every file under `tree/` and `core/`
  and of the store's reads (`store/mod.rs`, `store/overlay.rs`) and what
  the tree calls outside them (`extract/macros.rs`, `inflect.rs`, `scan/`)
  (`files::SOURCES`, held to that list by a test) — so a rebuilt binary never reads a namespace an older build
  produced. Every file kept beside a snapshot carries this key in its own,
  so the one list covers them all.
- **Never written in place.** A snapshot is written to a temporary name,
  synced, and renamed over its final one; racing builders write identical
  bytes. A process that mapped a file keeps reading it after it is replaced or
  unlinked, and switches when its key moves, as the LSP always did.
- **Checked on open**: magic, format, key, length and a checksum over every
  byte. Any mismatch — truncated, another format, another key — is rebuilt and
  rewritten, never read.
- **One per checkout.** Writing a snapshot retires the checkout's previous
  ones, since refresh-on-save moves the key with every save. What that leaves
  — a key that moved with no query since, a checkout that is gone, a
  temporary file a dead writer left — `--gc` removes (`snapshots` in its
  `--json`), and so does the background cleanup below.

A snapshot is built by every `--index` whose key has no snapshot yet — the
one the LSP starts in the background and one someone runs — after the answer
is printed, and otherwise by whichever query first finds none for the current
key (a query that read an edited file, a snapshot deleted by hand). The
cost is the same wherever it lands, so it lands on the command whose budget is
seconds rather than on the query whose budget is milliseconds (DEC-192,
revisiting DEC-065). The LSP stamps each tree with that key and every root's
surface key, so a bundle moving to another gem version rebuilds it as a
checkout edit does, and a method edit rebuilds it against the same snapshot
(DEC-194).

**Who holds each module is kept beside it** (DEC-922,
[`tree/holders.rs`](../src/tree/holders.rs)). DEC-903's two indexes — the
classes whose ancestors hold a module, and those whose class side does — are
laid out in the snapshot's frame ([`tree/frame.rs`](../src/tree/frame.rs)) and
written as `<checkout>-<snapshot key>.<key>.includers` and `….extenders`, each
built by the first query that needs it and mapped by every later one. The key
is the snapshot's plus this tree's placed macro mixins, computed in the
process that asks: placing a macro mixin reads method lookups
and body calls, which the snapshot's key leaves out, so a key over the placed
edges is fresh by construction, whatever a store digest covers. Modules are sorted names, holders snapshot name ids; a module most classes hold lists those that do not. A
new snapshot retires the files named from its predecessor, a new file the
older ones of its kind but the newest, and `--gc` keeps only those whose
snapshot key is live.

**Where macro mixins and markers land is kept beside it too** (DEC-942,
[`tree/placed.rs`](../src/tree/placed.rs)): `….mixins`, placed by every tree
build, and `….markers` — every marker read and the markers placed on each
class — placed by the first query that asks what may have made a name. Both
are keyed by the tree's stamp, the snapshot's key and every root's surface
key, which is what placing reads: methods, body calls, `macro` and `dynamic`
edges. `tree/placed.rs`'s tests pin that: across scripted and seeded random
edits, no two states under one stamp place differently, and a tree that maps
the files places as one that places afresh.

**Every kept file answers to the state its key was read from** (DEC-942).
A key is read on one connection and the facts behind a file on others, so a
build takes a `files::Witness` — a connection of its own and the data
version it saw — before any key is read, and a file is kept only while no
other connection has committed since. Two rules hold that, and a new kind of
kept file keeps both:

- **written only through `files::Beside` or `files::publish(&Witness, …)`**,
  whose one writer checks the witness before each write;
- **read only through `Loader::with`**, which taints the witness when a read
  fails, so what was built from it answers that query and is kept for none.

### `resolve/` — which method does this call site run?

The ladder, tried in order, stopping at the first rung that names a type:

| rung | how the type is established | confidence |
|---|---|---|
| `self` | the enclosing scope **is** the receiver — a language rule, no inference | 1.0 |
| `example_group` | a call in a block RSpec runs: `RSpec::Core::ExampleGroup`, as a class in a group's body and an instance in an example (DEC-084) | 1.0 |
| `let` | a call on a `let` or `subject`: what its block's last expression is, read as an assignment's value; `described_class` is the group's class (DEC-096) | agreeing / (1 + nested overrides), in a hook |
| `scope` | a call in a `scope`'s lambda: `ActiveRecord::Relation`, which runs it; a name the relation lacks goes to the model's class methods (DEC-116) | 1.0 |
| `described_class` | a call on `described_class`: the class or module the innermost group that names one describes, on its singleton side; `described_class.new.x` an instance (DEC-120) | 1.0 |
| `implicit_subject` | `subject` or `is_expected` with no `subject` written in reach: an instance of the class the group describes (DEC-114) | 1.0 |
| `main` | a bare top-level `describe` in a spec: `main`'s method sends it to `RSpec` (DEC-115) | 1.0 |
| `main` | a call at the top of a plain script: `main`, an Object, whose top-level `def`s outside a block are its own; in a Rake file `Rake::DSL` first. Not in a Gemfile, `config.ru` or Jbuilder view, nor a file with a top-level call `main` does not answer — another object evaluates those (DEC-445) | 1.0 |
| `view` | a call in an ERB or Haml template under `app/views/`, outside any class it writes: Rails' view context — a name `helper_method` exposes from a controller, then the checkout's `app/helpers` modules (`helper :all`, the last by path first), then `ActionView::Base`'s chain (`Tree::lookup_in_view`, DEC-521) | 1.0 |
| `on_load` | a call directly in `ActiveSupport.on_load(:x) do`: the class that runs the hook, on its class side; in a `def` there, its instances; two such classes are one's reading and the other's rival (DEC-214) | 1 / classes |
| `evaluated` | a call in a block or file a library evaluates on an object it builds: a route set's `draw`, `append` or `prepend` block and a file under `config/routes/` run on `ActionDispatch::Routing::Mapper`, `Rails.application.configure`'s block on `Rails::Application`. Blocks inside keep it unless one changes `self` first. Only when the index holds the class (DEC-956) | 1.0 |
| `symbol` | `send(:x)`, `obj.respond_to?(:x)`, a test double's `obj.stubs(:x)`, `obj.expects(:x)`, `obj.stub(:x, v)` (DEC-960), `before_action :x`, `alias_method :a, :x`, an option naming a method (`if: :x`, `with: :x`, DEC-340): `x` on the receiver of the reflective call, or on `self`'s instances for a class-level macro (DEC-093) | the receiver's |
| `predicate_matcher` | `be_empty` / `have_key` in a spec: the subject's `empty?` / `has_key?`, the subject typed by the rest of the ladder (DEC-090) | the subject's |
| `includer` | a call inside a module, resolved through the classes that mix it in | agreeing / includers |
| `const` | `Foo.bar` — resolve `Foo`, look up a *class* method | 1.0 |
| `local:new` | `x = Foo.new` | agreeing / total |
| `local:const` | `x = Foo` — holds the class, so `x.bar` is a class method | agreeing / total |
| `local:rescue` | `rescue Foo => e` — an instance of each class rescued; `StandardError` bare (DEC-089) | agreeing / total |
| `rabl` | a call in a `.rabl` template under `app/views/`: `Rabl::Engine`, then the view context (DEC-526) | 1.0 |
| `rabl:object` | a symbol `attributes`/`child`/`glue` is handed in a `.rabl` template, or a `node` block's parameter: the object of its scope — `object @post`, a `child`'s reader's records, an extender's object (DEC-526) | 1.0 |
| `render` | a bare name in a partial that a `render` reaching it hands as a local, typed by what it is handed (DEC-525) | agreeing / handed |
| `controller` | a template's `@post`: the writes to it in the controller action that renders the template (`posts/show` is `PostsController#show`, `user_mailer/welcome` `UserMailer#welcome`), the `before_action`s whose `only:`/`except:` let them run first, and an action that renders it by name (`render :show`, `render "posts/show"`); a partial or a layout, every write in the controller's chain. Read from the controller's files (`Tree::file_facts`), typed as an assignment there is (DEC-522) | agreeing / total |
| `ivar` | an `@x` its own file never writes: the writes to it in the checkout's files of its class and ancestors — a base test class's `setup` — read from those files (`Tree::file_facts`) and typed as an assignment there is (DEC-961) | agreeing / total |
| `literal` | `out = []`, or `"x".upcase` — core knows what a String is | agreeing / total |
| `sig` | an inline Sorbet `sig` on the method the value came from, or what a chain assigned to the variable returns, read as `chain` reads it (`x = Post.where(…).order(:id)`, DEC-444) | agreeing / total |
| `sig:param` | the parameter's declared class, from `params(...)` | 1.0 |
| `sig:step` | one call on an already-typed local, via that method's `sig` | agreeing / total |
| `chain` | `a.b.c` — `b`'s receiver typed, `b` found, its `sig` read; a reader with no `sig` returns what its one expression makes or holds — `X.new`, `@x ||= X.new`, `@x` or an `attr_reader` whose every write in its file is `X.new` — unless a subclass of `self` overrides it to return something else (DEC-392) | the receiver's |
| `chain:name` | `x.gsub(a, b).downcase` with `x` untyped — every `gsub` that declares a return agrees | declaring / definitions |
| `relation` | a relation lacks the name, and the chain says its model — the class it starts from (`Post.where(…)`) or the class a `has_many` reader names: the model's class method or scope, which `ActiveRecord::Delegation` hands it to (DEC-444); with no model said, `--refs` counts the site possible | 1.0 |
| `delegate_missing_to` | the receiver's type has no such method, and its class's `delegate_missing_to :t` sends it to `t`, typed by `t`'s reader (DEC-112) | the receiver's |
| `delegate` | the lookup lands on a `delegate … to: :x` whose `x` is typed (DEC-166): that type's method, the delegate kept as the second site; a subclass of the type that overrides it makes the answer ambiguous (DEC-211) | the receiver's, or 1 / (1 + overrides) |
| `rbi_dsl` | resolved, then redirected from a Tapioca `.rbi` to the model | |

`sig:param` exists because half of graph_weaver's untyped local receivers turned
out to be method *parameters* — they have no assignment to chase, so every rung
that looks for one is structurally blind to them, and a signature had already
said what they are. **A local is typed from the writes its read can see** — the flow analysis the
LSP answers a local with (`extract/vars.rs`, DEC-064), run the first time a
query needs it and kept on its facts: over the enclosing `def`'s bytes alone,
since no local crosses one, or over the whole file for a read outside every
`def` and for a `def` whose line opens a heredoc before it (DEC-945). An assignment in
another method, or one a later write replaced, has no vote; a write that
cannot be typed (a parameter, `x = compute`) counts against the answer; and
writes that type it differently make it `ambiguous`, with the other types'
landings as candidates (DEC-071). An instance variable spans methods, so every
assignment to it in the file still votes, a memo's `@x ||= X.new` among them
(DEC-392). `Class.new(Base)`, `Module.new` and `Struct.new` make a class,
not an instance of `Class`, and type nothing.

**`super` is its own rung**, recorded at extraction as a call of the
enclosing method's name with receiver shape `super`. Ruby looks the name up
*after* the method's owner in the ancestors of the object running it: a
class's method answers from the class's own chain, because a subclass only
adds ancestors in front of it; a module's method answers once per class that
mixes it in (`Tree::mixers_of` — resolved mixin edges, not every class's
linearization), agreeing or `ambiguous`. Only a `def` whose owner is its
lexical scope records one: not `def obj.x`, not a `def` inside a block
(`Class.new do`, `class_eval do`, `let`), whose owner is decided at runtime.
`--def` on an unrecorded `super` says so rather than snapping to a neighbour.
Core declares `initialize` on every class Ruby defines one for, since that is
where `super` from an `initialize` most often lands.

**A receiver that is a call is typed by what that call returns** (DEC-077).
The previous call's own receiver climbs the ladder; when it lands, that
method's `sig` names the class, and the evidence carries over unchanged. An
identity method (`dup`, `tap`, …) passes its receiver's type through, and
`Foo.new` is a Foo. When the previous receiver has no type, every definition
of the name is asked: if all those that declare a return agree, that is the
type, and those that declare none are competitors, so the answer is
`ambiguous` at declaring / definitions. Declarations that disagree leave the
call untyped. Core's `String#gsub` is the only `gsub` most apps have, so
`something.gsub(/x/, "").downcase` is `String#downcase` rather than a peek
list with Symbol's beside it. A chain is followed at most four calls back,
and every step needs a declared return to continue.

**Several `sig`s are overloads.** Ruby's return often depends on the call:
`map` returns an Enumerator without a block, `gsub(pattern)` does too, and
`split` returns the string itself when given one. A `sig` naming positional
parameters describes calls passing exactly that many (none named: any number),
and one typing the block `T.proc…` or `NilClass` describes calls with or
without one. A call's return is what every overload covering it agrees on
(`MethodDef::returns_for`); `sig_returns` is kept only when one class holds for
every call, so a rung that cannot see the call's shape never reads an
overload. Overloads are not stored: only core writes them.

**A guess from a name's return types never excludes a reference.** `--refs`
confirms a site whose `chain:name` receiver reaches the method, and lists one
whose `ambiguous` guess does not as `possible`: a definition that declares
nothing could have returned anything. A `chain:name` guess must also answer the
call it types, as a `receiver_name` guess must.

`sig:step` is deliberately **one** step: rwr's D61 measured
70 % of returns ending in another call, so the recursive version drowns while
the single sig-backed hop pays. A test asserts the second hop is refused.

Once a type is settled the method is found by Ruby's own lookup, so a hit is
exact rather than ranked (DEC-011). Below the ladder is **residue**: the
receiver shape as the reason, plus candidates ordered by named tiers a reader
can check — owner in the enclosing class's ancestors, then shares a namespace,
then same file, then arity fits, then arity does not. No invented weights.

**The app is looked up without its tests** (DEC-896): a method only a spec's
mixin adds answers for a call written under the test directories, and not for
the app's own.

**A top-level `def` is a private method of Object.** It comes before
Kernel's of the same name (`def format` is not `Kernel#format`; DEC-868),
and a `class Object` def of the name is the same method, both listed as its
definition (DEC-869). Private, it answers a receiverless call, and an
explicit receiver's only where a site makes it public: a top-level
`public`, a `class Object` def, or `Object.class_eval` (DEC-891). A
`def CONST.x`, or `def (CONST).x`, is the constant's object's wherever it
is written (DEC-870), and a call in a module's own `def self.x` runs on the
module (DEC-872).

**A call Ruby refuses for its visibility is `refused`** (DEC-913,
`resolve::visibility`): the method its lookup finds is private and the
receiver is written and not `self`, or protected and `self` is no kind of
its owner (`self_is`). Visibility is the entry Ruby finds first
(`Tree::visibility_at`): a subclass's `public :x` or `private :x` over an
inherited `x`, `private_class_method :new`, a Singleton's `new`. A symbol a
`send` is handed is no call, and a `receiver_name` guess that lands on a
private method is no guess.

Two things a naive implementation gets wrong here:

- **A bare call in a class body dispatches on the class.** `validates :name`,
  `prepend Foo`, and `class_attribute :x` are class-method calls even though a
  `def` written in the same place is not. "Is a `def` here a singleton method"
  and "what is `self` for a call here" are different questions; the extractor
  records the second separately.
- **`Foo.bar` walks the superclass chain, not the MRO.** Included modules
  contribute no class methods; `extend`ed ones do, along with *their* includes.
  A module prepended to the singleton class comes ahead of each level's own
  class methods (DEC-101).
  A concern's own singleton chain has no `ClassMethods`: Concern gives them
  to its includer (DEC-105). At each level, of an `extend` and the
  `ClassMethods` an include brings, the later written comes first (DEC-871).

### `gems/` and core — making the index contain the answers

Two of the three reasons a lookup failed were "the thing is not in the index".
Both are now addressable without a Ruby toolchain.

**Core** is the app's Ruby's own: the signatures of the `rbs` gem that Ruby
carries — the one bundled with it since Ruby 3.0, whose version is that
Ruby's; else the highest installed for it; else another Ruby's (DEC-242) —
read when the Ruby's stdlib is indexed and written
as ordinary Ruby with empty bodies, which the tree reads through the same
`extract()` a checkout goes through (DEC-015, DEC-240). The ancestry is what
earns it — every class gets its implicit `< Object`, and a singleton chain
continues into `Class → Module → Object`, which is what makes `puts`,
`raise`, `Foo.new`, and a class body's `prepend` resolve at all. A checkout
for which no Ruby is found, or on a Ruby with no rbs gem, has no core: a
call into it is residue, and `--index` says why. rubygems keeps no mark of
which installed rbs is the bundled one, so it is the one in the Ruby's own
gem directory whose gemspec was written within an hour of its default
gems' — a later `gem install rbs` lands in the same directory.

`src/rbs/` reads RBS by hand (`parse.rs`): declarations and their ancestry,
and each method's overloads down to its parameters' shape and the one type
it returns; a member it cannot read is skipped, not the file, so an rbs a
version newer or older than the reader still serves. Names resolve through
the scopes they are written in, generics are erased, RBS's unnamed modules
(`Random::Formatter`'s methods) are their includer's, and an alias takes the
method it names. The stubs keep the rules the checked-in generator had:
parameter names from the method's rdoc call-seq (`downcase(*options)`), arity
from RBS, and a Sorbet `sig` wherever the return is one class for the call's
shape (DEC-077). A union, `bool`, an optional, an element type (`first` →
`Elem`), `self`, a module, `Class`, and a class RBS subclasses (`Numeric#+`
would make an Integer look up `to_s` in Numeric) get none; returns are
written from the top (`::String`), since a stub nests its owners.

**Served one file per owner** (DEC-078). The stubs are stored with the
stdlib's checkout (`rbs`, `rbs_use`), one row per Ruby and rbs gem, and
`src/tree/corelib.rs` cuts them at their top-level `class`/`module` blocks,
each extracted as its own file: a core site is
`<core>/rbs-3.8.0-<key>/String.rb` at a line of that file, a directory per
Ruby's signatures so two Rubies' `String.rb` never collide. When a location
has to be opened — by the editor, or in a CLI answer, where the site becomes
`path: "String.rb"` under `root: trekr.core/rbs-3.8.0-<key>` — the files
are written beside the database, in a directory of its own as its tree
snapshots are (`trekr.db` → `trekr.core/`), rewritten only when they differ;
`--gc` and an upgrade remove each Ruby's directory the store no longer holds
signatures for (DEC-274), and an
editor's peek list reads `String.rb  def downcase(*options)`. Each `def` is
multi-line so its first line is the signature. Code outside a block (the
top-level constants) goes to `Object.rb`; a class is declared once, since one
file cannot hold two blocks. A namespace is assembled from core's classes,
mixins and constants alone — each file with its `def`s blanked, lines kept —
and core's methods are cut out one `def` at a time and extracted when their
name is first asked, as the index's are (`corelib::cut`, DEC-220).

**RSpec's stub** is [`src/tree/rspec.rb`](../src/tree/rspec.rb), served beside
core as `RSpec.rb` and read only when the index declares
`RSpec::Core::ExampleGroup` (DEC-087). It holds what rspec-core wires when a
suite boots: `RSpec.describe` and its kin, `ExampleGroup`'s includes of the
matchers and mocks, its extend of the matcher DSL (DEC-091), and the return types of `expect` and `is_expected`. It
declares no class or module, its edges come after the index's, and its
methods before, so the gems' own definitions win. A method with no return
type takes one from the stub, or from an `.rbi` declaring the same method.

**Gems** come from reading, never from running (DEC-016): `Gemfile.lock`
parsed directly, sources found by convention across `vendor/bundle`,
`$GEM_HOME`, `$GEM_PATH`, rbenv, rvm, asdf, Homebrew and system paths, with
`BUNDLE_PATH` first. Each gem is its own checkout rooted at its unpacked
directory — which already encodes `name-version` — so two projects resolving
the same version share one index and the second pays nothing (DEC-017). Only
`lib/` is walked. A `GIT` gem is at its locked revision's checkout,
`bundler/gems/<repo>-<sha12>/`, in the directory of its own gemspec, so a
monorepo's gems are separate checkouts nested in one clone (DEC-150). A
`PATH` gem inside the checkout is part of it; one outside is reported, not
indexed.

**No `Gemfile.lock`** — most gems commit none — and the list is what the
checkout's gemspecs and Gemfile declare (`add_dependency`,
`add_development_dependency`, `gem`, read with Prism), each at the highest
installed release that meets its requirements, plus the runtime
dependencies each installed gem's own gemspec names, to closure — every
requirement on a name binding its pick (DEC-151), and installed meaning
installed for one Ruby: the one `.ruby-version` names, else `$GEM_HOME`'s,
else the `ruby` on `$PATH` (DEC-152). The files the Gemfile
`eval_gemfile`s declare gems too, when their path is a literal or the
`__dir__`/`__FILE__` idiom; any other eval is listed in `gems.unread_evals`
(DEC-847, DEC-876). A gem from a path, or for another platform, is left
out; a git gem with no checkout is indexed at its installed release and
listed in `gems.unlocated` (DEC-879); the checkout's own gemspecs are the
checkout. `gems.resolved_from` says which list it was:
`lockfile` or `declared` (DEC-134).

**A gem version outlives the projects that used it** unless collected, because
it still maps its own blobs and so is never an orphan. `trekr --gc` removes the
checkouts no future index could reach — a gem on disk that no surviving repo's
bundle names, a repo or gem whose root is gone — spares anything an index saw
within `--older-than` (default 7 days), and then deletes only the blobs no
remaining checkout maps — and the versions no checkout has mapped for longer
than the retention (`loose_blob`, below), but never one unmapped within the
hour, since a query may still be reading it. `checkout.kind` says which rule applies, and a gem's
`indexed_at` moves every time a bundle names it, inside the index's own
transaction. Collecting is safe because it is undone by the next index: a
lockfile naming a gem the store lacks indexes it, collected or never seen
(DEC-049).

**A version of a file nothing maps is kept for the retention, then
collected** (DEC-651). A write that unmaps a blob — an edit or branch switch
an index or the editor's save records, a `--drop` — stamps it in
`loose_blob` with when, unless another file still maps it; a write that maps
it again (the switch back) clears the stamp, and the facts are reused. A
query's draft is stamped as it is recorded. Past the retention — 14 days,
or `TREKR_RETENTION` (an age, `0`, or `never`) — the
background cleanup collects it in batches of 100 per write transaction, and
`--gc` with the rest. A blob an older trekr unmapped has no stamp; each
background pass and `--gc` stamp every such blob as of then — once the
counts show one — so an upgrade, or an older editor's server still writing
the store, loses nothing that day.

**The store cleans up after itself** (DEC-650, [`cleanup.rs`](../src/cleanup.rs)).
After an index pass, trekr measures what the store could give back — free
pages inside the file, and tree snapshots no checkout's current key names —
at most every two hours (`cleanup checked` in `meta`; a new store is stamped
at creation, a rebuild drops the stamp, so what an upgrade leaves is looked
at by the first index after it). When that is at least 32 MB and a quarter
of the file — or a version has gone unmapped past the retention, or the
store's unmapped versions are not yet stamped — the index claims the pass, starts a detached `trekr --cleanup
STORE` naming the store it wrote (a side store, beside a newer trekr's), and
exits: a query
waiting on the index waits for nothing more. That process skips a store a
first index is filling or another writer holds past the 5 s wait, removes
the stale snapshots, collects the versions no checkout has mapped for the
retention (never a checkout: that stays `--gc`'s, on its `--older-than`), and
hands the free pages back when they alone pass the same threshold: a chunk
of 1,024 pages per short write transaction on a store in incremental
auto-vacuum mode — every new store — and by one full rewrite on an older
store, which switches it (the copy in a temporary file, the disks holding the
live pages twice). It also builds any fact-table index the schema gained
since the store was laid down (`body_call_blob`), which `--gc` does first
too. `--status` reports it as `storage`. A `--gc` that frees pages hands
them back itself, before it reports, once the file's free pages come to
32 MB — the quarter-of-the-file rule aside, since the user asked
(DEC-878).

A gem the lockfile names and disk does not have is **reported**, in the text
output and as `gems.missing` in `--json`; a git or path gem that was not
indexed, as `gems.unlocated`, with the reason. It is a hole in every answer that
would have come from it, and a silent hole is indistinguishable from a method
that does not exist.

Gems are looked for in the project's own directories, then the directories of
the Ruby the checkout runs on (the stdlib's, below), then every other Ruby's;
one found only in another Ruby's is `gems.other_ruby` (DEC-291).

**The stdlib** of the Ruby the checkout runs on is a checkout of its own,
kind `stdlib`, rooted at `<prefix>/lib/ruby/<abi>` and shared by every app on
that Ruby as a gem version is (DEC-180). The Ruby is chosen as a lockfile-less
checkout's gems are (DEC-152): the version `.ruby-version` or the Gemfile
names, matched to an rvm, rbenv, asdf or Homebrew install (for a patch
that is not installed, the highest installed of its minor, DEC-610); the Ruby
`$GEM_HOME` belongs to; the `ruby` on `$PATH`; the only Ruby installed,
when there is one (DEC-242). A checkout that names no Ruby runs on one
too. Tooling nobody calls from an app is left out —
bundler's and rubygems' internals (`bundler.rb` and `Gem::Version`'s files
stay), irb, rdoc, reline, did_you_mean, error_highlight, syntax_suggest,
prism, the VM's compiler — and so are files that define methods on every
object only when an app opts in (`json/add/*`, `psych/y.rb`,
`objspace/trace.rb`) or at all (`un.rb`, `mkmf.rb`): the list is
`gems::stdlib::SKIPPED`. Ruby 3.4's is 179 of 981 files.

Part of the stdlib belongs to default gems — json 2.9.1 is `json.rb` and
`json/**` — and an app may bundle its own copy of one. The index reads each
default gem's `s.files` from the gemspec rubygems wrote for it into
`default_gem`, and records each bundled gem's name in `gem_use`. The tree
hides, per app, the stdlib files of every default gem that app bundles by
name (`Store::tree_roots`), so it sees one `JSON`: its own. Deciding it at
tree time from the app's own `gem_use` is what keeps it independent of which
app indexed the stdlib, or indexed last. A lockfile naming a default gem at
the version the stdlib ships finds it there (`gems.from_stdlib`).

Much of the stdlib is C with a Ruby half: `pathname.rb` loads
`pathname.so`, and `Pathname#exist?` is in no Ruby file. Indexing lists the
compiled extensions beside `rbconfig.rb` and records in `compiled` each Ruby
file of an extension's family — it loads the extension, lives under its
directory, or loads a loader that does (DEC-181). `Store::dynamic_markers`
gives every class such a file opens a `compiled extension <feature>` marker,
so a name its Ruby lacks hedges as DEC-130's markers do; a class core
declares is never marked. And a stdlib method the core stub also writes
(`Set#size`) takes the stub's return type while keeping the stdlib's
location (DEC-182).

What the stdlib's source cannot say comes from the same rbs gem's
signatures for the libraries the stdlib has — an rbs library whose file
`require` loads is indexed, or whose compiled extension is there, which makes
a library written only in C (`stringio`) compiled whole (DEC-262) — written
with core's at index time into two more
stubs, read only when the checkout's stdlib is indexed (DEC-220, DEC-240).
The *stdlib* stub declares the compiled half — `Pathname#read`,
`Digest::Class.hexdigest`, and every class no Ruby file declares
(`Digest::SHA256`) — served one file per top-level owner as
`<core>/<rbs>/stdlib/Pathname.rb`; its methods are declarations
(`defined_via: rbs`) and sit before the index's, so a reopening answers with
its own. The *sigs* stub is never a location: it lends each Ruby method RBS
types its `sig`, as the core stub does `Set`'s.

Which is which is inferred from the index's facts, with no Ruby run: a
method the stdlib's Ruby defines lends; one it does not is compiled when its
library has a file a compiled extension backs (DEC-181), unless a file the
index leaves out defines it with `def` (`json/add/`'s `Time#to_json`), or a
Ruby maker on its class spells its shape (`Ripper::SexpBuilder`'s `on_*`).
A method of a library with no extension, which its Ruby does not define, is
made at runtime or not at all, and gets nothing. A stub class is written
only where no Ruby file declares it and its library compiles, and a stub
method counts only on an owner the tree knows, so another Ruby missing a
library gains nothing from it. Owners are read from a tree of the stdlib
alone (`Tree::alone`), so `class << Time` inside `class Time` is `Time`'s.

The layering is core → stdlib → gems → checkout, so a gem may reopen core
and the stdlib and the checkout may reopen a gem, which is what Rails
actually does: Ruby loads the bundle before the app. Each layer is placed by
kind, not insert order (`Roots::layer`) — an app is indexed before its gems,
and a gem may be indexed before the stdlib — and gems keep insert order among
themselves (DEC-210).

**The resident front holds the tree.** `Tree::build(store, root)` is the whole
seam: it takes a store and a checkout root and returns a value with no borrowed
state and no background work. `--lsp` holds one per checkout, answers from it,
and rebuilds when the surface key of the checkout or of any gem it uses moves — see [LSP front](#lsp-front).
Both it and every CLI query map the same snapshot file, so the namespace is in
memory once per machine rather than once per process.

### `resolve/refs.rs` — references narrowed by receiver

`rg -w save` finds every `save`. Ruby LSP matches method references by bare
name; Rubydex does not attribute method calls at all. What makes an answer
useful is knowing which of those sites can reach *this* method, and the ladder
already knows.

| tier | meaning | listed? |
|---|---|---|
| **confirmed** | the receiver's type resolves and Ruby's lookup from it lands on the queried method | yes |
| **possible** | the receiver is untyped and nothing rules the site out — ranked by proximity | yes |
| **excluded** | the receiver resolves elsewhere, the arity does not fit, or Ruby refuses the call for the method's visibility | **counted**, and listable with `--include-excluded` |

A receiver typed as `self` or by a bound (a `sig`, a finder, a name) may be
any subclass, so a site whose lookup lands elsewhere is still possible for a
method a subclass defines (DEC-081, DEC-140), or runs from a module a
subclass mixes in (DEC-213).

The queried method is what the owner's own place in its chain finds: its
own definition, or the one it inherits (`resolves_to`, `inherited`). For an
inherited one, a site confirms when its receiver is the owner or below it
and lands there; a class outside the owner's subtree that inherits the same
method is `different_owner`, and a naming-rung guess that only inherits it
is `possible` (DEC-280).

An RSpec predicate matcher in an example (`have_event_count`, `be_visible`)
is a site of the predicate it calls (`has_event_count?`, `visible?`),
marked `called_as` and tiered by its expectation's subject; `be_exist`
calls `exist?` when the subject has it, else `exists?`, and an untyped
subject makes it possible for both (DEC-659).

A `super` site is confirmed when every class that can run it lands on the
queried method, possible when only some do or an ancestor after its owner is
not indexed, and excluded when it lands elsewhere. It is always excluded
against the method it is written in: `super` looks after its own owner.

An owner that does not resolve, or whose whole chain defines no such method,
has no references at all (DEC-073). The answer lists nothing and exits `1`,
and its `hint` names the bare-name query that lists every same-name site.

`Widget#save` and `Widget.save` are different questions. A bare name narrows
nothing, so it keeps the whole-mention view with each call site naming the owner
it reaches.

**A call Ruby refuses for the method's visibility is excluded**
(`private`, DEC-914): on a receiver the evidence types, when the entry its
lookup finds refuses it; and on any receiver, typed or not, when the method
is private (or protected, and `self` there is no kind of its owner) and no
class below its owner re-declares it callable. A receiver a bound types may
be such a subclass. A top-level def keeps DEC-311's rule, now counted here.
`--dead` names the first refused caller of a method it finds unreferenced,
graded `lower`.

**The exclusion count is broken down, because its reasons are not equally
strong** (DEC-021). Only `different_owner` is positive evidence. `no_such_method`
is the largest and the weakest: Rails writes `delegate :where, to: :all`, so a
DSL-defined method is absent from the index without being absent from the
program. Behaviour is unchanged — those sites are not listed — but the claim is
split so a caller can see how much of it is inference.

Files are reparsed rather than read from stored call rows. The ladder needs
the file's assignments, which are deliberately not stored (DEC-012), and
reparsing means an edit since the last index is still tiered correctly. The
index's only job here is to say which files are worth opening, so it keeps
a posting list — which names each blob calls, and how often — and no call
site at all (DEC-193).

Each file is parsed and tiered on the pool worker that takes it, against the
one tree they all share (DEC-250), and the files come back in the order they
were listed. What tiering asks the tree per site — what a name's definitions
return, the definitions themselves, a lookup, a class side's chain — is
memoized on the tree, each a function of it once the name is loaded
(DEC-201–203).

Each site is tiered against one `resolve::refs::Target`: the query as
written, its owner resolved, and what the method's `def`s their scope does
not own are defined on (DEC-796). Each front builds it once per question
with `query::refs::target`, reading files its own way (disk, or the editor's
buffers), and both tier by `query::refs::tier` (DEC-855).

### `store/` — SQLite, WAL, no cleverness

Schema in [`src/store/schema.rs`](../src/store/schema.rs); it is the authority
and this table is its summary.

```text
blob(id, oid UNIQUE, lines, parse_errors, surface, namespace, written_by)
  def(blob_id, name, kind, nesting, singleton, visibility, params,
      via, target, target_line, target_col, sig_returns, line, col, end_line)
  ancestry(blob_id, nesting, relation, target, line, col)
  const_ref(blob_id, name, nesting, line, col)
                                            ← by name, and by last segment
                                              where it has a scope
                                              (`const_ref_leaf`, DEC-648, DEC-965)
  call_name(blob_id, name, calls, symbols)  ← which names a blob calls (DEC-193);
                                              keyed by (blob_id, name), no rowid (DEC-923)
  body_call(blob_id, name, nesting, args, line)  ← a body's call on itself (DEC-162)
  loose_blob(blob_id, recorded_at)          ← mapped by no file since
                                              `recorded_at`: collected past
                                              the retention (DEC-651; optional)

checkout(id, root UNIQUE, indexed_at, kind, surface_key, namespace_key,
         map_key, git_state)
  gem_use(checkout_id, gem_root, name)      ← which bundles name which gem;
                                              name NULL for the stdlib
  default_gem(checkout_id, name, version, path)
                                            ← a stdlib's files each default
                                              gem owns (DEC-180)
  compiled(checkout_id, path, feature)      ← a stdlib's partly compiled
                                              files (DEC-181)
  rbs_use(checkout_id, rbs_id)              ← the signatures a stdlib's Ruby
                                              is served (DEC-240)
  file(checkout_id, path, blob_id)          ← the only table naming a path

rbs(id, key UNIQUE, version, dir, core, stdlib, sigs)
                                            ← a Ruby's stubs, one row per
                                              stdlib, rbs gem and reader

upgrade(from_version, at)                   ← a rebuild that dropped an older index
meta(key, value)                            ← `schema_by`: the trekr that built it
                                              (DEC-300; optional, no bump);
                                              `warming <root>`: a first index
                                              still filling it, `pid read of
                                              [own] [start:N]` (DEC-320, 501)
```

**No table under `blob` may mention a path, a checkout, or a repository.**

Two encodings share a column apiece rather than earning a table:

- `nesting` — lexical scopes innermost first, joined by `;`. Ruby constant paths
  are `[A-Za-z0-9_:]`, so the separator cannot occur inside one. The stack is
  stored rather than derived because `module A::B` opens **one** scope, not two,
  and only the stack shows that.
- `params` — `kind:name` pairs joined by `;`, using Ruby's own
  `Method#parameters` vocabulary (`req` `opt` `rest` `post` `keyreq` `key`
  `keyrest` `block` `nokey`). Arity is derivable; a glossary of ours is not
  needed.

`argc` is NULL when a splat makes the count unknowable — an honest absence
rather than a sentinel.

**Writers wait; queries never do** (DEC-066). WAL lets a query read while an
index writes, and the 5 s `busy_timeout` makes a second *writer* wait its turn.
A query path writes only best-effort — the `optimize` on close, a new blob's
facts — and neither waits on the lock: the close drops its timeout to zero,
and a blob's transaction reads first, so SQLite refuses its upgrade to a
write at once. The answer comes from what is committed; a query names the
files it could not read in (`index.busy_files`), and the LSP retries a save's
refresh until it lands. What a query reads of the working tree is never
written to a checkout's map: it is an overlay on that query's connections
(`Store::overlay`, DEC-035) — a copy of the map with the edits applied, in a
file beside the store keyed by what it was made from, attached behind a
temporary view named `file`. The next query builds its tree over that copy
while git checks it still answers (`Store::resume`).

**One schema per store, changed atomically** (DEC-079). A version mismatch is a
drop-and-create inside one `BEGIN IMMEDIATE` that re-reads `user_version` under
the lock, so two processes opening an old store rebuild it once. An index
`write` and a batch are immediate transactions too — they read before they
write and must be able to wait. Every write checks `user_version` inside its
transaction and refuses a store another binary has since rebuilt, so a
long-running process cannot put an old schema's facts into a new one.

**A store trekr can't use is set aside or stepped around, never an error
state** (DEC-300). Opening sorts failures three ways. Damaged (not a database,
malformed, truncated), a rebuild that fails, or a missing table: the file and
its WAL move to `<name>.broken-<time>` (the newest one kept), a fresh store is
built, and one stderr line says where the old one went; the rebuild is recorded
in `upgrade`, so "not indexed" and the editor's refill say why (DEC-275). A
newer trekr's store is never written: this trekr uses `<stem>.v<version>.db`
beside it, and its core files beside that. Busy, disk full and permissions stay
errors. A `<store>.lock` flock, shared while opening and exclusive while
moving, plus an inode re-check, makes exactly one process move a broken file.
The language server checks between messages whether its store was replaced (the
file moved, or its version changed) and reopens, refilling with a background
index rather than answering from, or writing into, a store that isn't its own.

## CLI

Operations are flags, not subcommands (rq's convention), so no word is
reserved and the bare input is free for sugar: a position is `--def`, a name
a card (DEC-036). Every command that prints honors `--json` / `--ndjson`.

Every `path` in a JSON answer is relative to the `root` beside it, the
absolute root of the checkout holding the file — the app, or the gem a
definition lives in; `root` is `null` for Ruby core (DEC-076). Text writes a
path in the asked-about checkout relative to it, and any other absolute with
`~`.

A long answer's rows — `--refs`'s references, a listing's rows — are written
one at a time, each rooted as it goes, rather than built into one JSON value
and rendered to one string first; the bytes are the same (DEC-230). Under
`--ndjson` a row set is one row per line, then a last `{"answer": {…}}` line
holding the rest of the `--json` answer and `rows`, the count (DEC-290).

| command | answers |
|---|---|
| `--index [PATH]` | scan a checkout and store what is new |
| `--status` | the checkout here, its gems counted, the rest counted, and the shared totals; `--all` lists every checkout (DEC-125) |
| `--symbols FILE` | one file's definitions, in source order |
| `--refs NAME` | every mention of a name in this checkout; `Owner#method` narrowed by receiver; `FILE:LINE[:COL]` what is at a position (an example group's member's reads, DEC-490) |
| `--def FILE:LINE:COL` | what is the name here, and where is it defined |
| `--ancestors NAME` | the linearized ancestor chain |
| `Constant`, `Owner#method` | a card: the definition, a method's reference counts by tier, a constant's chain — and a model's table from the schema dump, `table` in JSON (DEC-481) |
| `--drop [PATH]` | forget a checkout's file map, and its overlay copy in `trekr.overlays/` |
| `--gc [--dry-run] [--older-than AGE]` | remove checkouts nothing can reach again, the blobs only they mapped, the versions no checkout has mapped for the retention (DEC-651), tree snapshots no checkout's index names (and the files kept beside them), and every overlay copy (`overlays` in its `--json`); `reclaimed_bytes` is what left the disk. The background cleanup (DEC-650) does the safe part of this on its own |
| `--usage [--days N]` | which commands and editor features get used, by whom, how often empty, how slow (see below) |
| `--dead PATH…` | (or `--dead Gemfile`: the gems it declares) methods, then example groups' members and shared groups, then classes, modules and constants, in scope that nothing appears to use, tiered and graded (see below) |

**`--dead` weighs a definition against the whole checkout** (DEC-038,
DEC-074). Methods (`cli::dead::dead_in`) are tiered by their receiver-narrowed
references, and by where they are written: a method every reference of which
is in a test is `test-only`, as a class is (DEC-652; a test is under a
`spec`, `test` or `tests` directory at the checkout's or a package's root,
`dead_consts::in_tests`); classes, modules and
constants (`cli::dead_consts`, DEC-420) by the `const_ref` rows that
resolve to them through Ruby's lookup, a namespace by what it holds. Around both, readers of what the index does not hold, each
a module of `cli`: the Slim, Jbuilder and Builder views and the
extensionless Ruby scripts (`views`, a Slim view's Ruby read by
`extract/slim.rs`, DEC-846; ERB, Haml and RABL are indexed, DEC-520, DEC-658), names the checkout builds (`built`),
the routes (`routes`), YAML config (`config`), generated files
(`generated`), and for constants the checkout's Ruby, templates and scripts
as text (`dead_consts::named`) and the conventions that find a class by its
name (`dead_consts::ways`, DEC-421). Each is evidence of a way in, never of
a caller: it moves a row to `convention-only` or grades it `lower`, and the
row says which. A test case's public `test_` method is `convention-only`,
run by its test runner (DEC-660), and a module's method whose name is
called on a typed receiver that lacks it is `lower`, since a module mixed
in at runtime may supply it (DEC-661). Last, `entry_points` (DEC-657) marks
a row reached from outside the repo — a library's public API, a routed
action or controller, a job class — and grades it `lower` whatever its
tier, naming the evidence that would settle it. Two fields help a deletion
along: `cascaded_from` names the `clear` candidate whose deletion frees a
`single-caller` row (DEC-680), and `test_sites` lists a `test-only`
method's tests, each with its example and group (DEC-730).

**`--dead Gemfile` weighs the bundle instead** (`cli::dead_gems`,
DEC-670): each gem a Gemfile or gemspec declares (`gems::gemfile` reads
the lines, their groups and `require:`, and the lockfile's dependency
graph) against the checkout's constant references resolved to the gem
that owns them, its literal requires, and calls of methods a gem's own
modules define, then against the config, CI files, symbols and other
gems' requires that load a gem by name. Read at query time from the
stored facts and the gems' own files, so it changes no extraction.
`gems::bundle` holds the bundle's facts (what a manifest declares, its
path gems, an installed gem's spec); the command's `owners` says which gem
owns a constant, method or feature, `scripts` reads the Ruby the index
does not, `texts` the files outside Ruby, and `grade` credits each gem one
evidence channel at a time.

**An example group's members** (`let`, `subject`, a group's `def`) are file
facts the store never sees (DEC-084), so they are weighed by
`resolve::members::reads`, which follows RSpec's runtime lookup over the
files a member can be read from: its own, the bodies of the shared groups
included in its reach, the includers of a top-level shared group's (the
files that call its name), and the helpers `RSpec.configure` mixes into
every group (DEC-490). The reader takes a `members::Files` — the CLI's reads
disk (`query::members::CheckoutFiles`), the LSP's prefers open buffers — so
`--dead`, `--refs FILE:LINE` and Find References ask one function. A member
nothing reads is `unreferenced`, one only overrides answer is `shadowed`
(DEC-491); a shared group nothing includes by name is a row of its own
(DEC-493).

A bare `--refs NAME` is **name-level**: two unrelated `Config` classes both
answer, and so does every `#save` on every receiver. Each row says what sort of
mention it is and, for a call, the owner it resolves to or the shape its
receiver had — disclosure instead of a guess. `--refs Owner#method` is the
narrowed question ([`resolve/refs.rs`](#resolverefsrs--references-narrowed-by-receiver)).

Exit codes keep every verdict apart from every error: `0` an answer, `1`
nothing found, `2` no answer yet (an index that could not finish, DEC-500;
with `--no-index`, `not_indexed` or a miss while `warming`), and sysexits
codes for errors (DEC-067, DEC-080). The table is in
[OUTPUT.md](OUTPUT.md#statuses-and-exit-codes).

**A partial index says so** (DEC-320). A checkout's first index marks it in
`meta` until its gems are in, with how many of the tree's files are read. An
answer meanwhile carries `warming: {read, of, interrupted, hint}`, its
`confidence` scaled by the share read, and makes no certain claim:
`no_such_method` is `residue`, a `--refs` site the receiver would rule out is
`possible`, `--dead` lists nothing, and a miss exits `2`. `--status` carries
the same `warming` on the checkout's row. A mark left by an index that died
is `interrupted`, until the next index. An `--index` that stops part-way —
DEC-139's wait outrun, exit `2`, or a signal, after which it dies of the
signal — reports `status: incomplete` with the mark as it stands, never
exit `0` (DEC-400). In the language server, a child that outwaited the lock
is run again two seconds later, as often as it takes ("waiting for another
trekr writing the index — trying again once it is done"); one killed is run
again once ("index cut short (N of M files read, …) — reading the rest"), then
left partial with a `window/showMessage` saying so. Each end goes out as a
`report` and then the `end`, since VS Code shows no `end` message. Every
surface — progress, hover, the showMessage, every session — reads the store's
mark as of now, counted over the tree (its own files, its gems', its Ruby's);
a mark written before the gems are listed is `own`, and says "files not
counted yet" rather than a count of the checkout alone.

**A first index is written in the order an editor needs it** (DEC-322),
each step its own commit: the files the language server says are open (a
path a line on the child's stdin, as the editor opens them) and up to 256
files their constants most likely live in, and the files their classes
inherit through; the Ruby's stdlib and the gems those files name or inherit
through (DEC-963), with the bundle recorded so gems already on this machine
answer too — the gems are only listed until then, and only those are read
(DEC-330); the Ruby's signatures; whatever was opened meanwhile; the rest of the checkout, one
whole write; the rest of the gems. Parts add to the map
(`Store::write_part`) and the last whole write leaves the store a single
write would have. An `--index` someone runs writes the last two steps as one
transaction, the gems hashed meanwhile, so the fact indexes are built once
(DEC-966); one a query or an editor started commits the checkout first. A
reindex of a whole map is one write, as before. A
file opened while the rest of the checkout is written goes to an early store —
a copy of the store, cloned by file, with that file and its neighbours — which
the language server reads until the index removes it (DEC-332). A process that
needs a file the index has not read — a query, or a language server whose
own index lost the checkout to this one — appends its path to
`trekr.db.hints-<pid>` beside the store, which the index reads as it reads
its stdin; a query whose file went to the early store answers from that
(DEC-512).

`--def` reparses the one file with Prism rather than reading stored spans, so
it answers correctly on a file edited since the last index. What it is asked
of is `query::def::subject`, which Go to Definition asks too, in one order: a
`require` string's file, a template a `render` reaches, then a variable, then a definition, constant or
call, then an unplaced `super` or a symbol that names no method. The fronts
differ only around it: a column names a character, while an editor's caret is
first read onto one (`query::position::caret_reads`, DEC-036 addendum); the
CLI snaps where nothing is written and the editor does not; and each answers
the subject from its own reads. A call is answered by
`query::def::method_answer` in both: the receiver ladder, then a shared
group's includers (DEC-490, DEC-856). A variable is answered from the file's flow
(`extract/vars.rs`, DEC-064) before anything snaps: a local or parameter with
the writes its read can see. An ivar or cvar is answered, in both fronts, with
its writes in every file that opens its class or an ancestor
(`query/variables.rs`); where the class cannot be named or nothing is indexed,
with the file's own, and the answer says so.

Every answer carries `status` (`resolved`, `ambiguous`, `residue`, or why
there is no answer yet) and `confidence`. For
constants that confidence is 1 or 0, and **that is not a hedge**: the ladder
above is Ruby's own algorithm, so within the indexed set a hit is exact rather
than ranked. The uncertainty that does exist is reported as evidence —
`scopes_tried`, `unresolved_ancestors` — rather than smeared into a number that
would look like a measurement (DEC-008). A method call the ladder cannot type is
`residue`, carrying its receiver shape and ranked candidates. A residue's confidence is
how often its first candidate ran, on the gold sets, for residues resting on
the same evidence (DEC-442); the LSP holds the weak ones back from a
definition answer unless the client asks for them (DEC-443).

`$TREKR_DB` overrides the database path (default
`~/.local/share/trekr/trekr.db`); the e2e tests use it for isolation. Beside
the database, `trekr.trees/` holds one tree snapshot per checkout (DEC-065) — a
cache: deleting it costs each checkout one rebuild.

### Usage counts

`src/usage/` counts every use of the engine so features can be kept, cut or
improved on evidence (DEC-063). Two tables, in their own file
(`trekr.usage.db` beside the store, `$TREKR_USAGE` to move it or `off`):

```text
usage_daily(day, surface, feature, flags, origin, outcome, latency, cold, version, count)
  PRIMARY KEY (every column but count), WITHOUT ROWID
usage_answered(<usage_daily's key>, kind, files, count)
  PRIMARY KEY (every column but count), WITHOUT ROWID
```

`usage_daily` keeps the shape older trekrs upsert against, so they go on
counting into a file a newer one has written; `usage_answered` splits a
row's count by what answered it, and `--usage` reads both without changing
either (DEC-932).

- `surface` `cli` | `lsp`. `feature` is the command (`def`, `refs`, `card`,
  `dead`, `index`, …, `invalid` for a call that did not parse) or the LSP
  operation without its `textDocument/` prefix, plus the lifecycle events
  `session`, `resume`, `reload`, `reload-failed`, `retire`, `index`.
- `flags` names the knobs and variants reached for (`json`, `explain`, `bare`,
  `by-name`, `snapped`, `stale`, `require`, `cut`, `gems` for `--dead` on a
  bundle file, `scoped` for `--dead` on less than a whole checkout, `all`
  for `--status --all`, `older-than`, `jobs`, `core` when a definition's
  answer lands in Ruby's own signatures, `tree-built` when the operation had
  to assemble the tree rather than map its snapshot, `holders-built` when
  it built a kept holders index rather than map it, wherever its workers
  did, and `placed-built` when it placed markers rather than map them,
  each counted with the operation that used the build, whichever thread
  ran it; and on a `--dead` row the kinds of candidate it returned,
  `method`, `let`, `subject`, `shared-group`, `constant`), never their
  values (DEC-950). The summary lists the editor's own requests —
  highlight, symbols, links, hover, completion, signature help — apart
  from the ones a person asks for.
- `origin` is rq's caller taxonomy (`claude-code`, `cursor`, `ci`, `human`,
  `piped`); an LSP session with no agent in its environment is labelled by the
  client's `clientInfo.name`.
- `outcome` `hit` | `uncertain` (ambiguous, confidence below 0.5, or residue
  with ranked guesses) | `empty` | `not-indexed` | `cancelled` |
  `error:<kind>`.
- `latency` is a decade bucket (`<1ms` … `10s+`); `cold` marks an LSP
  session's first request, including the first after a hot-reload resume.
- `version` is the counting trekr's, with `+dev` when it ran from a cargo
  `target/` directory; `''` on a row from before it was kept (DEC-860).
- `kind` is the resolver that answered — the answer's `resolved_via`, for
  `--def`, the bare grammar, and the editor's definition and hover, a
  constant's and a variable's included — kept only when it is a known
  `resolved_via` (`other` otherwise), `''` for none (DEC-932).
- `files` is the size of the checkout whose tree answered, a decade of the
  files the store maps in it (`<100` … `100k+`), counted at each tree build;
  `''` for an operation that built none (DEC-932).

No query text, path, or repository name is stored. The CLI counts in `run()`
after the command's output is written; the LSP after the response is sent.
Rows older than 90 days are pruned on write. `--usage` folds the rows into one
line per feature, then the flags and the versions counted; `--json`/`--ndjson`
emit the rows themselves. A call rejected before any work — `error:usage`,
`error:not_found`, `error:not_a_repo`, the failures that exit 64 or 66 — is a
column of its own, outside the uses, their latency and their flags, so a
caller misfiring at volume cannot pass for demand (DEC-931).

## LSP front

`trekr --lsp` (`src/serve/`) is a resident front over the same store: the CLI's
answers in LSP's clothing, plus what only a resident process can do cheaply.
The editor owns its lifetime. When its binary is replaced, the server becomes
the new binary in place (DEC-050).

| module | owns |
|---|---|
| `mod.rs` | the loop: initialize, dispatch, shutdown/exit, error codes, idle warm-up, answers rewritten into the client's path spelling |
| `wire.rs` | stdio framing, read leniently (DEC-810): stdin read on the loop's own thread from the raw descriptor (no hidden read-ahead), stdout written by a thread; a header section past 8 KiB or a `Content-Length` past 256 MiB is refused as bad framing (DEC-864) |
| `inbox.rs` | reading the wire ahead, so `$/cancelRequest` is seen before the request it withdraws is reached, and mid-scan |
| `state.rs` | per-checkout trees, mapped from their snapshots and reloaded when the tree key — checkout and gems — moves; completion listings; documents — the editor's copy, or a disk read revalidated by mtime+length, the 64 asked for last kept (DEC-939) |
| `handlers.rs` | the nine agent operations, syntax diagnostics, `require` strings as links |
| `highlight.rs` | highlight on a method or a constant: its mentions in the file that the references rules confirm, inside a time budget, else `null` for the editor's word match (DEC-933, DEC-934) |
| `gather.rs` | how much of a references answer is kept, in what order, and what is said about the rest (DEC-056) |
| `variables.rs` | a variable under the cursor: definition, references, highlight, hover; an ivar's class files (`query::variables`, which `--refs FILE:LINE:COL` shares), read when asked (DEC-064) |
| `doc.rs` | a definition's doc comment and its signature as written, read from its file when asked (DEC-052) |
| `schema.rs` | a model's table and a column's facts for a hover, read from the schema dump when asked (DEC-481) |
| `complete.rs` | completion (DEC-040), offering after an explicit receiver what the visibility Ruby meets allows (DEC-915), and the chosen item's doc on resolve (DEC-052) |
| `arguments.rs` | the call whose argument list the cursor is in: the keywords it still takes (completion) and signature help (DEC-895) |
| `fresh.rs` | refresh-on-save and spawning the background `--index` child (DEC-039); the child's side is `src/background.rs` |
| `convert.rs` | UTF-16 ↔ byte columns, spans, a per-file line index |
| `reload.rs` | hot reload: the launch-path stamp, probing the new build, the handoff file, the exec |
| `miss.rs` | a click that came back empty, written to the log (DEC-083); `src/log/misses.rs` reads it back |
| `wait.rs` | a request whose answer waits for the checkout's index, parked off the loop, then answered or refused (DEC-811) |

**A view template is a document like a Ruby file** (DEC-520): its facts,
variables, requires and syntax errors are read from its Ruby (an ERB
template's tags or a Haml template's scripts, blanked around at the same
byte offsets) while its own
text converts columns, a layout's `yield` is no syntax error, and
definition on a `render`'s name opens the template it names (DEC-524).

**Mapping ranked answers onto LSP**, which has no confidence field:

- `definition` returns the resolved site(s). What a residue returns is
  `initializationOptions.unresolved` (VS Code: `trekr.unresolved`, DEC-443):
  `confident`, the default, its ranked candidates — up to five, a peek list —
  when the first's confidence is at least 0.5 and nothing otherwise; `peek`
  the candidates always; `best` the first only; `none` nothing. Any other
  value is `confident`, and the server logs a `setting_invalid` event once.
  A held-back guess logs its `miss` with that mode's reason. `hover` at the
  same position says, in words, that the call is unresolved.
- `references` orders confirmed before possible and drops excluded — the order
  is the disclosure. On a class or constant it resolves every written constant
  and keeps those that land on the same FQN. It is bounded; see below.
- `incomingCalls` reports only the confirmed tier; its items are the calling
  methods, so the hierarchy can be walked.

**References are bounded, and say so** (DEC-056). A common name in a
monorepo has hundreds of thousands of call sites; nobody reads them in an
editor, and an agent's context cannot hold them. An answer keeps at most
`initializationOptions.referenceLimit` references (default 1000), and when
that leaves anything out the server sends one `window/showMessage` —
"showing 1,000 of 5,450 references to reload, confirmed callers first. For
all of them: `trekr --refs 'Topic#reload'`" — and logs a `references` event
with what was shown, found and read. What is kept depends on how it is asked:

| request | files read | kept |
|---|---|---|
| a method whose owner is known | all that call the name, unless `limit` confirmed callers are in hand first | the best `limit` by evidence: confirmed, then possible by proximity |
| a name whose receiver never resolved | page by page from the index, until `limit` are found | those, ordered by evidence |
| a method whose owner is known, with a `partialResultToken` | nearest the definition first, until `limit` are found | streamed as `$/progress` batches, one per chunk of files read — the definition first, each batch ordered by evidence; the response is `[]` |

The bare name stops early because its "confirmed" means a typed receiver that
finds *some* method of that name, so a full scan to promote those would buy
nothing about the method asked after. Its files come from
`Store::files_calling_page` rather than `files_calling`: listing every file
that calls `to` means reading every call of it (2.5 million rows at thirty
times discourse) before the first file is opened, and the answer needs a few
thousand. The page query's plan is pinned, because with `sqlite_stat4` saying
the name is everywhere the bundled SQLite otherwise walks every file of the
checkout and sorts their calls — 0.7 s a page at ten times discourse.

A stream stops early because it cannot take back what it sent. Its files are
read nearest the definition first (its own file, its directory, outward), so
the prefix comes from the code most likely to be about the method. Neither
early stop is ranked across the whole checkout, and the message says so:
"nearest the definition first", never "confirmed callers first".

A streamed scan checks for `$/cancelRequest` before each batch as well as
before each chunk, so a withdrawn request sends nothing further.

Neither VS Code's language client (`vscode-languageclient` 9) nor Claude
Code's LSP tool sends a `partialResultToken` for references, so the unstreamed
path is the one editors take today. Claude Code shows no `window/showMessage`
either: an agent sees a list of exactly `referenceLimit` locations and no
note that it was cut.

**While a first index fills the store** (DEC-320) a hover ends "trekr is
still indexing this checkout (N of M files read, counting its gems and Ruby's), so this answer may change",
completion is `isIncomplete`, and a definition says once, as a
`window/showMessage`, that it answers from what is read so far (DEC-331).

**No empty answer stands in for "not indexed yet"** (DEC-811, `wait.rs`).
This is the CLI's rule (DEC-500), over LSP.

- **What waits.** References, implementation, incoming calls and workspace
  symbols wait for the whole index. Definition, declaration and the call
  hierarchy's prepare and outgoing calls wait for the checkout's first
  part, and after it only when they found nothing.
- **What doesn't.** An empty answer no index would change (no name at the
  caret, an unreadable file) goes out at once. So does a local variable's
  definition and references, read from the file alone (DEC-865).
- **How it waits.** A waiting request is parked, not served: the loop keeps
  answering other requests, `$/cancelRequest` and `shutdown`. A parked
  position is tried again each time the index commits; a whole-checkout
  question only once the index is whole, or never will be (DEC-867).
- **How it ends.** When the index ends, the request is answered. After
  30 s, at shutdown, or at once when this session indexes nothing, it is
  refused with `RequestFailed` (-32803) and a message saying how far the
  index has got. If its document changed meanwhile (the editor's version,
  or the disk's mtime and length), it is refused `ContentModified`
  (-32801), since its position names text the client no longer shows
  (DEC-866).

**Hover is for a person reading code** (DEC-052), so it shows what the
definition is and leaves out how it was found:

````text
```ruby
def ActiveRecord::Associations::ClassMethods#has_many(name, scope = nil, **options, &extension)
```
_caveat, only when the answer is a guess_
first paragraph of the doc comment · **Deprecated** / **Returns** from YARD
Defined in [`lib/active_record/associations.rb:1302`](file://…#L1302) · gem `activerecord-8.0.5.1`
````

The signature is the definition's own text after its name — parameters with
their defaults, a class's `< Parent`, a constant's value — under the FQN the
tree settled on. `status`, `confidence` and `resolved_via` stay in `--json`,
where a caller branches on them; in a hover they are noise. What replaces
them is a sentence, and only when it matters: `Best guess — … 3 other
definitions of save exist` for an ambiguous pick, `receiver type unknown — 7
possible definitions: …` for residue. Never a number.

The doc is **read when asked, not indexed**. The site the tree returns names a
file and a line; the session reads that file (the editor's buffer if open, else
disk, cached while its mtime and length hold) and walks up from the definition
over the contiguous comment block. The reader is `doc::doc_above`, a pure
function of text and line. A blank line ends the block; a Sorbet `sig` between
comment and `def` is stepped over; a bare `private` is not, since a comment
above it heads a section. Magic comments, tool directives (`rubocop:`,
`:call-seq:`, rbs-inline's `#:`) and RDoc's `#--`…`#++` are dropped, and
`:nodoc:` means no doc. The summary is the first paragraph, capped at six lines
and 400 bytes; of YARD's tags only `@return` and `@deprecated` are kept, because
the signature already shows the parameters.

A file edited since it was indexed moves its definitions. The definition is
found at the indexed line, or else as the one definition of that name, kind and
scope in the file as it is now. If neither holds the hover shows no doc at all:
a comment attached to the wrong definition is worse than none.

**A model's hover shows its table** (DEC-481), ruby-lsp-rails' schema hover
without a running app: on the class's name or any reference to it, a table
of its columns — type as the dump spells it, null, default, the primary key
first — capped at twenty rows with "and N more", then its indexes, headed by
the table's name linked to its line in the dump. The table is worked out as
Rails' `compute_table_name` does (`schema/model.rs`): a `self.table_name`, a
namespace's `def self.table_name_prefix`, a model namespace's singular table
(`Post::Comment` → `post_comments`), and for a single-table-inheritance
subclass its base class's table, which the hover says it shares. An abstract
class (`self.abstract_class = true`, `primary_abstract_class`, or
`ApplicationRecord`) says it has none, and a table the dump lacks is said too.
The dump is the nearest `db/` above the model's file, so an engine's model
reads its engine's schema. A column's attribute method — `post.title`, `title`
in the model, the column in `schema.rb` — shows the column instead of
"Declared by `schema`": `` Column `posts.title`: `string`, not null, default
`""`, indexed ``, linked to its line. Null, default and indexes are read when
asked, like a doc comment, and never stored.

`completionItem/resolve` shows the same doc and signature for the one item
selected. The list itself carries none: it can be hundreds of items, and reading
a file per item would stall every keystroke. `workspace/symbol` shows none for
the same reason.

**A `require` string is a path** (DEC-053). `definition`, `hover` and
`documentLink` on the string literal of a `require`, `require_relative`,
`load` or `autoload` answer with the file it loads, opened at its top. The
whole literal is the origin, wherever the cursor is in it — a
`LocationLink`'s `originSelectionRange` when the client takes links — because
Ruby resolves the whole string and a directory is not a location.
`definition` asks it through `query::def::subject`, so `--def` in the string
answers the same file.

`query/require.rs` is two pure functions and one that reads the disk.
`requires_in` parses a file with Prism and returns each call whose path is a
literal, or a literal in disguise (`File.expand_path("x", __dir__)`,
`File.join(__dir__, "x")`, `File.dirname(__FILE__) + "/x"`, `"#{__dir__}/x"`,
`Rails.root.join("x")`), cached on the document per edit. `resolve` follows
one the way Ruby would, given the directories and a file-exists test.
`LoadPath::for_checkout` builds the load path, in order:

0. for a file inside a path gem, that gem's own `test/` and `spec/`, as its
   own runner puts them (`cd activerecord && bin/test`): `require
   "cases/helper"` in rails' `activerecord/test` is that gem's helper, and
   no other file sees them;
1. the checkout's `lib/`, `spec/`, `test/` — rspec-core and `rails test` add
   the last two, which is where `rails_helper` lives;
2. its path gems' `lib/`, from `Gemfile.lock`'s `PATH` sections;
3. each gem the bundle resolves (`Store::gems_used`), its `lib/`;
4. the standard library the index chose (DEC-180), and its arch directory;
   when it indexed none, the one the gems were installed into — beside the
   gem for rbenv, asdf, Homebrew and system Rubies, under `.rvm/rubies` for
   rvm. A `vendor/bundle` names no Ruby and gets none.

Per directory, `x.rb` then the compiled `x`, as `rb_find_file_ext` does. A
compiled extension first on the path is named in the hover and is no
definition. Several matches are all returned in path order, since the order
among gems here is not bundler's — except the stdlib's copy once a gem
or a path gem ahead of it matched: the stdlib is last on any load path, so
a bundled `json` or `erb` is the one Ruby loads. A path gem is one whose
directory holds a `.gemspec`, as Bundler finds it. A checkout directory's
copy does not hide it, since `lib/`, `test/` and `spec/` are only guessed
to be on the path. `documentLink` links only a string with
exactly one file behind it; the others are left to `definition`'s peek list.

The session keeps each checkout's load path until its `gems_used` changes.
Gem and stdlib directories are listed once, so a lookup stats only the few
that hold the path's first component; the checkout's own directories are stat'ed each
time, because they change. On discourse (308 directories) the build is
8.6 ms, a warm `documentLink` over 70 requires 0.4–0.6 ms, and `definition` on
one 0.1–0.26 ms.

**A variable is answered from the file, not the index** (DEC-064).
`definition`, `references`, `documentHighlight` and `hover` on a local,
parameter, `@ivar` or `@@cvar` are answered before anything else is tried.
Nothing is stored; `extract::vars::analyze`, pure over one file's bytes, walks a file's Prism tree once per edit,
cached on the document like its facts.

- **A local** goes to the writes its value can come from. Prism already says
  which names are locals and how many block scopes up each lives (`depth`);
  the walk adds flow. A write replaces what reaches; each branch of an
  `if`/`unless`/`case`/`&&`/`||` starts from the same state and the branches'
  results are merged; `||=` keeps the old value as a possibility and `+=`
  does not; a `rescue` sees every write its body made; `def`, `class` and
  `module` start empty. A loop body (`while`, `for`, any block) may run again,
  so it is walked twice: the first pass records which writes each body holds,
  and the second lets a read at its top see a write at its bottom. Every
  binding form is a write — parameters of every shape, `|a, (b, c); d|`,
  `in {x:}`, `=> x`, named captures, `rescue => e`, `for x in`, `a, b = …`.
  A write under the cursor is its own definition. References and highlight
  are every mention in the same scope.
- **An ivar** goes to every write in its class and the class's ancestors:
  `@x =`, op-assigns, multi-assign targets, `attr_writer`/`attr_accessor`
  (symbol or string), and `instance_variable_set(:@x, …)` on `self`.
  `initialize` first, then by file and line. Which object it lives on is
  what `self` is where it is written: in an instance method, a `define_method`
  block, a callback's or a test's it is the instance's, found through
  `Tree::ancestors`; in a class body, a `def self.x` or `class << self` it is
  the class object's, found in that class's own files only; in a
  `Struct.new do` or `class_methods do` block it is the class or module the
  block makes or opens (DEC-898). `Tree::sites` names the files — reopened
  classes included, gems and core left out, at most 64 — and each is parsed
  when asked; a mention counts when `Tree::scope_fqn` places its written
  nesting on the chain. With no checkout, no nesting, or a class the tree
  does not know, only the file at hand is searched. Nothing is guessed from
  outside the chain: a module's ivar set only by the classes that include it
  has no definition. `@@x` follows the same rules, shared by the class and
  its instances.
- **Highlight** is the file's own mentions, writes marked as writes; for an
  ivar the written nesting and `self` must match, which needs no index.
- **Hover** is one line: ``local `total` · assigned at line 12 (and 1
  more)``, ``ivar `@name` · set in `initialize` (and 1 more)``.

Globals are not answered. On discourse (release build, other work on the
machine) definition, highlight, hover and references on a variable take
0.1–0.8 ms median. The first ivar question about a class reads its files,
up to 11 ms (`TopicQuery`), on top of the tree the session builds once for
every operation. Analysing the largest file, an 8,706-line spec, takes 6 ms,
half of it Prism's parse.

**Highlight on a method or a constant is Find References' rule, in one
file** (DEC-933, DEC-934).
With no variable under the caret, `serve/highlight.rs` asks about the method
Find References would (`asked_method`) and tiers each call in the file's
cached facts that names it: the confirmed ones are reads, the method's `def`s
in the file writes, possible calls unmarked. A constant is placed as Find
References places it, against the file's own constant mentions, its
definitions there writes. The answer is `null`, which VS
Code turns into its own word match where `[]` would blank it, whenever it
would not mark the caret's own name, the caret's call is not confirmed, the
method has no known owner, it is an example group's member or `new`, the
call's `self` is unsettled by a block, a constant does not resolve, the index is
still filling, or the answer runs past 5 ms (consulted after the first 16
mentions). Warm, on discourse's and rails' largest files: 0.2–0.8 ms median,
0.6–2.9 ms p90. Each mark spans exactly the name written there; what cannot be
spanned that way is dropped.

**What reflects unsaved edits:** the open file's own facts (outline, position
lookup, diagnostics, completion) and every file scan (`references`,
`incomingCalls`) — open buffers overlay disk. **What does not:** the tree,
which is assembled from the index as of the last save. A method added but not
saved is not yet visible from *other* files; saving moves the index
(`Store::refresh_file`) and the tree follows. Opening a file does the same
with what is on disk, so one made or changed where no watcher saw (an
untracked file created after the index) answers from its own classes. Both
write only a file the index walk would list (`scan::admits`), under the path
it lists it by — composed (NFC) on macOS, whatever the name on disk: an ignored copy
opened in `vendor/` or `tmp/` would otherwise answer for the checkout. git
is asked on a thread (`scan::Admission`); an open or save waits for it at
most a request's `ASIDE` (400 ms); while another file's answer is still
out, the opens and saves that ask share `BESIDE` (100 ms) between them, so
a git that answers at once still lands with its open while files opened
together behind a slow one do not queue a wait each; a slower
answer lands at the next retry. Until git says, the file is not written; past 10 s git is taken as
hung, stopped, and the log says so (`refresh_skipped`) — the next save asks
again. A save that meets another
process writing the index — a background `--index` child — is not dropped:
it is retried every 250 ms until it lands, answers meanwhile coming from what
is committed (DEC-066). The child scanned before the save, so its own write
would not carry the edit. A file git has yet to place waits in the same
retry list.

**Threads.** Requests are answered on one thread. Two things leave it: a
file scan's reading, parsing and tiering fan out on rayon against the
shared tree (DEC-250), each chunk handed back in file order so the stream
and the cap (DEC-056) are as they were (DEC-264); and completion's member
listing is built by a worker on its own connection and tree, which hands back
only the listing (DEC-044). The listing streams every method row past the
tree rather than loading them into it (DEC-045), so the session's tree stays
demand-loaded. While a first index fills the store, a tree built from it
keeps answering while its successor is built on another thread, and a
request waits at most 400 ms for that, or for completion's listing — then
answers from what it has, said to be partial or incomplete (DEC-323). The
first definition, references or implementation asked meanwhile in a
checkout says so once, as a `window/showMessage` (DEC-331): those answers
have no field for it. Whether a tree is current is its stamp, read again only when
the store's `data_version` has moved — another connection committed — or
the server wrote itself (DEC-333).
Background indexing is a child process, not a thread (DEC-039).
Its stdin is a pipe the server writes open files to, which a first index
reads ahead of the rest (DEC-322).
The child is spawned with `TREKR_BACKGROUND=1` and lowers itself before it
starts a thread — nice +10 — and logs what the kernel then holds as
`index_priority`. The child does it rather than the spawn, so a hand-run
`trekr --index` stays at full speed. Disk I/O keeps the default tier: the
index writes under SQLite's write lock, and a lowered tier stretches both
the index and the lock a save waits on (DEC-062).

**Hot reload** (DEC-050). The loop stats the file it was launched as (argv[0],
through symlinks) at every quiet moment, and every 2 s when idle. When that
file changes, the loop waits for a moment with nothing unanswered and no index
child running. It then probes the new build (`TREKR_LSP_PROBE`) and writes a
`0600` handoff. The handoff holds the `initialize` params, the client's
registrations, the editor's buffers, and any partly read message. The loop
flushes its output and `exec`s the new build with `TREKR_LSP_RESUME` pointing
at the handoff. The pid and pipes survive, so the new build resumes without a
handshake. If the new build does not run, the old one keeps serving. If it
runs but cannot resume, the server retires (exits) so the client restarts it.
The log records `reload`, `resume`, `reload_failed` and `retire`.

## Extending: a framework DSL, a template language, an LSP feature

Ruby knowledge lands in six places. The first three change what is stored or
assembled, so every front sees them; the last three are rules read at query
time, and two of them only by some fronts:

1. **A stub** (`src/tree/*.rb`): what a framework's methods return or define.
2. **The macro table** (`src/extract/macros.rs`): a macro that creates methods.
3. **The extractor** (`src/extract/mod.rs`): a shape neither above expresses.
4. **Resolve's rule tables** (`src/resolve/`): which block runs with another
   `self` (`evaluates_its_block`, `keeps_self`,
   `runs_its_block_on_an_instance`), the methods Ruby calls by protocol
   (`refs::protocol_hook`), RSpec's vocabulary (`members.rs`).
5. **Library conventions** (`src/cli/conventions.rs`,
   `src/cli/dead_consts/ways.rs`): what a library calls by name — a Thor
   command, a Pundit policy. Only `--dead` reads them; `--refs` and the editor
   do not. Routes (`src/query/routes.rs`) sit beneath both fronts: `--dead`
   reads the actions they reach, and a definition the helpers they name
   (DEC-902).
6. **Templates** (`src/tree/views.rs`): which `self` a template runs on.

Pick the earliest that can say it: a fact every front sees beats a rule one
front applies, and `tests/layers.rs` refuses the language server a module
under `cli/`.

**A framework DSL**, in this order, stopping at the first step that covers it:

1. **A stub**: Ruby the tree reads as if a gem had written it
   (`src/tree/rspec.rb`, `src/tree/activerecord.rb`). It covers what the
   framework's methods return or define. It needs no extractor change and no
   store version.
2. **A row in the macro table** (`src/extract/macros.rs`). It maps a macro
   name and its literal argument to the methods it creates (DEC-021). It
   changes extraction, so it bumps `schema::VERSION`, and the extraction
   golden says so.
3. **Extractor code** (`src/extract/mod.rs`), last, for a shape neither of
   the above can express: an `on_load` block, an RSpec group. A method
   that runs its block with another `self`, or sends a name it is handed,
   is a row in `src/core/ruby.rs`, which extraction and resolution both
   read (DEC-645). A module the
   extractor makes that no code declares goes in `core::synthetic`, so
   `--dead` does not list it.

**A template language** is a `scan::Reader` variant. `Reader::of` names it
by path. Every `match` on it then has to say how the language is read:
`extract_file`, `ruby_source`, `schema::tables_in` and `ViewTemplate::of`.
`scan::is_indexed` has to include it. The index and the language server
read a file through the same functions, so neither can read a template the
other does not. A template that runs on a view context is a `ViewTemplate`;
one that runs on the class a Ruby file beside it declares (a ViewComponent)
is named by `Tree::sidecar_class`, which is asked first (DEC-644).

**An LSP feature** is a capability in `serve::capabilities`, plus a `route`
arm that calls its handler. If the CLI asks the same question, the answer
goes in `query/` and both fronts call it. The testbed's `hover` lines and
its position `refs` lines run against a real `--lsp` session, so when a
case's answer reaches the editor, add one of those lines.

## Measurements

2026-09-27, Apple M2 (8 cores), release build at 4b035da (the tree snapshot's
rows: the `snapshot` branch on 51052fe), warm page cache, on
a machine shared with other work (load 3–4). Reproduce with `make bench`. Cold
time is a single run — a second one is by definition not cold; everything else
is a median of five. Run-to-run variance is about 20 %, so these are two
significant figures at best and are quoted that way.

| corpus | files | cold | no-op reindex | defs | const refs | call sites | DB |
|---|---:|---:|---:|---:|---:|---:|---:|
| rails | 3,307 | 1.9 s | **36 ms** | 65,279 | 91,170 | 352,656 | 65 MB |
| discourse | 11,301 | 8.0 s | **80 ms** | 76,869 | 206,575 | 1,377,499 | 234 MB |
| CRuby | 7,931 | 2.9 s | **67 ms** | 56,843 | 172,117 | 711,531 | 78 MB |
| mastodon | 3,270 | 5.3 s | **33 ms** | 21,615 | 27,157 | 213,576 | 80 MB |
| graph_weaver | 250 | 1.4 s | **24 ms** | 31,508 | 59,288 | 75,333 | 29 MB |

Cold time and DB include the checkout's **gems**, indexed once per machine and
shared: discourse brings 297 of them. DB is what each corpus added to one
shared store, in this order, so a gem an earlier corpus brought is not counted
again. A re-index still parses nothing.

**At monorepo scale.** discourse's Ruby replicated N times, every file wrapped
in its own module so that no two blobs and no two constants are alike —
content addressing would otherwise flatter every number. 30× is 336k files,
the size of the monorepo DEC-035 measured. Single runs, the machine shared.

| | 1× | 10× | 30× |
|---|---:|---:|---:|
| cold `--index` (DEC-057) | 6.3 s | 40 s | 240 s |
| cold `--index`, private memory peak | 100 MB | 180 MB | 390 MB |
| DB | 0.26 GB | 1.5 GB | 4.4 GB |
| no-op `--index` | 0.10 s | 0.78 s | 4.8 s |
| — with git's untracked cache primed and fsmonitor on | | | 0.42 s |
| one-file `--index` | 0.15 s | 0.92 s | 9.4 s |
| `--def` | 0.02 s | 0.03 s | 0.05 s |
| `--def`, private memory peak | 7 MB | 13 MB | 34 MB |
| `--refs Topic#title` | 0.24 s | 1.8 s | 5.1 s |
| LSP first answer | 0.03 s | 0.03 s | 0.07–0.8 s |
| LSP live heap, completion listing (the tree is mapped) | 37 MB | 160 MB | 490 MB |
| tree snapshot on disk | 7.4 MB | 44 MB | 120 MB |

**What the tree snapshot changed** (DEC-060, DEC-065): the same queries, the
binary before it against the one with it, each on its own store, interleaved,
medians of five (1×, 10×) or three (30×) on a machine at load 7–20. Every
output identical.

| | 1× before → after | 10× | 30× |
|---|---:|---:|---:|
| `--def` | 0.22 → 0.02 s | 1.01 → 0.03 s | 3.0 → 0.05 s |
| `--def`, private memory peak | 99 → 7 MB | 467 → 13 MB | 1126 → 34 MB |
| `--ancestors` | 0.21 → 0.01 s | 1.05 → 0.02 s | 3.5 → 0.04 s |
| `--refs Topic#title` | 0.45 → 0.24 s | 2.9 → 1.8 s | 7.5 → 5.1 s |
| LSP first answer | 0.20 → 0.03 s | 1.0 → 0.03 s | 2.9 → 0.07–0.8 s |
| LSP live heap, one server | 82 → 37 MB | 406 → 160 MB | 1011 → 490 MB |
| three servers, live heap together | 245 → 111 MB | 1220 → 482 MB | 3150 → 1595 MB |
| three servers, footprint together | 475 → 170–245 MB | 1590 → 640 MB | 5450 → 2430 MB |

**Since DEC-192–195** (2026-09-28): an index builds the snapshot, a method
edit keeps it, and call sites are a posting list. On 85k distinct real Ruby
files plus 15k variants (DEC-195), one quiet run: cold `--index` 42–44 →
19–21 s, the first `--ancestors` after it 2.4 → 0.03 s, the store 1.5 →
0.6 GB.

Cold time is the noisiest figure here — one run, and CRuby has swung between
2.3 s and 3.9 s across runs on page-cache state alone. Treat it as one
significant figure.

- **A no-op reindex parses nothing** — the property the whole design exists for.
  Its time is the `git` calls and rewriting the file map: of rails' 61 ms
  when last broken down, 40 ms was the three `git` calls (`ls-files -s`
  7 ms, `diff-files` 9 ms, `ls-files -o` 24 ms).
  Rubydex pays 177 ms on rails and 845 ms on GitLab for the same no-op (PLAN
  §8), *and* pays it again on every process boot.
- **A second worktree costs ~0.2 s and zero parses.** A `--shared` clone of
  rails indexes with `parsed: 0` — the facts were already on disk.
- **One edited file costs ~0.15 s on discourse** (2026-09-26), about 60 ms
  of it the scan and 60 ms the write — the edited blob's facts and the commit;
  the 11k-file map is diffed and only its moved rows written (DEC-048). It had crept to
  0.64 s once every index that parsed anything ran a full `ANALYZE` (DEC-042),
  and to 0.27 s before the scan used git's untracked cache (DEC-043).
- **The no-op scan is git's untracked-file walk**, and `git status` skips most
  of it when `core.untrackedCache` is on: discourse no-op 165 → 86 ms, rails
  64 → 41 ms. With the cache off it is the same walk as before (DEC-043).

Fact shape across all three corpora (2.2 M call sites):

| receiver shape | share | what it costs to resolve |
|---|---:|---|
| implicit | 44.6 % | nothing — the enclosing class is the receiver |
| other | 26.1 % | chains, literals, operators — the residue |
| local | 14.3 % | a constructor / identity walk |
| const | 11.4 % | constant resolution |
| ivar | 3.1 % | an assignment walk |
| self | 0.4 % | nothing |

So **56 % of call sites need no inference at all**, and 71 % are reachable by
the first three rungs of the ladder. (rwr measured implicit self at 53–66 %;
the gap is a counting difference — this figure includes operator calls, which
inflate `other`.)

Sorbet `sig` extraction is exercised at scale on `graph_weaver`: 3,757 of its
methods get a concrete return class. None of the three corpora above use
Sorbet, so the sig path contributes nothing to their numbers.

**What the resident front is worth.** `trekr --lsp` against rails, driving
the built binary over stdio:

| operation | first call | warm median |
|---|---:|---:|
| `textDocument/definition` | 463 ms | **0–1 ms** |
| `textDocument/documentSymbol` | 1 ms | **0 ms** |
| `textDocument/hover` | 1 ms | **0 ms** |
| `textDocument/references` (`each`) | 257 ms | **25 ms** |

Reading the definition's file for its doc (DEC-052) adds 0.3–1.3 ms to a hover
whose definition file the session has not read yet, and 0.2–0.45 ms once it
has. Measured on discourse and rails, median of five, OS page cache warm. The
largest was `has_many`, a 1,909-line file.

These predate the tree snapshot (DEC-060, DEC-065), which took a first
answer to 0.03 s (above). The first call paid the 210 ms tree build; every
one after it paid nothing. A
references query drops from ~245 ms on the CLI (34 ms of scan behind a 210 ms
rebuild) to 25 ms — the scan alone, which is exactly what the economics
predicted. Go-to-definition goes from a fifth of a second to under a
millisecond, because a resolved position needs only the cached tree and the
cached parse of the open buffer.

The engine stays daemon-free either way: everything here the CLI also
answers, from the same store, without a process running.

**What a whole rebuild from SQL costs**, when no snapshot fits the key (2026-09-27).
`--refs` needs no tree; `--ancestors` needs a whole one, so the gap between
them is the rebuild:

| corpus | rebuild | total for `--ancestors` |
|---|---:|---:|
| rails | 45 ms | 54 ms |
| discourse | 166 ms | 174 ms |
| CRuby | 30 ms | 39 ms |
| mastodon | 146 ms | 154 ms |
| graph_weaver | 55 ms | 65 ms |

**How much of real code resolves.** 120 constant references sampled per corpus
(excluding tests), each asked through `--def` exactly as a caller would, at
three stages: checkout only, then with core, then with gems.

| corpus | checkout only | + core | + gems | now |
|---|---:|---:|---:|---:|
| rails | 82 % | 92 % | 98 % | **98 %** |
| graph_weaver | — | — | — | **98 %** |
| discourse | 78 % | 87 % | 91 % | 91 % |
| CRuby | 73 % | 84 % | 84 % | 80 % |
| mastodon | — | — | — | 72 % |

Rails' remaining residue is a single name (`::Rack::Cache::MetaStore`, an
optional adapter not installed). CRuby did not move on the last step because it
has no `Gemfile.lock`, and its residue is CRuby-internal (`Primitive`,
`TOPLEVEL_BINDING`, `WIN32OLE::ARGV`) — things no gem index would supply.
mastodon's figure was measured with 75 of its 344 locked gems on disk, and
before the implied-namespace fix it prompted; it has not been re-run.

**The query planner needs statistics, and this is not optional.** Without them
SQLite plans `--refs` as a nested scan of the checkout's files: `--refs new` on
rails took **90 seconds** for 13,684 rows. With `ANALYZE` run, the planner
reverses the join — files drive, a bloom filter rejects — and the same query
takes **66 ms**. `--index` regathers them once the store has grown a tenth
past the last analysis (DEC-042), and `PRAGMA optimize` on close covers the
rest when no other process is writing (DEC-066), so neither a no-op nor a one-file reindex pays for a full `ANALYZE`. Anyone adding a query over these tables should check
`EXPLAIN QUERY PLAN` on a *populated* database — a fixture-sized one hides this
entirely.

| `--refs NAME` on rails | rows | time |
|---|---:|---:|
| `find_each` | 28 | 63 ms |
| `save` | 716 | 188 ms |
| `each` | 2,009 | 204 ms |
| `new` | 13,736 | 662 ms |

These were 9–89 ms when a bare name was a single query. It now names, for each
call site, the owner the call reaches, which builds the tree and walks each
site's receiver — the cost is that, not the query.

**Since DEC-193 call sites are a posting list**, one row per name a blob
calls: discourse with its gems went 329 → 121 MB, and 100k files 1.5 →
0.6 GB.

Older figures, and how they moved as the layers were built, are in
[BASELINE.md](BASELINE.md#engine-measurements-as-architecture-recorded-them-2026-08-23-to-2026-09-28).

*Provenance: the local `discourse` and `mastodon` checkouts carry no `.git`, so
discourse was staged into a scratch git repo to be measured. That is DEC-001
biting on a real corpus.*

## Known gaps

Deliberate, and cheap to close when they earn it:

- `X = Class.new(Base) do … end` (and `Struct.new`, `Data.define`,
  `Module.new`) is read as a class body, which is right for its methods and
  calls and a liberty for its constants: Ruby scopes a constant written in the
  block to the enclosing scope, and trekr to `X` (DEC-069). The same call
  *not* assigned to a constant is no scope at all — its methods land on the
  enclosing one, and their `super` is not recorded. `class Foo <
  Struct.new(:a)` declares its members on `Foo`, where Ruby puts them on
  an anonymous class between the two (DEC-643).
  `--dead` hedges an unassigned block's `def` (DEC-562); `--def`, `--refs`
  and the editor still place it on the enclosing scope.
- A name split by conflicting superclasses (DEC-072) is split by path
  proximity, not by what each program loads. A superclass-less declaration in
  a gem directory (a `.gemspec`'s) that declares no variant is that gem's own
  class (DEC-075). Otherwise it joins the nearest variant, or every variant
  tied for nearest. Constant lookup inside a split class's body searches the
  variant its file declares, for `--def` and the LSP. A constant *receiver*
  (`NotFound.new`) is still typed without it.
- `private_constant` is not extracted: a private constant lists as public
  (`private_class_method` is, DEC-561). Only `--dead`'s entry-point check
  reads it, as text, to keep a library's private constant out of its API
  (DEC-657).
- Instance, class, and global variables are not in the index (not in PLAN
  §4's Phase 1 fact set). The LSP answers locals, ivars and cvars from the
  files themselves (DEC-064); globals are not answered anywhere.
- An `@ivar` *receiver* is typed by a vote of every write to it in the same
  class in that file (DEC-071's known weak spot): no flow, and not the class's
  other files, though the LSP's go-to-definition on the ivar itself searches
  them (DEC-064).
- Multi-write constant targets (`A, B = 1, 2`) define nothing.
- `refine` is not modeled.
- A `define_method` or `class_eval` string looped over a list another file
  assigns names nothing: its scope is marked (DEC-130), so a missing name
  there is residue, and the string's calls are still read (DEC-132).
- A chain through a core method is typed from the Ruby's own RBS — the rbs
  bundled with it, else one installed later, which may describe a newer
  Ruby. A subclass
  that overrides the method with another return type (ActiveSupport's
  `SafeBuffer` is a String) is read as the core class.
- Where no Ruby is found, or it has no rbs gem, nothing is known of core
  (DEC-240).
- Which stdlib methods are compiled is inferred, not asked: a method RBS
  describes that this Ruby lacks (`OpenSSL::Engine` where OpenSSL has none),
  or that Ruby makes at runtime where no maker spells its shape (Ripper's
  `on_*`), is declared by the stub (DEC-240).
- A `super` that lands in core is as right as the Ruby's RBS is complete: a
  core class that defines the name without RBS writing it there sends the
  lookup further up the chain.
- A version no file maps is kept for the retention (14 days by default),
  then collected (DEC-651); a branch switch back after that reads the file
  again — 2.2–2.5 s for 2,611 files of rails, against 0.26–0.41 s within it.
- A model's columns attach by the flat table convention (`fasp_providers` →
  `FaspProvider`), so a namespace's `table_name_prefix` is honoured by the
  hover's table (DEC-481) but not yet by the attribute methods (DEC-480).
