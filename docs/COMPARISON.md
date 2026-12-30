# How trekr compares

Each engine is asked `textDocument/definition` over LSP at call sites whose
answer Ruby itself recorded: the TracePoint gold set
([BASELINE.md](BASELINE.md#runtime-truth-the-tracepoint-gold-set-session-12)).
`script/compare.py` produces every row. Every trekr row, and ruby-lsp 0.26's
on discourse, mastodon and rails: **2026-12-30**. The rows marked § are
**2026-12-21**'s: the same versions, not run again. trekr is 0.12.4 with
DEC-963, the change after it to what a first index reads first; the released
0.12.4 answers every site the same.

**correct@1** means the first location returned is the file and line Ruby ran
(±1). **wrong@1** means the engine answered and the first location is
something else. **found** means the truth appears anywhere in the answer.
**Ready** runs from launch to the end of indexing, either on a checkout the
engine has never indexed (**cold**) or launched again (**restart**). **Warm**
is the median latency of one request. **Peak RSS** is the largest resident
set of the server and every process it started, sampled every 0.2 s; for
trekr it counts the pages of its store the server has mapped, which
footprint does not ([What 0.12.2 costs](#what-0122-costs-against-0121)).

## discourse — 500 app-code sites, public

| engine | answered | correct@1 | wrong@1 | found | ready, cold | ready, restart | warm | peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| trekr | **88.2 %** | **81.0 %** | **7.2 %** | **81.8 %** | **5.6 s** | **0.01 s** | 1.4 ms | **260 MB** |
| ruby-lsp 0.26.9 | 64.0 % | 50.2 % | 13.8 % | 56.2 % | 16 s | 16 s | **0.67 ms** | 930 MB |

trekr is right at 156 sites where ruby-lsp is not, and ruby-lsp at 2 where
trekr is not; trekr declines both. Of the 36 sites where trekr's first
location is wrong, ruby-lsp answers nothing at 27 and is also wrong at 9.

**ruby-lsp answers faster**: 0.67 ms to trekr's 1.4 ms.

**An editor does not wait for "ready"**: trekr answers from what it has read
so far, the open files' surroundings first. Asked from an empty store, 13 of
18 sites had the right definition within a second (DEC-963).

trekr declines a call it could not resolve when its best guess is a weak one
(DEC-443). With every guess shown at 0.12.2 (`unresolved: peek`), it answers 97.0 %, is
right at 81.8 % and wrong at 15.2 %.

## mastodon — 500 app-code sites, public

| engine | answered | correct@1 | wrong@1 | found | ready, cold | ready, restart | warm | peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| trekr | **84.4 %** | **66.2 %** | **18.2 %** | **68.0 %** | 3.8 s | **0.01 s** | 1.1 ms | **210 MB** |
| ruby-lsp 0.26.11 | 72.8 % | 49.2 % | 23.6 % | 56.8 % | 13 s | 13 s | **0.93 ms** | 740 MB |
| ruby-lsp 0.27.0.beta5 (Rubydex 0.4.4) § | 69.0 % | 45.6 % | 23.4 % | 54.6 % | **3.0 s** | 3.0 s | 1.4 ms | 490 MB |

A narrower lead. mastodon calls more through untyped receivers (serializer
`object`, controller `params`, association readers) and declares more of its
methods through Rails (`scope`, `belongs_to`, columns in `db/schema.rb`, route
helpers), which this scorer counts against an answer that names the
declaration: 67 of trekr's 91 wrong@1 were such declarations at 0.12.2. The
Rubydex-based beta answers less often than 0.26 and is right less often.

**Where ruby-lsp is better.** It is right at 9 sites where trekr is not; trekr
is right at 94 where ruby-lsp is not. ruby-lsp answers an untyped call with
whatever defines that name, so it wins when the name is rare: `silenced?`,
`uses`, `reload`. trekr declines all 9. The beta is ready sooner than a cold
trekr; per request, ruby-lsp 0.26 is slightly faster (0.93–0.98 ms to
1.1 ms).

## widget_shop — 63 sites, private

| engine | answered | correct@1 | wrong@1 | found | ready, cold | ready, restart | warm | peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| trekr | **100 %** | **67 %** | 33 % | **67 %** | 2.3 s | **0.01 s** | 0.37 ms | 170 MB |
| ruby-lsp 0.26.11 † § | 78 % | 49 % | 29 % | 54 % | 8.3 s | 8.3 s | 0.24 ms | 540 MB |
| ruby-lsp 0.27.0.beta5 (Rubydex) † § | 56 % | 35 % | 21 % | 38 % | 2.1 s | 2.1 s | 1.5 ms | 360 MB |
| Sorbet 0.6.13439, as configured § | 13 % | 0 % | **13 %** | 0 % | **0.73 s** | 0.73 s | **0.14 ms** | 160 MB |
| Sorbet 0.6.13439, `--typed=true` § | 59 % | 19 % | 40 % | 19 % | 0.82 s | 0.82 s | 0.22 ms | **150 MB** |

† Run on a copy without `sorbet/` and with byte-identical app code, where
trekr scores the same.

20 of trekr's 21 wrong@1 here are Rails-generated methods. trekr answers with
the macro (`belongs_to :supplier`), and the scorer wants the `define_method`
inside Rails, so its wrong@1 is high by construction. No file in this app has
a `# typed:` sigil, so Sorbet as configured resolves no method calls.

## rails — 500 framework sites, public

Call sites in Rails' own `lib/` code, traced from Active Record's suite on
SQLite. Framework code, not an app: the callers are the framework's internals.

| engine | answered | correct@1 | wrong@1 | found | ready, cold | ready, restart | warm | peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| trekr | 79.8 % | **67.8 %** | **12.0 %** | 71.6 % | 3.3 s | **0.01 s** | **1.2 ms** | **190 MB** |
| ruby-lsp 0.26.11 | **86.0 %** | 60.4 % | 25.6 % | **72.2 %** | 6.4 s | 6.4 s | 1.4 ms | 500 MB |
| ruby-lsp 0.27.0.beta5 (Rubydex 0.4.4) § | 79.4 % | 56.0 % | 23.4 % | 69.2 % | **2.3 s** | 2.3 s | 2.7 ms | 430 MB |

trekr is right at 63 sites where ruby-lsp is not, and ruby-lsp at 26 where
trekr is not; trekr declines 23 of those and is wrong at 3. Against the beta,
72 to 13. Of trekr's 60 wrong@1, ruby-lsp is also wrong at 48, answers nothing
at 9 and is right at 3.

**Where trekr's wrong@1 comes from here** differs from the apps':

* **`require`, 23 sites.** Which `Kernel#require` runs depends on what was
  loaded first: 25 of the 29 `require` sites ran the wrapper Ruby 3.4's
  `bundled_gems.rb` installs under Bundler, 4 ran Zeitwerk's. trekr answers
  Zeitwerk's (right at 4, wrong at 23); ruby-lsp answers all 29 and is right
  at none. Without the 29, trekr's wrong@1 is 37 of 471 (7.9 %).
* **A call on `self` that a subclass overrides, 14.** The abstract adapter
  calls `check_version`, `translate_exception` or `connected?`, and the SQLite
  adapter's override runs; `Reflection` and `Key` do the same. trekr answers
  the method in the class it is reading.
* **An untyped receiver, 13**: the first candidate is another class's method
  (`compact_blank` in Action Controller's parameters, `where` before the
  encryption module that wraps it).
* **Generated, 8, wrong by construction**: `before_destroy` from
  `define_model_callbacks`, the query cache's `class_eval` wrappers, a
  `delegate`, and two methods Minitest's `stub` replaced.
* Two more: a method defined in both branches of an `if` on Ruby's version,
  and `Set#freeze` in the `set` gem where Ruby ran its own.

## ruby-lsp — 500 Sorbet-typed sites, public

Call sites in ruby-lsp's own `lib/`, traced from its Minitest suite. 100 of
its 103 non-test files are `typed: true` or `strict`, with RBS-comment
signatures and the standard `sorbet-runtime`. It is ruby-lsp's own code in
Shopify's Sorbet style, so it is home ground for ruby-lsp and Sorbet, if it
favours anyone.

| engine | answered | correct@1 | wrong@1 | found | ready, cold | ready, restart | warm | peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| trekr | 73.4 % | **62.0 %** | **11.4 %** | 63.0 % | 2.0 s | **0.01 s** | **0.59 ms** | **120 MB** |
| ruby-lsp 0.26.11, as configured § | 31.8 % | 3.2 % | 28.6 % | 13.0 % | 3.7 s | 3.7 s | 0.96 ms | 290 MB |
| ruby-lsp 0.26.11, without Sorbet § | **98.8 %** | 61.6 % | 37.2 % | **74.2 %** | 4.5 s | 4.5 s | 1.3 ms | 280 MB |
| ruby-lsp 0.27.0.beta5 (Rubydex 0.4.4), as configured ‡ § | 45.6 % | 4.2 % | 41.4 % | 11.4 % | 2.7 s | 2.7 s | 1.7 ms | 290 MB |
| Sorbet 0.6.13055, as configured § | 97.4 % | 60.0 % | 37.4 % | 60.0 % | **0.22 s** | 0.30 s | 2.1 ms | 160 MB |

‡ 70 of its wrong@1 are the same method in the installed beta gem's copy of
ruby-lsp, which Rubydex indexes beside the checkout.

**As configured, ruby-lsp leaves this code to Sorbet.** With `sorbet-static`
in the bundle, in a `typed: true` file it declines a call on `self` and keeps
only candidates inside gems, leaving the app's own methods to Sorbet; it
answers a third of the sites, and mostly with a gem's method of that name. Run without Sorbet
(`RUBY_LSP_BYPASS_TYPECHECKER`), it answers almost all of them.

**Sorbet answers a gem's method with its RBI**: 139 of its 187 wrong@1 point
into `sorbet/rbi/gems/` (most into Prism's), 31 are `require` in its own
`kernel.rbi`, and one is a shim. That is wrong by construction here, as
trekr's declaration answers are on the apps. Without them Sorbet is wrong at
16 sites.

trekr is right at 29 sites where Sorbet is not, and Sorbet at 19 where trekr
is not; trekr declines 15 of those and is wrong at 4. Against ruby-lsp
without Sorbet, 19 to 17, and trekr declines all 17. Of trekr's 57 wrong@1,
Sorbet is also wrong at 52 and right at 4; ruby-lsp without Sorbet is wrong
at 55.

**Where trekr's wrong@1 comes from here:**

* **`require`, 31 sites**, every one: Ruby 3.4 ran the wrapper
  `bundled_gems.rb` installs under Bundler, and trekr answers the
  `require-hooks` gem's. Without them, trekr's wrong@1 is 26 of 469 (5.5 %).
* **Bundler and RubyGems, 8**: `Bundler.with_original_env`,
  `Bundler.settings` and the like land in the Ruby's own copy where the
  bundle's `bundler` 4.0.3 ran: trekr does not index the locked `bundler`
  (PLAN).
* **A call on `self` that a subclass overrides, 7**: `Document` calls
  `parse!`, `locate_node` or `syntax_error?` and `RubyDocument`'s runs;
  `Entry#signatures` is abstract.
* **Stubs and shims, 6, wrong by construction**: 4 calls that landed in a
  Mocha stub from the suite (the sampler's test-double filter knows RSpec's
  and WebMock's), and 2 methods answered with the RBI shim that declares
  them.
* **An untyped receiver, 4**: `to_s` answered with RBS core's `String`, `gem`
  with Tapioca's.
* One more: `flat_map(&:mixin_operations)`, answered with its own line.

## What moved since 0.11.1

0.11.1, 0.12.1 and 0.12.2 were run on the same sites in the same rounds.
0.12.1 and 0.12.2 answer every site alike.

* **mastodon, 14 sites gained, 11 lost.** `.instance` of an `include
  Singleton` class and the `uri_for` called on it (10, DEC-897); two
  serializer `object.unavailable?` calls, Parslet's `subtree`, and an `id`
  in a module. Lost: `resources` and `resource` inside `routes.draw do`,
  which 0.11.1 guessed right at 11 sites. 0.12.2 grades a call on a `self`
  no class names as an untyped one, 0.2 (DEC-900), and declines it, as it
  now declines the `get`, `namespace` and `configure do`'s `config` that
  0.11.1 guessed wrong. Three route helpers 0.11.1 left unanswered are
  answered with their route (DEC-902), which this scorer counts as wrong.
* **mastodon again, at 0.12.4: 14 sites more right, none more wrong.**
  Calls in a routes block, a routes file `draw` reads and `configure do`
  resolve to Rails' methods: every `resources` and `resource` 0.12.2 lost is
  back.
* **discourse, 3 gained, 1 lost.** `MessageBus.publish` and
  `DiscourseEvent.trigger` no longer land in a module only the specs prepend
  (DEC-896), and a plugin's `prepend` is followed (DEC-901). Lost: `any?` on
  an untyped chain in a serializer block, now declined, as is a
  `raw_changed?` in a plugin's `validate` block 0.11.1 had wrong.

## LSP features offered

What each server offers in its `initialize` response, plus anything it registers
later, read off the wire by `script/compare.py --features`. **An offer is not a
measure of quality**: only `definition` is scored on this page.

| feature | trekr 0.12.4 | ruby-lsp 0.26.11 | ruby-lsp 0.27.0.beta5 | Sorbet 0.6.13439 |
| --- | --- | --- | --- | --- |
| definition | yes | yes | yes | yes |
| declaration | yes | — | — | — |
| type definition | — | — | — | yes |
| references | yes | yes ¹ | yes ¹ | yes |
| implementation | yes | — | — | yes |
| call hierarchy | yes | — | — | — |
| type hierarchy | — | yes | yes | — |
| hover | yes | yes | yes | yes |
| completion | yes | yes | yes | yes |
| signature help | yes | yes | yes | experimental ² |
| document symbols | yes | yes | yes | yes |
| workspace symbols | yes | yes ¹ | yes ¹ | yes |
| document highlight | yes | yes | yes | experimental ² |
| document link | yes | yes | yes | — |
| diagnostics | pushed | yes | yes | pushed |
| rename | — | yes ¹ | yes ¹ | yes |
| formatting | — | yes ³ | yes ³ | — |
| range formatting | — | yes | yes | — |
| on-type formatting | — | yes | yes | — |
| code actions | — | yes | yes | yes |
| code lens | — | yes | yes | — |
| semantic tokens | — | yes | yes | — |
| inlay hints | — | yes | yes | — |
| folding ranges | — | yes | yes | — |
| selection ranges | — | yes | yes | — |

¹ Only in a bundle without Sorbet: with `sorbet-static` in it, ruby-lsp offers
none of the three and leaves them to Sorbet.
² Behind `--enable-all-experimental-lsp-features`.
³ Only with a formatter (RuboCop or Syntax Tree) in the bundle.

**ruby-lsp offers the most**: formatting, code lens, semantic tokens, inlay
hints, folding and selection ranges are its alone here. trekr alone offers call hierarchy and
declaration; only Sorbet offers type definition. "Pushed" diagnostics arrive
unasked, without an entry in the response. No feature here depends on what the
client supports: each server offers the same list to a client that declares no
capabilities.

## Where trekr's wrong@1 comes from

Every wrong@1 and unanswered site, by root cause (`wrong@1 / none`), classified
by hand at 0.11.1 and moved site by site to 0.12.2 (0.12.4 has since resolved
mastodon's routes and `configure` blocks, in the fourth row):

| cause | discourse | mastodon | fix |
| --- | ---: | ---: | --- |
| a generated method, answered by its declaration (column, `belongs_to`, `scope`, `after_save`, a route helper's route) | 23 / 0 | 67 / 0 | by construction |
| a forwarded call, answered with the method it sends to first (DEC-211), or with its own line in a multi-line `delegate` | 3 / 0 | 17 / 0 | by choice |
| untyped receiver, and the first candidate is another class's method | 0 / 40 | 3 / 74 | partly a general rule |
| a call on `self` whose class is incomplete or unknown (a `params do` contract, `routes.draw do`, `configure do`, a concern nothing includes) | 8 / 2 | 2 / 15 | a general rule, not yet |
| metaprogramming trekr does not model (SiteSetting, `composed_of`) | 0 / 17 | 0 / 3 | by construction |
| resolved, to the wrong method (a nil receiver, a subclass's override) | 2 / 0 | 2 / 0 | partly a general rule |

A residue — trekr unsure — carries a confidence counted on gold sets (DEC-442):
0.7 when the call is on a `self` some class names, or the name has at most
three definitions, 0.2 otherwise. The LSP returns a residue's guesses only at
0.5 or above (DEC-443). Of the sites it declines for that reason, the guess
would have been wrong at 40 of 44 on discourse and 66 of 87 on mastodon.

## What 0.12.2 costs, against 0.12.1

`script/resources.py`, both releases interleaved: medians of 3 runs per
query and of 3 LSP sessions, and of 5 cold indexes per corpus. Load was 4–5
for the LSP sessions and 5–8 for the CLI; instructions and footprint hold
under load where wall time does not. Instructions are retired
instructions; megabytes are **peak footprint** (`phys_footprint`), not RSS.
k32 is generated: 32k classes, a concern in every 50th.

| corpus | cold index, instructions | cold index, peak footprint | LSP session, instructions | LSP footprint, steady | LSP footprint, peak | store |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| graphql | 23.4 → 21.6 G (−8 %) | 110 → 118 MB (**+7 %**) | 9.2 → 7.8 G (−16 %) | 57 → 40 MB | 69 → 51 MB | 30 MB |
| rails | 52.5 → 49.1 G (−6 %) | 159 → 168 MB (**+5.5 %**) | 6.8 → 6.2 G (−9 %) | 92 → 42 MB | 96 → 61 MB | 80 MB |
| discourse | 92.2 → 86.3 G (−6 %) | 240 → 181 MB (−25 %) | 27.0 → 23.8 G (−12 %) | 117 → 78 MB | 155 → 126 MB | 130 MB |
| k32 | 9.2 → 8.9 G (−3 %) | 110 → 101 MB (−8 %) | 1.8 → 1.7 G (−4 %) | 37 → 23 MB | 40 → 29 MB | 19 MB |

Every `--def`, `--refs` and `--dead` query in the script takes 0–61 % fewer
instructions and no more footprint; a no-op `--index` takes 3–9 % more, on
a base of 0.1–0.4 G. The store is the same size to 0.3 %.

**Two moves are regressions**: graphql's and rails' cold index peak higher,
every run of 0.12.2 above every run of 0.12.1. The cause is Prism 2.3's
per-parse arena (DEC-941, which measured rails' rise at +7 to +19 MB).
Bisected by builds between the releases, graphql's rise is all at 7f36562c,
the move to Prism 2.3 (100 → 121 MB against the commit before it), and it
grows with parse threads (`TREKR_JOBS` 1: +2 MB; 2: +5 MB; 4 and 8: +16–17
MB): memory held by parses running at once. discourse's and k32's cold
peaks fall all the same; discourse's runs spread widely (152–188 MB).

**Footprint and RSS measure different things.** RSS counts the store's pages
the server has mapped, which the system can drop at no cost; footprint
counts what the process holds. On discourse the comparison's restarted
server peaks at 166 MB of RSS over 500 files; the script's session, over
fewer, peaks at 126 MB of footprint and settles at 78 MB.

## Reading the numbers

* **Only the first location is scored.** trekr's `status`, `confidence` and
  `kind` are discarded. A declaration answer, meaning the macro or column that
  defined a method, counts as wrong@1. BASELINE.md scores trekr on its own
  terms.
* **500 sites is a sample.** The 95 % interval on each percentage is about ±4
  points, and on widget_shop's 63 sites about ±12. Two engines asked the same
  sites compare more tightly than that.
* **A call through `delegate` answers the method it sends to first**
  (DEC-211), and the delegate second. Ruby's trace records the delegate, so
  `Model.where` scores wrong@1 and found.
* **Ready ends at the engine's own `$/progress` end.** Sorbet reports no
  progress, so for Sorbet it ends at its last message before 25 s of silence.
  trekr's cold run starts from an empty store and indexes the app and its
  gems; before that finishes it already answers from what it has read and says
  those answers are partial (DEC-322), which is not counted here. ruby-lsp's
  composed bundle was already installed; a first-ever run that must install
  gems takes minutes.
* **A gem or stdlib file counts as the same file in any install** of that
  version, whichever platform it was built for, because ruby-lsp runs from its
  own gem home.
* **ruby-lsp runs the version the project pins**: 0.26.9 on discourse.
  mastodon pins none, so it gets the newest stable, 0.26.11. 0.27 is still a
  beta. It can't run on discourse honestly, because `--beta` re-resolves all
  300 gems with pre-releases allowed, which moves the files the gold set points
  into. On mastodon its composed bundle adds only ruby-lsp, ruby-lsp-rails and
  rubydex.
* **Sorbet runs in the project's own bundle**, frozen.
* **The gold sets are traced differently.** discourse's comes from a script
  that drives the app and its bundled plugins (`script/exercise_discourse.rb`).
  mastodon's comes from 5,850 examples of its own suite (models, services,
  workers, `requests/api`, controllers, serializers, policies, validators,
  presenters and `lib`), and excludes call sites under `spec/`, in templates,
  and calls that landed in an RSpec stub. 181 examples failed, most because no
  frontend was built; a failing example still records what it ran.
* **rails' gold set comes from Active Record's suite on SQLite**: every
  file `rake test:sqlite3` runs, seed 12, on Ruby 3.4.10 (10,034 tests, 5
  errors: four `dbconsole` tests that expect another working directory and
  one that needs `pg`). The 500 sites are drawn from 82,465 app sites less
  those in or into `activerecord/test/`; they fall in Active Record, Active
  Support, Active Model, and a few in Action Pack and Railties. The bundle
  leaves out the `db`, `job`, `cable`, `storage`, `doc`, `rubocop` and `mdl`
  groups. The beta's composed bundle adds only ruby-lsp, rubydex and rbs to
  it, so the beta is scored on the same gem files. Two sites land in
  Minitest's `stub`, which the sampler's
  test-double filter knows only by RSpec's and WebMock's paths.
* **ruby-lsp's gold set comes from its own Minitest suite**, on Ruby
  3.4.10 where its `.ruby-version` asks for 4.0.5: every
  `test/**/*_test.rb` and `lib/ruby_indexer/test/**/*_test.rb` (Prism's
  fixture tests left out, as its Rakefile does), seed 12. 3,883 runs, 2
  errors: one needs Prism's fixtures submodule, one installs a gem through
  RDoc. The 500 sites are drawn from 2,274 app sites less those in or into
  either `test/`. ruby-lsp's Gemfile names the checkout itself (`gemspec`),
  which ruby-lsp would run as the server, so the released gems run instead
  from the same Gemfile with `gem "ruby-lsp"` pinned in its `development`
  group (which ruby-lsp does not index) and the gemspec's three dependencies
  at the top; every other locked gem is the same. Sorbet is the
  bundle's `sorbet-static`, with the repo's `sorbet/config`. "Without Sorbet"
  sets `RUBY_LSP_BYPASS_TYPECHECKER=1`. Sorbet's cold run starts from an
  empty `sorbet/cache`.
* **mastodon is upstream `2f40549d4`**, rails `646e6c2e48c`,
  discourse `d55f1dcce56`, ruby-lsp `0caadc14`. The bench
  corpus at `~/code/lib/ruby/mastodon` cannot boot (no `config/*.yml`, `bin/`
  or `.ruby-version`), so the engines ran on a full checkout.
* **The 2026-12-30 timings**: Apple M2, 8 cores, one engine at a time. Three
  rounds for each engine, ruby-lsp's after a setup round that composes its
  bundles and is not counted; the load average was 5.6–11 as each round began.
  Each figure is the median of 3, warm latency and peak RSS a cold run's.
  Accuracy was the same in every run. trekr's cold ready took 5.5–6.1 s on
  discourse, 3.5–3.8 s on mastodon, 3.3–3.8 s on rails, 1.5–2.0 s on ruby-lsp
  and 2.3 s on widget_shop; ruby-lsp's 15–16 s, 10–18 s and 6.4–9.9 s on the
  first three. Restarted, trekr peaks at 180 MB on discourse, 120 MB on
  mastodon and 160 MB on rails.
* **A fresh clone wants a `git status` before it is timed.** Its index is
  written in the same moment as its files, so git compares their content on
  every status until one writes the index back, and trekr's never does. That
  was 1–2 s of trekr's cold ready on discourse; an editor's git integration
  settles it (DEC-963).
* **The § rows** were three interleaved rounds on the same machine at load
  3.1–5.4, ruby-lsp again after a setup round. Beside a 2026-12-30 row they
  compare loosely: ruby-lsp 0.26 itself moved from 20 to 16 s on discourse,
  11 to 13 s on mastodon and 8.2 to 6.4 s on rails between the two days.
  ruby-lsp and Sorbet keep no index between runs, so their restart is another
  cold run and the table repeats its number (on ruby-lsp's corpus, Sorbet's
  cold run starts from an empty cache).
* **ruby-lsp's checkout names Ruby 4.0.5; the trace ran 3.4.10.** Every
  engine is given 3.4.10: the others by `RBENV_VERSION`, trekr by the copy's
  `.ruby-version`, which it follows. On 4.0.6 trekr scores 60.2 %, the
  difference being line numbers in another Ruby's standard library.

## Rubydex as a library

It still can't be scored on its own (checked against `rubydex` 0.4.4). A
`MethodReference` has a name, a location and, for a call on `self` or a
constant, a receiver, but no declaration it resolves to; a call on a local
(`w = Widget.new; w.price`) has no receiver. The only `REFERENCES` edge in
`rdx query` runs from a document to a constant. The gem's ruby-lsp add-on needs
ruby-lsp ≥ 0.27.0.beta4, so Rubydex is measured through that beta.

`rdx dead_code` lists classes, modules and constants nothing references, and
never a method, so it has no row in the next section.

## `--dead` against Spoom and sorbet-deadcode — discourse, by git history

Latest run: **2026-12-16**, trekr 0.11.1, Spoom 1.8.14, sorbet-deadcode
`00510d7`, all on Ruby 3.4.10. `script/dead_compare.py` produces every row. The
method is
[BASELINE's session 36](BASELINE.md#dead-code-candidates-validated-against-git-history-session-36):
each tool runs on discourse at `5f3ffdc4a` (2025-08-27), scope `app/models
app/services`; a candidate counts as deleted when today's checkout
(`d55f1dcce56`, 2026-08-25, 6,802 commits later) no longer defines it. The
control is every method in the scope. Candidates are joined to an
inventory of `def`s by `path:line`, so no tool's naming matters. Only
methods are scored.

Two ground truths: **by owner**, the same owner, name and side are still
defined (a method moved to another class counts as deleted); **by name**,
session 36's, a method of that name is defined anywhere. The interval is
Wilson's 95 %.

| set | methods | deleted, by owner (rate, 95 % CI) | lift | deleted, by name | lift |
| --- | ---: | ---: | ---: | ---: | ---: |
| **base rate: every method in scope** | 3,530 | 90 (2.5 %, 2.1–3.1) | 1× | 37 (1.0 %, 0.76–1.4) | 1× |
| trekr: every tier | 1,225 | 49 (4.0 %, 3.0–5.2) | 1.6× | 24 (2.0 %, 1.3–2.9) | 1.9× |
| trekr: `unreferenced` | 156 | 3 (1.9 %, 0.66–5.5) | 0.75× | 3 (1.9 %, 0.66–5.5) | 1.8× |
| trekr: `unreferenced`, `clear` | 32 | 1 (3.1 %, 0.55–16) | 1.2× | 1 (3.1 %, 0.55–16) | 3× |
| trekr: `convention-only` | 285 | 22 (7.7 %, 5.2–11) | 3× | 6 (2.1 %, 0.97–4.5) | 2× |
| trekr: `single-caller` | 704 | 22 (3.1 %, 2.1–4.7) | 1.2× | 13 (1.8 %, 1.1–3.1) | 1.8× |
| trekr: `test-only` | 74 | 2 (2.7 %, 0.74–9.3) | 1.1× | 2 (2.7 %, 0.74–9.3) | 2.6× |
| Spoom | 212 | 8 (3.8 %, 1.9–7.3) | 1.5× | 4 (1.9 %, 0.74–4.8) | 1.8× |
| sorbet-deadcode | 44 | 3 (6.8 %, 2.3–18) | 2.7× | 1 (2.3 %, 0.40–12) | 2.2× |
| sorbet-deadcode: `safe_delete` | 39 | 2 (5.1 %, 1.4–17) | 2× | 1 (2.6 %, 0.45–13) | 2.4× |
| Spoom and sorbet-deadcode | 42 | 3 (7.1 %, 2.5–19) | 2.8× | 1 (2.4 %, 0.42–12) | 2.3× |
| all three (trekr `unreferenced`) | 21 | 1 (4.8 %, 0.85–23) | 1.9× | 1 (4.8 %, 0.85–23) | 4.5× |

**No tool's candidates are told apart from the base rate by this proxy.**
Every interval but two overlaps the base rate's. Discourse deleted 2.5 % of
these methods in a year, so a set of 44 holds about one deletion by chance,
and one more moves its rate by two points. The two that clear the base
rate are both trekr's and neither is a precision claim: `convention-only`
is *more* often deleted by owner (7.7 %), mostly service-object steps
moved between classes (by name, 2.1 %, inside the base interval), and
every tier together, 4.0 %, rides on it.

**Session 36's 19.0 % base rate does not reproduce.** The same commits and
scope give 2.5 % by owner and 1.0 % by name; spot-checked deletions
(`Group#imap_mailboxes`, `ApiKey#at_least_one_granular_scope`) are real.
Its 19.8 % `unreferenced` and 3.3 % `convention-only` came from the build
of `577c996` (2026-08-26) and an instrument that is not in the repo, so which side
differs is not known; BASELINE is left as it stands, and this table is the
one `script/dead_compare.py` reproduces.

### Where the three disagree

Rows matched by `path:line`, every kind; trekr's set is its `unreferenced`
tier (the only one that says nothing names it).

| | trekr | Spoom | sorbet-deadcode |
| --- | ---: | ---: | ---: |
| candidates in scope | 186 (156 methods, 25 constants, 5 classes) | 238 (212 methods, 20 constants, 4 `attr_writer`s, 2 classes) | 60 (44 methods, 16 constants) |
| that tool alone | 30 | 59 | 2 |

All three agree on 35; trekr and Spoom on 121 more; Spoom and
sorbet-deadcode on 23 more; trekr and sorbet-deadcode on none apart.

* **Where Spoom and sorbet-deadcode are wrong and trekr is not.** 57 of
  Spoom's methods and 18 of sorbet-deadcode's 44 (16 of them
  `safe_delete`) are what trekr grades `convention-only`: discourse's
  service DSL (`step :request_challenge`, `policy :invalid_access`) and
  Forwardable's `def_delegator :featured_users, …` name them, and both
  tools miss it. `UserActionManager.topic_rows` and its siblings (4 for
  Spoom, 3 for sorbet-deadcode) are called from a `class_eval` string,
  which trekr reads (testbed 122) and neither other does. `Category::DEFAULT_TEXT_COLORS` is interpolated into a
  rake task's heredoc: trekr does not report it, Spoom calls it dead and
  sorbet-deadcode says `review`.
* **Where trekr is wrong.** `PostAnalyzer#has_oneboxes?` is `unreferenced`,
  `clear`, but `Post` sends it from `%i[… has_oneboxes?].each { |attr|
  define_method(attr) { post_analyzer.public_send(attr) } }` (testbed 912);
  sorbet-deadcode reads the literal list. Spoom's 4 `attr_writer`s are a
  kind trekr never reports (testbed 909).
* **Where name-matching hides a candidate.** 8 of trekr's 32 `clear`
  `unreferenced` methods Spoom calls alive only because a method of the
  same name is called somewhere (`UserStat#update_distinct_badge_count`
  beside the class method of that name; `SpamRule::AutoSilence
  #flagged_post_ids` beside `TrustLevel3Requirements`'). sorbet-deadcode,
  verifying by `rg` for the name, keeps 19 of the 32 for the same reason.

### Mapping `--dead --json` onto sorbet-deadcode's `--intersect`

sorbet-deadcode intersects on `[full_name, kind]`, with `Owner#method` for
every method (`spoom/converter.rb` rewrites Spoom's `Owner::method`).
trekr's `owner` and `name` map onto it as `"#{owner}##{name}"`, and `class`,
`module` and `constant` as `"#{owner}::#{name}"`. Matched by location on
this run, the converted name and kind agree with sorbet-deadcode's on 54
of 55 shared rows and with Spoom's on 179 of 226. Almost every miss is one
case: a method in `class_methods do`, which trekr names
`Reports::Bookmarks::ClassMethods#report_bookmarks` (the module Rails
makes) and both others `Reports::Bookmarks#report_bookmarks`. A converter
would lose:

* the side: neither tool tells `def self.x` from `def x` (312 of trekr's
  1,225 method rows are singleton; 4 owners have both);
* `let`, `subject` and `shared_group`, which have no kind there, and
  `attr_reader`/`attr_writer`, which trekr has no rows for;
* the grading: an intersection keeps membership only, so a converter must
  pick the tiers that mean "dead" (only `unreferenced` does) and drops
  `confidence`, `caveat`, `reason` and the entry-point marks with them.

Spoom's own `--spoom` path in sorbet-deadcode does not run against Spoom
1.8.14 (`Definition::Kind#serialize` is gone; it is `to_s` now), so
`script/spoom_dead.rb` calls Spoom's API itself.

```sh
GEM_HOME=~/.local/share/trekr-compare/spoom gem install spoom -v 1.8.14   # on Ruby >= 3.4
git -C ~/code/lib/ruby/discourse worktree add --detach /tmp/discourse-old 5f3ffdc4a
TREKR_BIN=/opt/homebrew/bin/trekr COMPARE_RUBY=~/.rbenv/versions/3.4.10/bin/ruby \
  COMPARE_GEM_HOME=~/.local/share/trekr-compare/spoom $TREKR/script/dead_compare.py \
  --old /tmp/discourse-old --new ~/code/lib/ruby/discourse --out /tmp/dead-compare
git -C ~/code/lib/ruby/discourse worktree remove /tmp/discourse-old
```

mastodon could not be scored this way: the bench corpus is a one-commit
copy with no history.

## Reproduce

```sh
TREKR=~/code/lib/rust/trekr                # this repo
export TREKR_BIN=/opt/homebrew/bin/trekr   # the release; unset, target/release/trekr
# On Ruby 3.4.10:
GEM_HOME=~/.local/share/trekr-compare/gems      gem install ruby-lsp -v 0.26.11
GEM_HOME=~/.local/share/trekr-compare/gems-beta gem install ruby-lsp -v 0.27.0.beta5

# Gold: discourse on its own Ruby (3.4.10) and bundle, in a clone, so the
# corpus stays clean. Its databases are any Postgres with pgvector and any Redis.
git clone ~/code/lib/ruby/discourse /tmp/discourse && cd /tmp/discourse
export BUNDLE_FROZEN=true PGHOST=127.0.0.1 PGPORT=55439 DISCOURSE_REDIS_PORT=56379 \
  DISCOURSE_MESSAGE_BUS_REDIS_PORT=56379
pnpm install --frozen-lockfile             # Node <= 24; before the migration, which needs it
createdb discourse_development && SKIP_TEST_DATABASE=1 bin/rails db:migrate
TREKR_GOLD=/tmp/gold-discourse.ndjson \
  TREKR_EXERCISE=$TREKR/script/exercise_discourse.rb \
  bin/rails runner $TREKR/script/trace_gold.rb

git -C /tmp/discourse status >/dev/null    # settles the clone's index before timing
# A fresh TREKR_DB is a cold start; run again on it for a restart. ruby-lsp's
# first run installs the project's bundle, hence the long timeout.
export TREKR_RUBY_BIN=~/.rbenv/versions/3.4.10/bin
TREKR_DB=/tmp/trekr-compare/store.db $TREKR/script/compare.py \
  --engine trekr --engine ruby-lsp --timeout 1800 \
  --gold /tmp/gold-discourse.ndjson --root /tmp/discourse --sample 500

# The feature table, one app at a time.
$TREKR/script/compare.py --features --engine trekr --engine ruby-lsp --root /tmp/discourse
```

mastodon runs on its own Ruby, 4.0.6, so its engines need gem homes built for
that ABI, named by `TREKR_COMPARE_GEMS`. Its bundle goes in a path of its own,
**not one that starts with the checkout's path**: `trace_gold.rb` would label
`/tmp/mastodon-bundle` as code of `/tmp/mastodon`. The suite runs against a test
database and Redis database of its own (`TEST_ENV_NUMBER` picks both); it
deletes every key in its Redis database, so give it a server of its own too.
Native gems need `BUNDLE_BUILD__CHARLOCK_HOLMES`, `BUNDLE_BUILD__IDN___RUBY` and
`BUNDLE_BUILD__PG` pointed at Homebrew's icu4c, libidn and Postgres. Homebrew's
libvips is found through `DYLD_FALLBACK_LIBRARY_PATH`; `ruby -S bundle` keeps
that variable, which `/usr/bin/env` would strip.

```sh
git clone https://github.com/mastodon/mastodon /tmp/mastodon && git -C /tmp/mastodon checkout 2f40549d4
export BUNDLE_PATH=/tmp/bundle-mastodon BUNDLE_FROZEN=true RBENV_VERSION=4.0.6 \
  RAILS_ENV=test DB_NAME=mastodon_trekr_gold TEST_ENV_NUMBER=7 \
  DB_HOST=127.0.0.1 DB_PORT=55439 REDIS_HOST=127.0.0.1 REDIS_PORT=56379 \
  DYLD_FALLBACK_LIBRARY_PATH=/opt/homebrew/lib
cd /tmp/mastodon && ruby -S bundle install && ruby -S bundle exec ruby bin/rails db:create db:schema:load
TREKR_GOLD=/tmp/gold-mastodon.ndjson TREKR_MAX=200000 \
  TREKR_EXERCISE=$TREKR/script/exercise_rspec.rb \
  TREKR_SPECS="--seed 12 --exclude-pattern spec/lib/mastodon/cli/**/*_spec.rb spec/models spec/services
    spec/workers spec/requests/api spec/controllers spec/serializers spec/policies spec/validators
    spec/presenters spec/lib" \
  ruby -S bundle exec ruby $TREKR/script/trace_gold.rb

# On Ruby 4.0.6. BUNDLE_PATH stays exported: the engines find the gems by it.
# BUNDLE_FROZEN must not: ruby-lsp composes a bundle of its own.
unset BUNDLE_FROZEN RAILS_ENV
GEM_HOME=~/.local/share/trekr-compare/ruby-4.0/gems gem install ruby-lsp -v 0.26.11
GEM_HOME=~/.local/share/trekr-compare/ruby-4.0/gems-beta gem install ruby-lsp -v 0.27.0.beta5
export TREKR_RUBY_BIN=~/.rbenv/versions/4.0.6/bin TREKR_COMPARE_GEMS=~/.local/share/trekr-compare/ruby-4.0
TREKR_DB=/tmp/trekr-compare/mastodon.db $TREKR/script/compare.py \
  --engine trekr --engine ruby-lsp --timeout 1800 --gold /tmp/gold-mastodon.ndjson \
  --root /tmp/mastodon --sample 500 --exclude spec/
# The beta composes a different bundle, so it gets a copy of the checkout.
cp -R /tmp/mastodon /tmp/beta-mastodon
$TREKR/script/compare.py --engine ruby-lsp-beta --timeout 1800 --gold /tmp/gold-mastodon.ndjson \
  --root /tmp/beta-mastodon --rewrite-root /tmp/beta-mastodon --sample 500 --exclude spec/
```

rails' gold set runs Active Record's own suite through
`script/exercise_minitest.rb`, from the checkout's root, so all of Rails is
app code. The engines get the same `BUNDLE_PATH` and `BUNDLE_WITHOUT`.

```sh
git clone ~/code/lib/ruby/rails /tmp/rails && cd /tmp/rails
export RBENV_VERSION=3.4.10 BUNDLE_PATH=/tmp/bundle-rails \
  BUNDLE_WITHOUT=db:rubocop:mdl:doc:job:cable:storage
ruby -S bundle install
ARCONN=sqlite3 RAILS_MINITEST_PLUGIN=true TESTOPTS="--seed 12" \
  TREKR_LIBS="activerecord/lib activerecord/test" \
  TREKR_TESTS="activerecord/test/cases/**/*_test.rb" TREKR_REJECT="/adapters/(?!sqlite3/)" \
  TREKR_GOLD=/tmp/gold-rails.ndjson TREKR_MAX=200000 \
  TREKR_EXERCISE=$TREKR/script/exercise_minitest.rb \
  ruby -S bundle exec ruby $TREKR/script/trace_gold.rb
TREKR_DB=/tmp/trekr-compare/rails.db $TREKR/script/compare.py \
  --engine trekr --engine ruby-lsp --timeout 1800 --gold /tmp/gold-rails.ndjson \
  --root /tmp/rails --sample 500 --exclude activerecord/test/
```

The gold sets are kept in
`~/.local/share/trekr-compare/gold-2026-12-20/`.

ruby-lsp's own repo is the bench corpus at `~/code/lib/ruby/ruby-lsp`;
`--exclude` both test directories. Its engines need the released server in
place of the checkout (see "Reading the numbers"): a copy of its Gemfile
with `gemspec` replaced, and a `ruby-lsp` on the engine's `PATH` that runs
`bundle exec ruby-lsp` against it, in a `TREKR_COMPARE_GEMS` of its own.

```sh
cp -c -R ~/code/lib/ruby/ruby-lsp /tmp/ruby-lsp && cd /tmp/ruby-lsp   # at 0caadc14
echo 3.4.10 > .ruby-version                # the trace's Ruby, for trekr
export RBENV_VERSION=3.4.10 BUNDLE_PATH=/tmp/bundle-ruby-lsp
ruby -S bundle install
TESTOPTS="--seed 12" TREKR_LIBS="test lib" \
  TREKR_TESTS="test/**/*_test.rb lib/ruby_indexer/test/**/*_test.rb" \
  TREKR_REJECT="^test/fixtures/prism/" TREKR_MAX=200000 \
  TREKR_GOLD=/tmp/gold-ruby-lsp.ndjson TREKR_EXERCISE=$TREKR/script/exercise_minitest.rb \
  ruby -S bundle exec ruby $TREKR/script/trace_gold.rb
# /tmp/rlsp/gems/bin/ruby-lsp: unset GEM_HOME GEM_PATH; BUNDLE_GEMFILE=<the copy>
#   exec ruby -S bundle exec ruby-lsp "$@"   (gems-beta/bin likewise, pinning the beta)
TREKR_COMPARE_GEMS=/tmp/rlsp TREKR_DB=/tmp/trekr-compare/ruby-lsp.db $TREKR/script/compare.py \
  --engine trekr --engine ruby-lsp --engine ruby-lsp-beta --engine sorbet \
  --gold /tmp/gold-ruby-lsp.ndjson --root /tmp/ruby-lsp --sample 500 \
  --exclude test/ --exclude lib/ruby_indexer/test/
```

Its gold set is kept in `~/.local/share/trekr-compare/gold-2026-12-21/`.

widget_shop works the same way as discourse, on a clone and its SQLite
database: use `script/exercise_widget_shop.rb`, `--sample 0`, `--engine sorbet
--engine sorbet-typed`, and `--rewrite-root <worktree>` for the copy without
`sorbet/`. widget_shop isn't published. A ruby-lsp run writes a git-ignored
`.ruby-lsp/` and, through ruby-lsp-rails, bootsnap cache under `tmp/`.
