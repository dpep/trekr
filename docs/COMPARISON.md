# How trekr compares

Each engine is asked `textDocument/definition` over LSP at call sites whose
answer Ruby itself recorded: the TracePoint gold set
([BASELINE.md](BASELINE.md#runtime-truth-the-tracepoint-gold-set-session-12)).
`script/compare.py` produces every row. Latest run: **2026-12-16**, the released
trekr **0.11.1**, on gold sets traced the same day.

**correct@1** means the first location returned is the file and line Ruby ran
(±1). **wrong@1** means the engine answered and the first location is
something else. **found** means the truth appears anywhere in the answer.
**Ready** runs from launch to the end of indexing, either on a checkout the
engine has never indexed (**cold**) or launched again (**restart**). **Warm**
is the median latency of one request. **RSS** is peak memory, including child
processes.

## discourse — 500 app-code sites, public

| engine | answered | correct@1 | wrong@1 | found | ready, cold | ready, restart | warm | RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| trekr 0.11.1 | **88.6 %** | **80.6 %** | **8.0 %** | **81.4 %** | **6.7 s** | **0.02 s** | 7.0 ms | **370 MB** |
| ruby-lsp 0.26.9 | 64.0 % | 50.2 % | 13.8 % | 56.2 % | 16 s | 16 s | **0.65 ms** | 940 MB |

trekr is right at 156 sites where ruby-lsp is not, and ruby-lsp at 4 where
trekr is not. Of the 40 sites where trekr's first location is wrong, ruby-lsp
answers nothing at 28, is also wrong at 10, and is right at 2.

**ruby-lsp answers faster here**: 0.65 ms to trekr's 7.0 ms. trekr's 2026-10-02
build took 0.73 ms in the same rounds, so this is a regression. It falls on the
first request after a file is opened; asked again, trekr answers in 0.6 ms.
Most of it was one query, rewritten since 0.11.1: timed on its own over 80
discourse files, that first request went from 6.6 ms to 1.4 ms. The table keeps
the release's number.

trekr declines a call it could not resolve when its best guess is a weak one
(DEC-443). With every guess shown (`unresolved: peek`), it answers 97.0 %, is
right at 81.4 % and wrong at 15.6 %.

## mastodon — 500 app-code sites, public

| engine | answered | correct@1 | wrong@1 | found | ready, cold | ready, restart | warm | RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| trekr 0.11.1 | **82.0 %** | **62.8 %** | **19.2 %** | **65.0 %** | 3.5 s | **0.01 s** | 1.8 ms | **330 MB** |
| ruby-lsp 0.26.11 | 72.8 % | 49.2 % | 23.6 % | 56.8 % | 10 s | 10 s | **0.92 ms** | 680 MB |
| ruby-lsp 0.27.0.beta5 (Rubydex 0.4.4) | 69.0 % | 45.6 % | 23.4 % | 54.6 % | **3.0 s** | 3.0 s | 1.5 ms | 520 MB |

A narrower lead. mastodon calls more through untyped receivers (serializer
`object`, controller `params`, association readers) and declares more of its
methods through Rails (`scope`, `belongs_to`, columns in `db/schema.rb`), which
this scorer counts against an answer that names the declaration: 64 of trekr's
96 wrong@1 are such declarations. The Rubydex-based beta answers less often
than 0.26 and is right less often.

**Where ruby-lsp is better.** It is right at 15 sites where trekr is not; trekr
is right at 83 where ruby-lsp is not. ruby-lsp answers an untyped call with
whatever defines that name, so it wins when the name is rare: `uri_for`,
`silenced?`, `uses`. trekr declines 12 of the 15. With `unresolved: peek`,
trekr is right at 65.6 %, at the price of 32.8 % wrong. ruby-lsp also answers in
half the time, and the beta is ready sooner than a cold trekr.

## widget_shop — 63 sites, private

| engine | answered | correct@1 | wrong@1 | found | ready, cold | ready, restart | warm | RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| trekr 0.11.1 | **100 %** | **67 %** | 33 % | **67 %** | 2.7 s | **0.01 s** | 0.54 ms | 280 MB |
| ruby-lsp 0.26.11 † | 78 % | 49 % | 29 % | 54 % | 7.0 s | 7.0 s | **0.27 ms** | 540 MB |
| ruby-lsp 0.27.0.beta5 (Rubydex) † | 56 % | 35 % | 21 % | 38 % | 1.9 s | 1.9 s | 1.8 ms | 370 MB |
| Sorbet 0.6.13439, as configured | 13 % | 0 % | **13 %** | 0 % | 0.82 s | 0.82 s | 0.32 ms | **150 MB** |
| Sorbet 0.6.13439, `--typed=true` | 59 % | 19 % | 40 % | 19 % | **0.60 s** | 0.60 s | **0.27 ms** | **150 MB** |

† Run on a worktree without `sorbet/` and with byte-identical app code, where
trekr scores the same.

20 of trekr's 21 wrong@1 here are Rails-generated methods. trekr answers with
the macro (`belongs_to :supplier`), and the scorer wants the `define_method`
inside Rails, so its wrong@1 is high by construction. No file in this app has
a `# typed:` sigil, so Sorbet as configured resolves no method calls.

## LSP features offered

What each server offers in its `initialize` response, plus anything it registers
later, read off the wire by `script/compare.py --features`. **An offer is not a
measure of quality**: only `definition` is scored on this page.

| feature | trekr 0.11.1 | ruby-lsp 0.26.11 | ruby-lsp 0.27.0.beta5 | Sorbet 0.6.13439 |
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
| signature help | — ⁴ | yes | yes | experimental ² |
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
⁴ Built since 0.11.1 (DEC-895), along with completion of keyword arguments and
instance variables.

**ruby-lsp offers the most**: formatting, code lens, semantic tokens, inlay
hints, folding and selection ranges are its alone here. trekr alone offers call hierarchy and
declaration; only Sorbet offers type definition. "Pushed" diagnostics arrive
unasked, without an entry in the response. No feature here depends on what the
client supports: each server offers the same list to a client that declares no
capabilities.

## Where trekr's wrong@1 comes from

Every wrong@1 and unanswered site, by root cause (`wrong@1 / none`):

| cause | discourse | mastodon | fix |
| --- | ---: | ---: | --- |
| a generated method, answered by its declaration (column, `belongs_to`, `scope`, `after_save`) | 23 / 0 | 64 / 0 | by construction |
| a forwarded call, answered with the method it sends to first (DEC-211), or with its own line in a multi-line `delegate` | 3 / 0 | 17 / 0 | by choice |
| untyped receiver, and the first candidate is another class's method | 0 / 39 | 5 / 74 | partly a general rule |
| a call on `self` whose class is incomplete or unknown (a `params do` contract, `routes.draw do`, a concern nothing includes), and the first candidate is another class's method | 9 / 1 | 7 / 0 | a general rule, not yet |
| `include Singleton`: `.instance`, and what is called on it | 0 / 0 | 0 / 10 | fixed after 0.11.1 (DEC-897) |
| metaprogramming trekr does not model (SiteSetting, route helpers, `composed_of`) | 0 / 17 | 0 / 6 | route helpers after 0.11.1 (DEC-902); the rest by construction |
| resolved, to the wrong method (a nil receiver, a subclass's override, a plugin's `prepend`, a module only the specs prepend) | 5 / 0 | 3 / 0 | the specs' module (DEC-896) and the plugins' `prepend` (DEC-901) after 0.11.1; the rest partly a general rule |

A residue — trekr unsure — carries a confidence counted on gold sets (DEC-442):
0.7 when the call is on `self` or the name has at most three definitions, 0.2
otherwise. The LSP returns a residue's guesses only at 0.5 or above (DEC-443).
Of the sites it declines for that reason, the guess would have been wrong at 38
of 42 on discourse and 68 of 82 on mastodon. The 0.7 was generous to a call on
`self` when no candidate belongs to that class: all 16 in the fourth row
carried it. After 0.11.1, one on a `self` nothing names carries 0.2 (DEC-900).

## Reading the numbers

* **Only the first location is scored.** trekr's `status`, `confidence` and
  `kind` are discarded. A declaration answer, meaning the macro or column that
  defined a method, counts as wrong@1. BASELINE.md scores trekr on its own
  terms.
* **500 sites is a sample.** The 95 % interval on each percentage is about ±4
  points, and on widget_shop's 63 sites about ±12. Two engines asked the same
  sites compare more tightly than that.
* **On the same sites, trekr is level with its 2026-10-02 build**, not ahead of
  it. That build scores 80.6 % correct@1 and 6.8 % wrong@1 on this discourse
  sample, and 62.8 % and 19.6 % on this mastodon one. discourse's extra wrong@1
  is six attribute calls now answered with their column in `db/structure.sql`
  (DEC-480), which this scorer counts as wrong, and one nil receiver.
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
* **mastodon is upstream `2f40549d4`**, discourse `d55f1dcce56`. The bench
  corpus at `~/code/lib/ruby/mastodon` cannot boot (no `config/*.yml`, `bin/`
  or `.ruby-version`), so the engines ran on a full checkout.
* **The machine was busy**: Apple M2, 8 cores, load average 4–46. Each timing is
  the median of 4 interleaved rounds. The first ran under the heaviest load and
  was several times slower than the rest, which agree closely. Compare timings
  within a table. trekr's RSS is a cold run's; restarted, it peaks at 210 MB on
  discourse. Accuracy moved by at most one site between rounds.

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

widget_shop works the same way as discourse, on a clone and its SQLite
database: use `script/exercise_widget_shop.rb`, `--sample 0`, `--engine sorbet
--engine sorbet-typed`, and `--rewrite-root <worktree>` for the copy without
`sorbet/`. widget_shop isn't published. A ruby-lsp run writes a git-ignored
`.ruby-lsp/` and, through ruby-lsp-rails, bootsnap cache under `tmp/`.
