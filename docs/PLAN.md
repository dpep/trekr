
# Ruby code intelligence for agents — research + plan

> **Historical: the research and phase plan as of 2026-08.** Its phases have
> shipped and its backlog has not been kept. What is built is
> [ARCHITECTURE.md](ARCHITECTURE.md); what was decided since, and why, is
> [DECISIONS.md](DECISIONS.md). Kept for the research, and because both cite
> its sections.

Drafted 2026-08-23 from five research tracks (rq docs, rwr docs, Ruby LSP/Rubydex,
Sorbet + Rust Ruby parsing, resolution precedents + agent tooling). Sources are linked
inline; **[I]** marks inference.

## 1. The short answer

**Possible: yes. Worth it: yes, but only on three axes — and one of them has a clock on it.**

The problem this targets (huge legacy Rails, many worktrees, metaprogramming, partial
Sorbet, agents as the main consumer) is exactly the set of open issues on the incumbent's
roadmap. Shopify rewrote Ruby LSP's indexer in Rust as
[Rubydex](https://github.com/Shopify/rubydex) (ruby-lsp 0.27 beta, Aug 2026;
[announcement](https://railsatscale.com/2026-05-12-one-engine-many-tools/)). It has
parsing, a definitions→declarations graph, constant resolution, ancestor linearization,
RBS, and an MCP server. It does **not** have: a persisted index
([#957](https://github.com/Shopify/rubydex/issues/957)), a real incremental story
([#960](https://github.com/Shopify/rubydex/issues/960)), cross-worktree sharing, DSL /
`define_method` modeling ([#583](https://github.com/Shopify/rubydex/issues/583),
[#958](https://github.com/Shopify/rubydex/issues/958)), receiver inference, or method
references worth the name. A funded team is working on all of these.

So the durable edges are the ones structurally hard for them, not the ones on their list:

1. **Zero-setup, Ruby-free, bundle-free.** Ruby LSP runs *inside the project's Ruby and
   bundle* (composed `.ruby-lsp/` Gemfile, one process per workspace). A static binary
   that indexes any tree — no `bundle install`, no bootable app, trees that don't parse
   under the project's Ruby version — is rq's pitch and Shopify can't easily match it.
2. **Content-addressed index shared across worktrees.** Key per-file facts by git blob
   OID; N worktrees of one repo cost ~1× the index, a new worktree is a `git ls-files -s`
   diff. Research found nobody doing this for a *symbol* index (Zoekt does it for
   trigrams via branch bitmasks; Glean/Kythe cache per-file facts and confirm that
   cross-file *resolution* is the invalidation problem, so keep it a separate layer).
3. **Ranked, confidence-graded answers.** Ruby LSP's fallback for an unknown receiver is
   "the first 10 methods with that name" ([definition.rb](https://raw.githubusercontent.com/Shopify/ruby-lsp/main/lib/ruby_lsp/listeners/definition.rb)); Rubydex "has no
   concept of types." For an agent, a ranked list with `confidence` and `why` is the
   product. This is rq's DNA and rwr's measurements (below) say how far the ladder goes.

**The clock:** persistence and DSL modeling are Rubydex's stated next steps. Twelve to
eighteen months from now edge #2 may be partly closed; #1 and #3 stay.

What *not* to build: type checking, completion, formatting, editor rename, semantic
tokens. Claude Code's `LSP` tool exposes exactly nine operations — goToDefinition,
findReferences, hover, documentSymbol, workspaceSymbol, goToImplementation,
prepareCallHierarchy, incomingCalls, outgoingCalls — plus diagnostics pushed after edits.
That is the whole surface an agent-first server needs.

*Revised 2026-09-26:* **completion** has since been built (DEC-040), because the
LSP front now also serves an editor — trekr is meant to replace Ruby LSP in VS
Code. **Signature help** followed (DEC-895). The rest of the list stands.

## 2. What the research settled

### Ruby LSP / Rubydex

- Old indexer (≤0.26): in-memory, never persisted; Shopify core ≈ 90 s and 2.2 GB
  ([sabbatical post](https://railsatscale.com/2025-07-01-a-ruby-open-source-sabbatical/)).
  Issues: 1 h / 3–5 files/s on gem-heavy apps ([#1316](https://github.com/Shopify/ruby-lsp/issues/1316)),
  50–80 GB during find-references ([#3258](https://github.com/Shopify/ruby-lsp/issues/3258)).
- Indexes all gems by default; one process per workspace folder; worktrees ⇒ N indexes.
- Resolution: `TypeInferrer` handles literals, `self`, constants, `.new`, else
  **GuessedType** from the variable name (`user` → `User`, first unqualified match).
- References/rename: **constants only**; methods open since 2025
  ([#3111](https://github.com/Shopify/ruby-lsp/issues/3111)). rwr's source read (Q9):
  `ReferenceFinder` matches methods by bare name, no `SymbolNode`/string visitors so
  `send`/`define_method`/`delegate`/`alias_method` are invisible, `*_spec.rb` silently
  excluded, ~35 s per find-references on a 40k-file repo.
- Sorbet interplay: detected via `sorbet-static` in the bundle; `typed: true+` files skip
  parts of definition resolution in favour of Sorbet.
- ruby-lsp-rails: spawns `rails runner` for columns/associations/routes — exact, but needs
  a bootable app + DB per worktree, and no scopes.
- Rubydex MCP (`rdx mcp`): `search_declarations`, `get_declaration`, `get_descendants`,
  `find_constant_references`, `get_file_declarations`. Note the absence of method
  references.

### Sorbet LSP

- C++ whole-program; fast path / slow path. At Stripe, ~10% of edits still go slow path
  and **class/module definition edits always do** ([jez](https://blog.jez.io/making-sorbet-more-incremental/)).
- `typed: false` files: hover/def/refs/rename "disabled in most cases"
  ([docs](https://sorbet.org/docs/lsp-typed-level)). Method references need a typed
  receiver in a `typed: true+` file. Metaprogramming only via Tapioca RBIs — go-to-def
  on an AR attribute lands in `sorbet/rbi/dsl/*.rbi`, not the model.
- Single input directory only, `sorbet/config` from cwd, multi-root open since 2020
  ([#2496](https://github.com/sorbet/sorbet/issues/2496)). `--cache-dir` is an LMDB cache
  of parse output keyed by path, not designed for cross-worktree sharing.
- `scip-ruby`: alive (last commit Jul 2026) but experimental, inherits every limit above.

### Parsing from Rust

- **`ruby-prism`** (2.3.0, DEC-941) is the answer: vendored C, no Ruby toolchain to consume, 200+
  node `Visit` trait, diagnostics, comments, magic comments, **local-variable scope
  tracking during parse** (identifier vs call disambiguation tree-sitter guesses at).
  Used by Rubydex, rubyfmt, rwr. `tree-sitter-ruby` is stale (Nov 2024, nested-heredoc
  and regex bugs open); `lib-ruby-parser` archived; stack-graphs archived Sep 2025.
- RBS: `ruby-rbs` 0.3.0 (C bindings, soutaro). Consume opportunistically; never require.
- LSP framework: `lsp-server` (rust-lang, Jul 2026, sync loop you own) — recommended.
  `tower-lsp` is dead; `async-lsp` if tower middleware is wanted. `salsa` usable (ty is
  built on it) but churning; not needed if the tree layer is cheap to rebuild.

### What rwr already measured

D61 and D62 in
[rwr's decision log](https://github.com/dpep/rwr/blob/main/docs/internal/decisions.md),
which the citations below refer to by number:

Across rails, discourse, mastodon:

- Chained receivers are 15.8–27.4 % of call sites, but `X.new` is under 4 % of chains.
- Only **2.3–4.5 %** of method definitions have a syntactically resolvable return type;
  70 % end in another call. Syntax alone does not reach chained receivers.
- 20–25 % of chains are `expect(...)` — spec DSL, not navigation targets.
- Implicit self is the largest slice at **53–66 %** and needs no inference at all: the
  enclosing class is the receiver.
- **Sorbet `sig`s name a usable class for 64 % of signatures** vs 3.9 % from syntax —
  16× the yield, read straight from the Prism tree, zero cost on repos without them.

That is the precision ladder, with numbers: implicit self → locals from constructors /
identity methods → ivars / constants / `self` → sigs → RBI → residue. rwr already
implements the first four (`src/pattern/matcher.rs` `resolve_type`,
`src/hierarchy/`, `src/sigs.rs`).

### Agent-side evidence

- Agents use definition, references, symbol overview, structure-addressed edits.
  Completion/formatting/semantic tokens: never (an editor does use completion,
  which trekr serves: DEC-040). ([Serena](https://github.com/oraios/serena),
  [engines.dev](https://www.engines.dev/blog/code-navigation),
  [CODESTRUCT](https://arxiv.org/abs/2604.05407) +1.2–5 % SWE-Bench Verified and 12–38 %
  fewer tokens from AST-addressed read/edit; weak models gain most.)
- Nobody publishes precision or latency numbers for Ruby. That gap is a measurement we
  can own (§5).
- Claude Code plugin config: `lspServers` with `command`, `args`, `extensionToLanguage`,
  `startupTimeout` (default 5 s — blocks routing until the server responds), `diagnostics`
  (default on). One server per extension. Official `ruby-lsp` plugin exists.

## 3. rq, rwr, or a new repo?

**New repo.** Three reasons, each sufficient:

- rq's first principles are *language-agnostic core*, *no daemon*, *fork-per-query under
  50 ms*. This engine is Ruby-only by construction (Prism, Rails DSLs, Sorbet), needs a
  cross-file semantic layer, and has to be resident to speak LSP. Putting it in rq
  breaks three of rq's rules; rq's ROADMAP already declined `--refs` and LSP on exactly
  this reasoning, and it was right *for rq*.
- rwr is a rewrite tool with no index by design (D5). It is the **seed**, not the home:
  `src/pattern/generated.rs` (3.8k lines of generated per-node Prism traversal),
  `hierarchy/`, `sigs.rs`, `resolve_type`, the mmap + rayon + gitignore walker, the
  "total account" discipline (every occurrence ends up labelled).
- The question shapes differ. rq answers **name → definition** (fuzzy, ranked,
  polyglot). This answers **position → meaning** and **definition → references**
  (exact, Ruby, semantic). Keep both; let each call the other where it helps
  (`workspaceSymbol` can delegate to rq's scorer; rq's Ruby plugin can later consume
  this engine's facts).

Mechanics: single crate to start (rq's own rule), copy rwr code with a pointer to the
source file rather than extracting a shared crate until a second consumer exists. Name
and path are open questions (§7).

## 4. Architecture sketch

```text
                 ┌──────────── fronts ─────────────┐
   rbi CLI --json │ LSP (lsp-server, stdio) │ skill │     ← 9 ops + syntax diagnostics
                 └───────────────┬─────────────────┘
        ┌───────────────────────▼─────────────────────────┐
        │ 3. resolve + rank   position→node (reparse 1 file)│  receiver ladder, candidates,
        │                     confidence, --explain, residue│  learned picks (maybe)
        ├───────────────────────────────────────────────────┤
        │ 2. tree layer       per checkout @ tree-hash      │  path→blob map, constant
        │                     rebuilt lazily from facts     │  namespace, ancestors (MRO),
        │                     memoized per namespace        │  method tables, DSL expansion
        ├───────────────────────────────────────────────────┤
        │ 1. blob layer       blob_oid → facts (SQLite WAL) │  defs, params/arity, visibility,
        │                     pure function of content,     │  singleton, mixins, superclass,
        │                     shared by every worktree      │  const refs, call sites with
        │                     Prism via rayon               │  receiver shape, macros, sigs
        └───────────────────────────────────────────────────┘
```

- **Blob layer.** `git ls-files -s` gives path→OID for 100k files in ~100 ms; dirty files
  are hashed the way git does (`sha1("blob <len>\0" + bytes)`) so uncommitted content keys
  consistently. Facts are a pure function of bytes, so branch switches, rebases, and new
  worktrees only parse what is genuinely new. Prism parses ~40 MB/s/core; a 500 MB tree
  is ~15 s cold on 8 cores, and cold happens once per machine. Gems are blobs too,
  keyed by `(gem, version)` and shared across every project on the machine.
- **Tree layer.** The Glean/Kythe lesson: per-file facts cache perfectly; the cross-file
  graph is where invalidation bites (and where Sorbet's slow path lives). Keep it cheap
  to rebuild rather than clever to patch: a class's ancestors depend only on the blobs
  that declare it and its ancestors, so memoize per namespace on the set of contributing
  blob OIDs. No salsa unless measurement demands it.
- **Resolution.** The rwr ladder, extended: implicit self → local (constructor /
  identity / literal) → ivar / cvar / constant / `self` → inline `sig` → Tapioca
  `sorbet/rbi/dsl` and `sorbet/rbi/gems` → static Rails (`db/schema.rb` columns by
  `table_name`; `has_many`/`belongs_to` families; `scope`, `enum`, `delegate`,
  `alias_attribute`, `store_accessor`, `attribute`; `included do` / `class_methods do`)
  → **ranked residue**: name + arity + same-file / same-namespace / ancestor proximity,
  with `confidence < 1` and a `why`. Never the bare "first 10."
- **Tapioca is the metaprogramming shortcut.** In any repo with Sorbet, `sorbet/rbi/dsl/`
  already enumerates generated AR attributes, associations, enums, and more — Ruby
  syntax, Prism-parseable, zero runtime. Attribute those definitions to the model file
  (Sorbet itself lands you in the `.rbi`). Static `schema.rb` covers the non-Sorbet case.
- **Runtime never serves, only measures.** No `rails runner` in the request path. The
  app may be booted once, offline, to *label* a gold set (§5).
- **Daemon policy.** The engine stays daemon-free (state on disk, any process can answer).
  The LSP process is a thin resident front holding open-file overlays and the tree-layer
  cache; one per workspace as Claude Code requires, all sharing the blob DB over WAL.
  This preserves rq's principle without fighting the protocol.

## 5. Measurement gate — before building the interesting part

The go/no-go is a number, not a feeling (measure-first).

- **Corpus.** Public proxies with test suites: discourse (11k Ruby files), mastodon, and
  GitLab (~40k, the largest OSS Rails monorepo).
- **Gold set for free.** Run the corpus test suite once under `TracePoint(:call)` with
  `caller_locations` and record (call site → resolved method definition). Tens of
  thousands of labelled pairs, no hand labelling, and it captures metaprogrammed
  dispatch by construction.
- **Metrics.** top-1 / top-3 accuracy on go-to-definition; find-references precision +
  recall against the same pairs; unresolved rate; p50/p95 latency; index size and time
  per 10k files; cost of adding a second worktree.
- **Baselines.** ruby-lsp 0.26.x and 0.27 (Rubydex), Sorbet where the repo is typed,
  `rq` and `rg` as the floor.
- **Gate.** Proceed past Phase 1 only if the ladder beats Ruby LSP top-1 on the gold
  set by a margin that survives noise, or Ruby LSP is unusable at the design scale
  (memory / time) and ours is not. Either is a go; neither is a stop.

## 6. Phases

Each ends in something runnable; earlier phases don't assume later ones.

**Phase 0 — Spikes and the gate (1–2 weeks)**
- Harness: corpus checkout, TracePoint labeller, baseline runner for ruby-lsp 0.26/0.27.
  **The harness must not assume a corpus is a git checkout.** A corpus is as often a
  source drop with no `.git` as it is a clone, and trekr requires one (DECISIONS DEC-001).
  `script/bench.py` stages such a corpus into a scratch repo; the baseline runner needs
  the same courtesy or its numbers will not be comparable.
- Spike A: can the `rubydex` crate (MIT, crates.io) be driven from Rust without a Ruby
  runtime, and does its model admit persistence? If yes, it may replace half of Phase 1.
- Spike B: blob-OID indexing on the largest corpus — parse throughput, DB size, cost of
  `git ls-files -s` diff, cost of a second worktree.
- Decide: rubydex-as-library or not, copy-vs-extract from rwr.

**Phase 1 — Blob layer + CLI (2–3 weeks)**
- Prism extraction of the fact set above; SQLite store keyed by OID; rq identity model
  (`github.com/org/repo` dedupe) and store conventions.
- CLI with `--json`/`--ndjson`: `outline FILE`, `def FILE:LINE:COL`, `refs NAME`
  (name-level, honest confidence), `status`. Exit codes as rq.
- Exit: whole-corpus index, incremental reindex after a branch switch touches only
  changed blobs, second worktree ≈ free.

**Phase 2 — Tree layer + resolution (3–5 weeks)**
- Constant resolution (lexical nesting + ancestors), MRO, method tables, singleton
  classes; the receiver ladder through `sig`s; ranked residue with `--explain`.
- References narrowed by receiver; `incomingCalls`/`outgoingCalls` from call-site facts.
- Exit: beats the Ruby LSP baseline on the gold set (the gate).

**Phase 3 — Rails + Sorbet sources (2–3 weeks)**
- Tapioca `rbi/dsl` + `rbi/gems` ingestion; static `schema.rb`; the Rails DSL family;
  gem indexing keyed by `(gem, version)`.
- Exit: metaprogrammed AR attributes and associations resolve to the model; measured
  lift on the gold set's dynamic-dispatch pairs.

**Phase 4 — LSP front + Claude Code (1–2 weeks)**
- `lsp-server` over stdio mapping the nine operations; Prism syntax diagnostics;
  `lspServers` plugin entry; skill for the CLI path; `startupTimeout` respected by
  answering from the persisted index before the tree layer is warm.
- Exit: Claude Code's `LSP` tool answers on a large corpus; goToDefinition on a
  `has_many` accessor lands in the model.

**Phase 5 — Scale hardening (ongoing)**
- The 100k-file design point: watch `.git` for ops, overlay dirty buffers, memory ceiling,
  contention with a concurrent indexer, multi-session worktrees.
- Learned ranking only if rq's 2026-10-01 kill-criterion says the signal is real.
  (It didn't: rq deleted learning on that evidence, rq DECISIONS D10.)

**Backlog (not scheduled)**
- Write-only instance variables in `--dead`: an `@x` set somewhere in a class or
  its ancestors and never read. Cheap once variable navigation's write/read
  finding exists; trustworthy only after ERB indexing, because a controller's
  ivars are read by its views. Single-file lints (unused locals and params,
  unreachable code, literal conditions, duplicate branches, shadowed rescues)
  stay with RuboCop's `Lint/*` cops — trekr's niche is reasoning across files.
- **A value constant as a receiver is untyped, not typed by its value.**
  `NAMES = %w[a b]; NAMES.join` is `possible` for `Array#join` (DEC-082);
  typing it would need the extractor to record the literal's class on the
  constant and the tree to carry it. That would also settle `ARGV`. `ENV` is
  core's `ENV = nil`, so its 43 `ENV.fetch` sites on rails are `possible` for
  `Hash#fetch` until core models it as the object it is. The other half of
  `Array#join`'s `no_such_method` exclusions are `Pathname`, which is stdlib
  and unindexed: typed, but its chain is not incomplete, so it reads as
  certain.
- **`delegate_missing_to` is not modelled.** A class that uses it answers any
  name, but only a written `def method_missing` makes a missing method
  `residue` (the card and `--refs Owner#m`); the macro needs the extractor to
  emit a `method_missing` fact, which is a store VERSION bump.
- **Highlight's quiet spots, from its hunt (2026-12-18).** A core class call
  in a `def self.` body (`Account.new.balance` inside `def self.audit`)
  answers `null` where the same call in an instance method is marked; Find
  References there lists no call sites either. `--refs Shop` omits the
  `Shop` of a compact `module Shop::Deep`, which highlight marks. Under
  load a common name's first ask can pass the 5 ms budget and the same
  caret flips between marks and the word match (3 % of carets over three
  passes of a large spec); caching an answer per edit would settle it.
- **A resident language-server tree stops keeping derived files once any
  other process commits to the shared store** (from the freeze hunt,
  2026-12-19; answers unaffected). DEC-942's witness is the tree's own
  connection and its `PRAGMA data_version`, taken when the tree is built;
  the language server keeps that tree for minutes, so after any other
  trekr commits (an `--index` of another checkout, a query recording new
  blobs' facts) every holders, mixins or markers file it would write is
  refused, and is built again in process on each need. Repro: a `--lsp`
  session on a checkout (the hunt drove it with `lsp3.py`, a pause between
  requests running another trekr on the same `TREKR_DB`), then requests
  that need markers or holders, and look for their files in
  `trekr.trees/`.
- **Kept holders files' class ids are not checked against the snapshot's
  names.** `Held::parse` checks the frame's layout and key, but
  `Held::of` hands each listed id to `Snapshot::fqn_of` unchecked, so a
  file whose checksum passes and whose ids run past the snapshot's names
  (a writer bug, or a key collision) panics where a placed file is
  refused (`Invalid::Layout`). Repro: write a `.includers` file for the
  current snapshot with one holder id equal to the snapshot's name count,
  then ask anything that reads holders (`--refs` on a concern's method).
  Refusing it at parse, as `placed::Read::of` refuses a bad offset, is the
  likely fix.
- **`--dead` counts a method's call to itself as a caller.** A recursive
  method no one else calls is not listed at all. Calls from inside a
  candidate's own span, on an implicit or `self` receiver, should not count.
- **References from an alias's old name merge every definition of the
  name on the owner** (from the freeze hunt, 2026-12-19). With `class Foo;
  def save = 1; end` in `lib.rb` and a `patch.rb` reopening `Foo` with
  `alias_method :plain_save, :save` and its own `def save` calling `save`,
  Go to Definition on the alias's `:save` answers `lib.rb`'s `def`, but Find
  References there (and `--refs patch.rb:2:30`) lists `patch.rb`'s `def
  save` and its self call too, since references are keyed by `Foo#save`.
  Anchoring the old name's references to the one definition would need
  references told apart by definition site, which nothing in `--refs`
  does yet.

From the 0.12.0 user tests and hunt (2026-12-17), deferred with their repro:

- **A mixin sent in a loop, under a guard, by `constantize` or by a splat
  leaves the chain short but `resolved`.** `[M4, M5].each { |m| Gadget.include m }`
  in a `to_prepare` block: `--ancestors Gadget` omits them and the card says
  `no_such_method` (certain, exit 1) for `m4`. DEC-901 leaves such mixins out of
  the chain; recording them as "may be mixed in" would make the chain
  incomplete instead (a store VERSION bump).
- **Minitest's `test "x" do` without gems indexed lands on `Kernel#test`**, so
  `on_class_itself` takes the block for the class's and a route helper in it
  becomes a residue. With the bundle indexed it resolves.
- **`include url_helpers` answers for every class in its file** (DEC-902),
  not only the class that includes it: right for one class per file.
- **`--refs` from an ivar's write omits readers in subclasses**, and an ivar
  read in a concern or a parent that a subclass writes says "no assignment
  found".
- **Shared groups nested only in a group nothing includes, and lets made by
  macros (`fab!`, `let_it_be`) make a route helper `ambiguous`** in specs.
- **Columns are bytes** (OUTPUT.md says so). Taking characters in
  `FILE:LINE:COL` would match what an editor shows.
- **Editor:** definitions written in an unsaved buffer are not found until
  save (ARCHITECTURE, DEC-321); completion lags a save by the reindex
  (DEC-323); `resources :posts` as a symbol goes to `User#posts`.

From the 0.12.0 freeze hunts (2026-12-18), deferred with their repro:

- **A `def self.x` in `included do` and a `class_methods do` def of the same
  name**: a call resolves to the ClassMethods one; Ruby runs the `included`
  one, which sits on the host ahead of the `extend`.
- **A `def` inside a hook's `base.instance_eval do … end`** is a singleton
  method; a call in it resolves to the includer's instance method.
- **`class << self; def included(base)`** is not read as a hook, so its
  `base.class_eval` body stays `ambiguous`.
- **`--refs` hedges where `--def` is sure on an `extend self` module**
  (`possible` against `resolved` 1.0).
- **`--def` misses** the mixin fuzz still counts (about 40 of 2,400): a holder
  that prepends ahead of the module, an extended module that defines nothing.
- **Privacy**: protected called from the top level is not refused (`self`
  unknown is taken as allowed); `public_send`/`&:x` are answered as `send`;
  a protected section that continues after `public def` reads as public.
- **Routes**: a name only one conditional route draws is `resolved` 1.0;
  `isolate_namespace Admin` in `Shop::Engine` does not move the default
  controller module to `admin`; `get 'x' => 'photos'` reads `photos` as an
  action.
- **`--ancestors`/the card** build the tree without the freshness overlay, so
  a constant committed since the last index reads "no indexed constant".
- **Editor**: when an unsaved edit deletes the definition's line, Go to
  Definition falls back to the old line number.
- **Kept holders files (DEC-922), paper cuts from its hunt**: an older trekr
  sharing the store never collects `*.includers`/`*.extenders`, since its
  `retire` and `--gc` match only `*.tree` (bounded: two per checkout, and the
  next new trekr cleans them); `--gc` judges any file in `trekr.trees/` by
  the stem before its first `.`, whatever its suffix.

From the 0.12.1 editor user test on discourse (2026-12-19), deferred with
their repro:

- **An unsaved method in the open file is ignored by definition, hover and
  highlight until save.** Open `app/models/ut_widget.rb`, a class that gets
  `UtConcernB#ut_hello` through a macro; `didChange` a `def ut_hello` above
  `def go` and leave it unsaved. Definition and hover at the `ut_hello` call
  in `go` answer `UtConcernB#ut_hello`, and highlight marks only the call;
  after `didSave` all three answer the local `def`. The position lookup
  reads the buffer but the tree follows the last save (DEC-321), and VS
  Code's autosave is off by default.
- **Find All References on `def initialize` is a wall, and slow.**
  `lib/quote_rewriter.rb:4:7` answers 214 locations: the 3 `QuoteRewriter.new`
  calls (confirmed) first, then 211 possible (`Extralite::Database.new(…)`,
  `Discourse.current_user_provider.new(…)`, an unrelated `super()`). The
  editor cannot tell the tiers apart; the CLI says "3 confirmed, 210
  possible". It takes 1.2–1.5 s every time, uncached; 8 % of references
  requests passed 200 ms, up to 2.2 s, all on `initialize` and common names
  (`data`, `execute`, `create`, `name`, `post`).
- **The server answers one request at a time.** A hover sent 50 ms after a
  slow references request waited 1.5 s behind it; `$/cancelRequest` on the
  references returned `-32800` in 61 ms, but nothing else runs meanwhile.
- **Resident memory reads larger than the footprint measured.** RSS ran
  240–300 MB while answering and settled at 165–196 MB idle over 480 files
  (`footprint` 178–216 MB, peak 291–335 MB). `footprint` labels about
  173 MB of the dirty memory "CoreMedia Capture Data", a macOS VM tag of
  the allocator's mappings, which will confuse someone reading Activity
  Monitor. DEC-939's numbers are a scripted session's steady footprint
  (`script/resources.py`), not RSS, and not this session's shape.

From the 0.12.2 fix rounds and hunts (2026-12-20), deferred with their
repro:

- **A singleton prepend's position is not stored**, so the class side's
  order around it is guessed. A prepended concern's `ClassMethods` go ahead
  of a later `singleton_class.prepend`, and a class side that both prepends
  and extends one module keeps a copy Ruby has behind the extend: `super`
  past it is residue (DEC-103, testbed 1248). DEC-103's last
  `script/fuzz_mixins.py` run (seeds 1 and 2, 200 each) still found 35 and
  39 wrong, none on ancestors or on which `m` runs. Rare: about 10
  `singleton_class.prepend` across rails, discourse and mastodon.
- **A hook block's call is `possible` where Ruby's answer is known.** With
  testbed 1250's `B` (`prepended do pre_hook end`): `--refs Pre.pre_hook`
  for `class Pre; prepend B; end` is possible, not confirmed; so is
  `Both.pre_hook` for a class that includes and prepends `B`, and
  `Sub.pre_hook` for `class Sub < Pre`, though the block runs only on `Pre`.
  `def self.prepended(base); base.x; end` in a module `Host` prepends makes
  `--refs Host.x` possible: "untyped receiver".
- **A polymorphic association's own `class_name:` types it.**
  `belongs_to :thing, polymorphic: true, class_name: 'Status'` resolves
  `thing.reblog?` to `Status#reblog?` at 1.0; Rails reads the class from
  `thing_type`. Testbed 1241 covers only `with_options`' `class_name:`
  skipping a polymorphic one.
- **Two receivers read as the enclosing class.** In
  `has_many :statuses, -> { reblogs }`, `--def` on `reblogs` is residue,
  "the receiver's type is known, and nothing indexed in its ancestors
  defines this name": `self` there is a relation of `Status`, not the
  model. In an unassigned
  `Class.new(ApplicationRecord) do def go2; helper; end; def helper; end
  end`, `--def` on `helper` says the same, though the block defines it.
- **A `class_name:` string is not a class position.** `--def` on
  `'Status'` in `belongs_to :status, class_name: 'Status'` snaps to
  `status`.
- **`script/check.sh` runs whichever `cargo` is first on `PATH`.** With
  Homebrew's `rust` installed that is `/opt/homebrew/bin/cargo` (1.100),
  not the rustup toolchain (1.98) this repo's notes name, so the gate's
  clippy and rustfmt can differ from a run with rustup first. `command -v
  cargo` shows which.
- **A reload unit test can fail on Linux CI.**
  `serve::reload::tests::a_probe_tells_a_resumable_build_from_an_old_one_from_a_broken_one`
  read a current build as "broken" once on ubuntu and passed on re-run;
  likely `ETXTBSY` from exec'ing a script the test has just written.
- **graphql's and rails' cold index peak higher at 0.12.2** (+7 %, +5.5 %),
  by Prism 2.3 (DEC-941):
  built at each commit and run interleaved, 7f36562c is the step (99 → 121
  MB, medians of 5), and the gap grows with parse threads (`TREKR_JOBS` 1:
  +2 MB, 2: +5, 4 and 8: +16–17), with `MallocMaxMagazines=1` changing
  nothing, so it is memory live across concurrent parses, not the system
  zone's per-CPU caches. DEC-941 recorded the rise; whether to cap it (fewer
  parse threads on a small corpus, Prism's arena on jemalloc) is open.

rails (Active Record's suite) is in COMPARISON.md as of 0.12.2. brew was
tried as the Sorbet-typed corpus and dropped: 216 of its 500 sites run
brew's own no-op `sig`/`T.let`/`T.cast` stand-ins (no engine's answer can
match), and ruby-lsp would not run under `compare.py` (it sits in an
optional `vscode` bundle group). Its gold set stays in
`~/.local/share/trekr-compare/gold-2026-12-20/`. ruby-lsp's own repo is the
Sorbet-typed corpus in its place, as of 0.12.3. What those runs left open:

- **Another Ruby's stdlib, on brew and ruby-lsp: three causes, none of
  them the rbs rule.** `fallback`'s preference for a Ruby carrying rbs
  (DEC-273) fired in neither; reproduced on 0.12.3 with an isolated store:
  - *The bundle's `bundler` is not indexed.* ruby-lsp's lockfile has
    `BUNDLED WITH 4.0.3`, which rubygems runs, but `BUNDLED WITH` is not
    read as a locked gem, so `Bundler.with_original_env` answers in the
    stdlib's `bundler.rb` (the one file DEC-180 keeps of it) — 3.4.10's
    under `RBENV_VERSION=3.4.10`, rvm's 3.4.9 without. The choice is
    whether to index the locked bundler whole (224 files, the internals
    DEC-180 leaves out) or with the stdlib's subset, and what a locked
    version that is not installed answers from. The 8 sites stay wrong until
    then, whichever Ruby is chosen.
  - *The harness ran trekr on another Ruby than the gold.* ruby-lsp names
    4.0.5, which is not installed; the gold was traced under
    `RBENV_VERSION=3.4.10`. trekr now runs it on rbenv's 4.0.6, the highest
    4.0 installed (DEC-610's named-patch addendum), whatever
    `RBENV_VERSION` says — a named Ruby outranks the variable — so
    exporting `RBENV_VERSION` to `compare.py` no longer steers it: trace
    the gold under 4.0.6 instead.
  - *brew's bundle is below its checkout.* `Gemfile` and `.ruby-version`
    (4.0.10) are in `Library/Homebrew`; trekr reads both at the git root
    only (`gems::bundle_files`, `gems::project_ruby`), hence "no Gemfile",
    and the chain falls to rvm's default. Read, 4.0.10 would still not be
    found: `vendor/portable-ruby/` is no install trekr lists, so only
    `PATH` reaches it. With the portable Ruby on `PATH` it is chosen, and
    `gem_dirs_of` counts `/opt/homebrew/lib/ruby/gems/4.0.0` (the `ruby`
    formula's) as its own, so its rbs reads as "installed for this Ruby".
    Narrowing that to Cellar Rubies would make the rbs rule pass the portable
    Ruby over, so the two go together: stdlib from the Ruby that runs,
    signatures from another's (`Chosen::Other`), is the shape to decide.
- **trekr's LSP restart takes 0.3–0.8 s on brew**, 0.01 s elsewhere.
- **`compare.py`'s test-double filter knows RSpec's and WebMock's paths, not
  Minitest's** `stub` **or Mocha's**: two rails sites and four ruby-lsp sites
  land there.
- **A top-level `def` called in a routes block is Object's, and the Mapper
  is an Object** (DEC-956): mastodon `config/routes.rb`'s
  `redirect_with_vary(...)` (its `def` at the file's top) answers residue
  "nothing indexed in its ancestors defines this name", which is false.
  The lookup gap was there before; the reason is new.
- **Writes in a `setup do` or `before_action do` block are not read by
  DEC-961**, only `def setup` and methods: `class ActiveSupport::TestCase;
  setup do @item = Widget.new end; end` leaves a subclass's `@item.price`
  residue.
- **`Widget.any_instance.stubs(:price)` stays residue** (DEC-960): the
  ladder has no receiver shape for "an instance of X". 398 of discourse's
  3,209 stub sites.
- **An app's own `stubs`, `stub(name, v)` or `expects(name)`** reads its
  symbol or hash key as the receiver's method, at confidence 0.99–1
  (`@http.stubs(timeout: 5)` → `Http#timeout`), as DEC-093's `method(:x)`
  does. No non-Mocha one under `~/code/lib/ruby`.
- **A spec's `routes.draw` without actionpack indexed still resolves via
  `example_group`** when the app or a gem defines `get`; the residue that
  names the Mapper (DEC-956) holds outside specs only.
- **Hover names overrides fully qualified** (DEC-953), long on rails'
  adapters; **and the CLI JSON marks an override only by its English
  `why`** — the testbed matches the prefix "a subclass overrides it".
- **Calls in `scope :sym do`, `scope "/path" do` and `scope(:z) do` are
  invisible to `--def`** ("no name at this position"); `scope module: :x
  do` works. discourse `config/routes.rb:217:9` (in `scope "/logs" do`),
  rails `activestorage/config/routes.rb:8:5`. Most of discourse's 19 scope
  blocks hide their routes.
- **`with_routing do |set| set.draw do … end end` and `@routes.draw do`**
  in rails' own tests resolve `get` to the test class's `get` at
  confidence 1 (`actionpack/test/controller/integration_test.rb:187:9`,
  `735:11`), about 400 draw blocks in actionpack and railties tests:
  DEC-956's table needs a receiver chain from a constant or `self`.
- **`<App>::Application.configure do` is not DEC-956's row**, only
  `Rails.application.configure`: discourse's four environment files use
  `Discourse::Application.configure`, and `config` there stays residue
  among 130 definitions. The row needs the constant asked of the tree as
  a `Rails::Application`.
- **A gem's routing DSL block inside a routes block** (Doorkeeper's
  `use_doorkeeper do controllers … end`, mastodon `config/routes.rb:30:5`)
  is read as the Mapper's, its calls a residue on it, though the gem
  `instance_eval`s it on its own mapper. The first candidate is right.

Rough total to a usable, measurably-better engine: ~3 months of focused solo work,
front-loaded on measurement. rwr's seed and rq's store/identity code are what make the
middle phases weeks rather than months.

## 7. Open questions

1. **What a deployment corpus looks like.** Tapioca ingestion is a Phase 3 shortcut on a
   repo that runs it and moot on one that does not, so how much of the design pays off
   depends on the share of `typed: true` files and whether `sorbet/rbi/dsl/` exists.
   Public proxies set Phase 0's corpus either way; the open question is how well they
   stand in for a repo an order of magnitude larger.
2. **Consumer priority.** The plan builds CLI-first (rq-style, works everywhere agents
   run) and adds the LSP front in Phase 4 because Claude Code's `LSP` tool and post-edit
   diagnostics need it. Reverse the order if the LSP tool is the primary surface.
3. ~~**Rubydex: match it or build on it?**~~ **Answered by the spike (§8): lift, don't
   depend, don't wait.**
4. **Residue policy.** Ranked candidates with `confidence < 1` (recommended for agents)
   versus rwr's strict refuse-and-report. Both can coexist behind a flag; which is the
   default?
5. **Gems in Phase 1 or Phase 3?** Legacy repos answer "where is this defined" from
   gems constantly; indexing them is also most of Ruby LSP's 2.2 GB. Content-addressing
   makes them cheap after the first time; the question is whether they gate the first
   usable version.
6. **Runtime for measurement only.** Labelling the gold set means booting a corpus app
   under TracePoint, which is a hard constraint on which corpora can be labelled at all.
   The serving path stays runtime-free regardless — that is not negotiable — but the
   measurement path's dependency on one bounds what can be measured.
7. **Shared Prism crate**, or copy from rwr first (recommended: copy, extract at the
   second consumer).
8. **Relationship to rq going forward.** Does rq's Ruby plugin eventually consume this
   engine's facts, or stay tree-sitter and independent? Affects whether the blob store
   schema should be rq-compatible from day one.

## 8. Rubydex spike (2026-08-23)

Cloned `Shopify/rubydex` at `d7c7656` (0.2.6 crate, 0.4.0 gem), built the Rust CLI, and
wrote a 50-line Rust driver against the crate — **no Ruby toolchain involved**. Machine:
8-core Apple Silicon, warm cache, release build.

### What it is

- Pure-Rust `rlib` (`ruby-prism`, `ruby-rbs`, a Cypher parser); the Ruby gem is a thin
  FFI over it (`rdx_graph_new / resolve / free` is the whole `-sys` surface). The MCP
  server, linter, `index_workspace` (Bundler gem discovery), and the fuzzy search all live
  on the **Ruby** side.
- Two phases: per-document **indexing** into a `LocalGraph` (a pure function of
  `(uri, source)`), then a global **resolution** worklist that mints declarations, resolves
  constants, linearizes ancestors. IDs are deterministic hashes (`DeclarationId` from the
  FQN, `DefinitionId` from uri+offset+name) — persistence-friendly by construction.
- Indexes: class/module/singleton, `def` (params, visibility, `def self.`/`def Foo.`),
  constants, ivars/cvars/gvars, `attr_*`, `alias`/`alias_method`, include/prepend/extend,
  `module_function`, `private_constant`, constant aliases; RBS core/stdlib/workspace.
  **Not**: `define_method`, `delegate`, `scope`, `has_many`, `Struct.new`, `Class.new`.
- `MethodRef` = name + location + receiver **only if it is a constant**. Method
  references are collected and never resolved (`resolution.rs` has no code path for
  them). No position→node query; no ranking; no Sorbet anywhere (zero issues mention
  sigs or RBI — their direction is RBS).

### Measurements

| corpus | files | lines | cold index | cold resolve | RSS | edit one file → re-resolve |
|---|---:|---:|---:|---:|---:|---|
| rails | 3.3k | 0.5M | 0.66 s | 0.69 s | 144 MB | `AR::Base` +class: 43 ms + 380 ms |
| discourse | 11.3k | 1.3M | 1.75 s | 0.63 s | 315 MB | `User` +class: 156 ms + 87 ms |
| all `~/code/lib/ruby` | 34k | — | 3.8 s | 1.6 s | 846 MB | — |
| GitLab | 31.4k | 3.2M | 8.0 s | 3.6 s | 706 MB | `User` +class: **687 ms + 980 ms** |

Two things the table hides:

- **A no-op re-index still costs a resolve pass** — 177 ms on rails, 845 ms on GitLab for
  an unchanged file. The maintainer's own issue [#960](https://github.com/Shopify/rubydex/issues/960)
  calls the invalidation "fundamentally flawed" (no no-op skipping, full traversal per
  change, cascades). Confirmed.
- **Reference volume**: GitLab holds 3.08M method refs and 664k constant refs for 168k
  definitions — 18 refs per def. rq's "refs are ~10× defs" estimate was low.
- Indexing runs on all cores but wall ≈ user time: the serial main-thread merge is the
  bottleneck, so more cores won't help the cold path much.

Linear extrapolation to the design point (10M lines ≈ 3.1× GitLab, ~100k files): **~35 s cold,
~2.2 GB resident per process, ~5 s per edit of a central model, ~10M reference rows** —
per worktree, per tool, rebuilt at every boot. Shopify's own persistence prototype
([PR #1009](https://github.com/Shopify/rubydex/pull/1009), rkyv snapshot) came in at a
2.4 GB archive with a 14 s write and was sent back as "too broad to review."

### Roadmap state

The three issues that matter — persistence [#957](https://github.com/Shopify/rubydex/issues/957),
incremental redesign [#960](https://github.com/Shopify/rubydex/issues/960), DSL IR
[#958](https://github.com/Shopify/rubydex/issues/958) — were opened together on
2026-07-28/29 as a post-LSP-migration reset. All labelled `hard`, all unassigned, zero
discussion. Ten releases in 105 days, but the recent ones are linter/Cypher/config, not
these. Worktrees: no issue. Ranking/confidence: no issue. Sorbet: no issue.

### Decision: lift, don't depend, don't wait

- **Don't wait.** What is plausibly 12 months out is per-workspace snapshot persistence
  and some DSL modeling. What is not on any list: cross-worktree sharing, ranked or
  confidence-graded answers, Sorbet sig/RBI ingestion, Ruby-free operation (their
  consumers are the gem, Ruby LSP, and a Ruby MCP server that needs `bundle install`).
  Those are the actual requirements.
- **Don't depend on the `Graph`.** It is the in-memory whole-program model that a 10M-line
  repo punishes, its API is `pub` but 0.2.x-experimental, and every change we need
  (content-keyed facts, receiver shape on `MethodRef`, DSL expansion, persistence) is a
  change to *their* model — i.e. a fork with extra steps.
- **Lift, with attribution (MIT):**
  - `docs/ruby-behaviors.md` — an 1,800-line spec of Ruby's naming, scoping, mixin,
    visibility, alias, and singleton semantics. This is the conformance document we'd
    otherwise spend weeks rediscovering.
  - `ruby_indexer_tests.rs` (5.4k lines) + `resolution_tests.rs` as a conformance corpus
    to port; `graph.rs`'s incremental tests as the invalidation edge-case list.
  - The **Name** model (`str + parent_scope + nesting`) and the worklist constant
    resolution in `resolution.rs`; the definition/declaration split; deterministic hashed
    IDs; ancestor linearization order `[prepends, self, includes, superclass]`.
  - Optionally, `indexing::index_source` / `LocalGraph` as a **Phase 1 prototype** of the
    blob layer to validate the content-addressed design in days rather than weeks — then
    replace it with our own extraction that carries receiver shape and DSL facts.
- **Contribute upstream where cheap** and off the critical path (e.g. receiver shape on
  `MethodRef`) — goodwill, and it makes a future re-convergence possible.

## 9. Cost–benefit: should we build it?

### Costs

- **Build**: ~3 focused solo months to a measurably-better engine (Phases 0–4), with the
  usual stretch for hardening. Opportunity cost: that time doesn't go to rq/rwr.
- **Maintenance**: a semantic engine tracks Ruby grammar (delegated — Prism is Shopify's
  parser and CRuby's default), Rails DSL drift, and Sorbet/RBS formats. Bounded but real,
  and it lands on one person.
- **Peer projects**: Shopify has a funded team on Rubydex; the honest risk is not that they
  ship our tool but that "good enough" per-workspace persistence shrinks the pain gap for
  ordinary repos. The 10M-line/many-worktree case stays outside their model regardless.
- **Capped downside**: Phase 0 is 1–2 weeks and its main artifact — the TracePoint gold
  set + baseline harness — is independently useful (it can benchmark *any* Ruby nav tool,
  including ruby-lsp 0.27 against 0.26 on any corpus). If the gate fails, that's the
  total spend.

### What it buys over existing tools, at the design point

A 10M-line Rails monorepo with partial Sorbet typing (say ~30 %), many worktrees, and
agents as the primary consumers. That scale is the aspiration this is built toward, not
a repo in hand — the numbers below are extrapolations from §8, marked as such.

| Incumbent | At that scale | Ours |
|---|---|---|
| ruby-lsp 0.27 / Rubydex | ~35 s cold + ~2.2 GB **per worktree, per tool, per boot** (extrapolated §8); ~5 s per central-file edit; method refs unresolved; needs project Ruby + `bundle install` | index once per machine (blob-addressed), then ms-scale; refs receiver-narrowed with confidence; static binary, no bundle |
| Sorbet LSP | covers the typed 30 %; class edits → slow path; one workspace; refs need typed receivers; metaprog answers land in `.rbi` files | whole repo incl. `typed: false`; consumes the same sigs/RBIs but answers *at the model*; per-worktree cheap |
| rq / rg | name-level only — no resolution, no references, no hierarchy | position→meaning, refs, MRO; rq stays the fuzzy name front |
| Serena / MCP wrappers | bounded by the server underneath (= ruby-lsp) | is the server underneath |

The agent-side payoff is the quantified one: structure-addressed navigation cuts tokens
12–38 % and lifts SWE-Bench 1.2–5 pts (CODESTRUCT); every wrong goto-definition an agent
follows costs a file-read-and-retry loop. At monorepo agent volume that is a daily,
compounding tax — and precise references on *untyped* Ruby (impact analysis, safe rename,
"who calls this") exist in **no** current tool.

**Recommendation: yes, gated.** Run Phase 0 against GitLab as the largest available
proxy: if ruby-lsp 0.27 is unusable there (memory/boot × worktrees) or our ladder beats its
top-1 on the gold set, proceed; otherwise stop having spent two weeks and keep the
harness. The two failure modes this guards against: building on momentum (rq's own
ROADMAP discipline), and discovering post-hoc that "good enough" already existed.

## 10. Dead-code candidates (Rubydex) — assessment

`dead_code_candidates` merged 3 days ago ([#1010](https://github.com/Shopify/rubydex/pull/1010)):
every constant-like declaration (class/module/constant/alias) with **zero resolved
constant references** — methods excluded *by design* (rubydex can't attribute method
calls, so called and uncalled both read zero). Working-set semantics: delete, re-index,
call again until empty.

Measured on discourse (11k files): 3,580 candidates in **0.7 ms** after the 1.3 s
index+resolve. Composition: 315 anonymous (`Class.new`), and of 3,265 named, **2,442
(75 %) are migrations** — invoked by runtime convention, never referenced. Spot-checking
the 787 non-migration survivors: scheduled jobs (directory discovery), settings
validators (`"#{setting}_validator".camelize` — the constant is *constructed*, `rg`
finds nothing either), scorables (registry/inheritance). So the reference precision is
fine; what's missing is **Rails-convention knowledge**, and that's a filter layer, not
an engine change.

Read: genuinely useful primitive, same shape as the reaper skill's bucketing but computed
in milliseconds. Two implications:

- **For other projects today**: the 50-line Rust driver from the spike + a convention
  filter (migrations, jobs, validators, serializer/strategy registries) is a usable
  constant-level dead-code tool *now* — a weekend, no engine required. Method-level dead
  code remains out of reach until something attributes method calls to declarations.
- **For the engine**: dead-code becomes one cheap query over the same facts — and with
  receiver-attributed method refs it extends to methods, which is where legacy-repo debt
  actually lives. Ship it as `<tool> dead [--scope DIR]` with rwr-style full-disclosure
  buckets (convention-invoked / string-referenced / spec-only / truly-unreferenced).
  Worth noting: `rdx query` (Cypher), `rdx lint`, and the skill registry show Shopify is
  also aiming Rubydex at agent tooling — another reason the differentiated layers
  (persistence, worktrees, method attribution, ranking) are the right ground to hold.
