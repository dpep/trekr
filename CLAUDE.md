# trekr development conventions

`trekr` is a **Ruby code-intelligence engine** — position→meaning and
definition→references for massive legacy Rails monorepos, agent-first. Read
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) before anything else: the layers,
what is built, and how it was measured. [docs/DECISIONS.md](docs/DECISIONS.md)
carries what was considered and why. [docs/PLAN.md](docs/PLAN.md) is the
original research and phase plan — historical now, but still where the read on
the other engines (Ruby LSP / Rubydex / Sorbet) lives. Keep the docs in sync
with the code in the same commit, rq/rwr style.

## First principles

- **Measured, or it didn't happen.** Every precision or performance claim traces to
  a run (the TracePoint gold set, the bench corpora). Negative results get written
  down so they aren't re-proposed. Numbers keep the sig figs they earned.
- **Three layers, strictly separated** (PLAN §4): blob layer (facts as a pure
  function of content, keyed by git blob OID, SQLite WAL), tree layer (per-checkout
  assembly: constants, MRO, method tables — cheap to rebuild, memoized), resolve+rank
  (receiver ladder, confidence, explain). Cross-layer leaks are the failure mode
  Glean/Kythe warn about.
- **Full disclosure, ranked.** A definition answer carries a `status`
  (`resolved`, `ambiguous`, `residue`, or why there is no answer yet), and one
  that names a definition says how it got there (`resolved_via`) and how sure
  it is (`confidence`). Residue still returns ranked candidates with the
  reason. Nothing silently dropped, nothing silently promoted.
- **Ruby-free, bundle-free, daemon-free engine.** Prism (`ruby-prism` crate) parses;
  no project Ruby, no `bundle install`, no bootable app. Resident processes (a
  future LSP front) are thin fronts over the on-disk state, never the owner of it.
- **Agent/script-friendly CLI** (rq house rules): `--json`/`--ndjson` everywhere,
  stable field names, meaningful exit codes, `--explain`.

## Lifting from neighbors

- **Rubydex (MIT, with attribution)**: `docs/ruby-behaviors.md` is the conformance
  spec; `ruby_indexer_tests.rs`/`resolution_tests.rs` are the corpus to port; take
  the Name model (str + parent_scope + nesting), worklist constant resolution,
  ancestor order `[prepends, self, includes, superclass]`. Do NOT depend on its
  `Graph` (in-memory, unpersisted — PLAN §8).
- **rwr** (`~/code/lib/rust/rwr`): Prism node machinery (`src/pattern/generated.rs`),
  `hierarchy/`, `sigs.rs`, `resolve_type`, mmap+rayon walker. Copy with a pointer to
  the source, extract a shared crate only at a second consumer.
- **rq** (`~/code/lib/rust/rq`): store/identity conventions, CLI affordances,
  DECISIONS.md discipline. No schema compatibility required.

## Navigate with rq

Find definitions in this repo with `rq`, not `rg`: `rq resolve_at`,
`rq 'Store::init'`, `rq --symbols src/tree/mod.rs`. `rg` is for free text.
When rq misses or ranks the definition you meant below #1, note the query and
what you expected in your report, so it reaches rq's miss log.

## Toolchain

Rust, single crate until there's a concrete reason to split. `cargo` is keg-only:
`/opt/homebrew/opt/rustup/bin/cargo` (or add to PATH). Gate before commit:
`script/check.sh` — released CHANGELOG sections unchanged since their
tag, `cargo fmt --check`, `cargo clippy --all-targets -- -D
warnings`, `cargo test`, `cargo doc` with warnings denied, then the VS Code
extension's unit tests (`npm test` in
`editors/vscode`, installing its deps on first run). No test is known to
fail on load alone. A test about something in flight waits for it to say
where it is — stderr (`Said`), a pause it opens (`Gate`), the log — and
never sleeps until it should be there. `TREKR_TEST_SLACK=3` stretches every
wall-clock bound the e2e suites take through `support::patient`, and a
new upper bound goes through it too.

**Every file is read through `scan::read_source` or `scan::read_text`**:
bounded, regular files only, because a checkout's file may be a pipe or a
link to `/dev/zero`. `clippy.toml` refuses `std::fs::read` and
`read_to_string`; a test file allows them at its top.

**Every thread comes from `stack`** (`stack::spawn`, `spawn_scoped`,
`pool`): any thread may walk a deeply nested tree, and a stack overflow
aborts the process (DEC-894). `clippy.toml` refuses the std and rayon
constructors.

**Before a release, and after touching `src/serve/` or `editors/vscode/`:**
`script/check.sh --e2e` (or `TREKR_CHECK_E2E=1`, or `make vscode-test`), which
adds the extension's e2e suite in a real VS Code against the debug build. It
downloads VS Code once, so it is not in the commit gate — and that is how its
hover assertion sat red on `main` through a release. `release` runs
`script/check.sh` as its gate, so `export TREKR_CHECK_E2E=1` in the local
`.release.conf` makes every release run it.

**Never hand-copy a dev build over `/opt/homebrew/bin/trekr`.** It is Homebrew's
symlink into the Cellar; replacing it with a real file breaks `brew link` at the
next release, which someone else then has to repair. Verify against
`target/release/trekr` directly — every measurement script here already takes a
`TREKR_BIN`. If a dev build genuinely has to be the one on `PATH`:

```sh
brew unlink trekr   # …verify…   then:   brew link trekr
```

## Testing

- **Corner cases go in `tests/testbed/`** — a directory of Ruby files plus an
  `expected` file, picked up automatically by one harness. Adding a case is
  dropping in files, no Rust. See `tests/testbed/README.md`; the rule that
  matters is that every case is checked against a build with the fix removed,
  because a case that passes both ways is worse than none.
- **An extraction change bumps the store version** (`schema::VERSION`).
  `tests/extraction.golden` holds each testbed input's stored facts, hashed;
  output that moves without a bump fails, and a bump says to regenerate with
  `UPDATE_GOLDEN=1 cargo test --lib extraction_matches_its_golden`. A new
  testbed input fails too, until that regeneration records it (no bump).
  **An extraction change lands its testbed input one commit earlier**: the
  Ruby source, its `expected` holding only what passes today, and the golden
  regenerated. The change's own commit then shows a hash *move*, which asks
  for the bump, and adds the new assertions. Landed together, the input is
  only a new golden line, and a change the existing corpus does not
  exercise slips past without a bump (107bf53 shipped only because
  a7cec68's bump rode the same release).
- **`tests/json-shapes.golden` pins the `--json` output's shape**: every
  field path the testbed's answers reach, per command, the JSON types seen
  there, and the values of a closed vocabulary (`status`, `resolved_via`,
  `under`, `tier`, `kind`, `entry_point`). A field that changes type or vanishes, or a
  value renamed or added, fails the testbed; when
  the change is meant (or only adds fields), regenerate with
  `UPDATE_GOLDEN=1 cargo test --test testbed` — and update
  [docs/OUTPUT.md](docs/OUTPUT.md), the field reference, in the same commit;
  `every_golden_field_is_documented` fails on a field it never names.
- **`tests/dead.golden` pins `--dead . --json`**, hashed, on every testbed
  case that asserts `--dead`; a change of behaviour names the cases it
  moved. Same regeneration as the JSON shapes.
- **Every golden at once:** `UPDATE_GOLDEN=1 cargo test --lib --test testbed`
  (after the store bump, when one is due), then read the diff.
- **A fast path that narrows, caches or keeps an analysis lands with an
  oracle test that it equals the slow path.** DEC-942's kept placements
  (`tree/placed.rs`: kept, mapped and fresh agree under random edits),
  DEC-922's holders (`extenders_match_each_class_sides_lookup_chain`) and
  DEC-945's narrowed def scopes (`a_def_alone_reaches_what_the_whole_file_does`)
  are its instances.
- Fixture repos under `tests/fixtures/`, generic names (`Widget`, `HandlerA`) —
  public repo, nothing employer-identifying.
- **A unit test's directory is `testing::Scratch`**: removed when the test
  passes, kept and named when it fails, as `tests/support` keeps the e2e
  suites'.
- Verify through `cargo test`, not hand-run binaries; e2e drives the built binary
  with an isolated DB env var and a temp repo.
- Bench corpora (large, real): `~/code/lib/ruby/rails`, `~/code/lib/ruby/discourse`,
  `~/code/lib/ruby/mastodon`. Ranking/scale checks belong there, not in unit tests.
- **After touching mixin order, concerns, or what `self` is in a module, run
  `script/fuzz_mixins.py [SEED] [COUNT]`**: it generates programs and compares
  ancestors, instance side, class side, and whose method a call on `self`
  runs from each body shape, with what Ruby answers. A fix to one side has
  missed the other.
- **Past the blob layer, a module's `ClassMethods`-ness and the classes `self`
  can be are asked of the tree** (`holders_of`, `is_concern_class_methods`,
  `resolve::self_is`), never decided from a name or a nesting (DEC-903).
  `tests/layers.rs` refuses a `"ClassMethods"` literal outside `src/extract/`
  and `src/tree/`; the extractor's is a hint, made before any tree exists.
  `RUBY` must have activesupport; it is not in the gate.
- **After touching how routes under conditions are settled, run
  `script/fuzz_routes.py [SEED] [COUNT]`**: it draws generated route files
  with Rails under every value of their conditions and compares the routes
  `--def` offers. `RUBY` must have actionpack and railties; not in the gate.
- Accuracy is `script/gold.py` against the TracePoint gold set
  ([BASELINE.md](docs/BASELINE.md)) — widget_shop's, and a gem's own suite via
  `make gold-gem GEM=…`; the other engines are scored by `script/compare.py`
  against the same sites over LSP ([COMPARISON.md](docs/COMPARISON.md)), which
  shows the latest run only — a re-run replaces the tables; git keeps the old.
- How soon an unindexed checkout answers right is `script/first_answer.py`:
  two builds taking turns on gold sites, a fresh store each (DEC-963). Run it
  after touching what a first index reads first. Not in the gate.
- Cost is `script/resources.py run --bin base=OLD --bin new=NEW --out x.json`:
  instructions, peak footprint and stdout hash per CLI query, an LSP session's
  steady and peak footprint, and the store's bytes, per corpus, interleaved;
  `script/resources.py compare BASE.json NEW.json` flags a move past 5 %. Not
  in the gate.

## Landing changes

Solo repo: no PRs, commit directly to `main`, small logically-connected commits,
behavior or structure but not both. `CHANGELOG.md` gets its entry in the commit
that earns it, under `## Unreleased`.

**Fix rounds take fixes; features take their own branch and hunt.** A fix
round accepts only a change that makes a hunt finding pass. A new code path —
a probe, a JSON field, a flag — goes on a branch with its own hunt. 0.8.7's
freshness work landed in a fix window, carried three silent wrong answers,
and came back out as four reverts.

**A CHANGELOG line claims only what a test pins.** A headline ahead of the
code is the overclaim the hunts keep finding (five in the 0.8.7 cycle): narrow
the line to what a test checks, or write the test.

**A scripted edit must fail loudly when its anchor is gone.** Session 32 shipped
five user-facing commits with no changelog, because three `str.replace` calls
targeted `## Unreleased` after a release had renamed that heading — and a
`replace` that matches nothing is a silent success. Same shape as a test that
asserts against a file the fixture does not create: it passes, and it proves
nothing. Assert the anchor before replacing, and when appending to a section
that may not exist, create it.

**Pre-1.0, prefer the clean break over the compatibility shim.** Rename, remove
and reshape toward the surface the tool should have; do not carry aliases or
deprecation paths. The changelog says what a user must *do*, and that is the
whole migration. `--serve` became `--lsp` this way. This stops at 1.0.

Released now — crates.io, `brew install dpep/tools/trekr`, and the `trekr`
plugin in the public `dpep/claude` marketplace — so a change that alters the built binary
earns a version bump (patch or minor; see `/semver`). Releases go through the
`release` script and are supervisor-driven: keep `## Unreleased` accurate and
leave the cutting to them. CI runs on **ubuntu**, so macOS-only correctness is
not correctness.

**The VS Code extension ships separately**, as `dpep.trekr` on the Marketplace,
and `release` does not publish it. When `editors/vscode/` changes for users:
bump `editors/vscode/package.json`'s version, add an entry to
`editors/vscode/CHANGELOG.md`, `npm --prefix editors/vscode run package`, then
`npx @vscode/vsce publish --packagePath editors/vscode/trekr-<version>.vsix`
(after a one-time `vsce login dpep`; the Marketplace verifies each upload for a
few minutes). A server-only change needs no extension release — the extension
runs whatever `trekr` is installed.
