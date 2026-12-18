#!/usr/bin/env python3
"""Score `trekr --def` against what Ruby actually dispatched.

    script/trace_gold.rb   # in a bootable app, writes the gold set
    script/gold.py /tmp/trekr-gold.ndjson

Every accuracy number this project has published came from a hand audit of a
sample. This one comes from runtime truth: a TracePoint recorded, for a few
hundred real call sites, which method Ruby resolved to and where it is defined
(`script/trace_gold.rb`). Here we ask trekr the same question and compare.

**Verdicts.**
  correct     trekr resolved, and its site is the file and line Ruby used.
  wrong       trekr resolved, and pointed somewhere else. The costly one.
  ambiguous-wrong
              trekr answered `ambiguous`, listed the definitions it beat, and
              picked the wrong one. Not a confident error (DEC-027).
  residue-hit trekr declined to resolve but offered the truth as a candidate.
  residue     trekr declined and did not offer it.
  missed      trekr found no name at that position at all.

Wrong and residue are not the same failure and are never blended: a ranked "I
am not sure, here are eight" is the product working as designed, and a
confident wrong answer is not.

Scoring spawns one process per site and each rebuilds the tree, so a sample is
the default. `SAMPLE=0` scores everything.
"""

import collections, json, os, random, re, subprocess, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.environ.get("TREKR_BIN") or os.path.join(ROOT, "target/release/trekr")
# A measurement is not a use of trekr: keep it out of the usage counts (DEC-931).
os.environ["TREKR_USAGE"] = "off"
SAMPLE = int(os.environ.get("SAMPLE", "300"))
# Which checkout answers a position inside a gem. Unpinned, trekr picks the app
# that most recently indexed the gem — deterministic given a store, but it moves
# as you work, and that moved a published gem figure by three points between
# runs (session 23). A measurement pins it; the product does not (DEC-029).
CONTEXT = os.environ.get("CONTEXT")
# App sites are the point, so they were all scored when a corpus had 63 of
# them. A real app has thousands, and each site costs a process, so they are
# sampled too — with the same seed, so the sample is a fixed one.
APP_SAMPLE = int(os.environ.get("APP_SAMPLE", "0"))
SEED = int(os.environ.get("SEED", "12"))
# Where to write one verdict per scored site, to diff two builds site by site.
VERDICTS = os.environ.get("VERDICTS")
# The traced checkout, so a miss prints relative to it. A Rails app's misses
# are under `app/`, a gem's are not.
GOLD_ROOT = os.environ.get("GOLD_ROOT")
# When this many sites in a row from the start all fail, the run is measuring
# the setup (a store it cannot open, a path it refuses), not the engine.
FAIL_FAST = 20

try:
    sys.stdout.reconfigure(line_buffering=True)
except AttributeError:
    pass


def ask(site):
    """Ask trekr, distinguishing an empty answer from a dead process.

    `--def` aborted with a stack overflow on three real positions and the
    scorer recorded it as "missed", the same verdict as an honest "no name
    here". A crash is a different fact and gets its own one.
    """
    spec = f"{site['file']}:{site['line']}:{site['col']}"
    argv = [BIN, "--def", spec, "--json"]
    if CONTEXT:
        argv += ["--context", CONTEXT]
    done = subprocess.run(argv, capture_output=True, check=False)
    # A signal killed it. Negative on Unix, and the only genuinely alarming
    # outcome here.
    if done.returncode < 0:
        return "crashed"
    # trekr's own "could not serve" — for these sites, a file in no indexed
    # checkout (Ruby's stdlib). A defined answer, not an error, and counting it
    # as a crash is how three of them looked like a live P0.
    if done.returncode == 2:
        return "not-indexed"
    try:
        return json.loads(done.stdout)
    except json.JSONDecodeError:
        return "crashed"


def hits(answer_sites, site):
    """Does any reported site name the file and line Ruby really used?"""
    for reported in answer_sites or []:
        # Relative to its `root` since DEC-076; older builds wrote it absolute.
        path = os.path.join(reported.get("root") or "", reported.get("path") or "")
        if os.path.realpath(path) != os.path.realpath(site["def_file"]):
            continue
        # A definition's recorded line can differ by one from Ruby's, which
        # reports the `def` keyword's line for some macro-defined methods.
        if abs(int(reported.get("line", -99)) - int(site["def_line"])) <= 1:
            return True
    return False


# Methods Rails writes at boot. Runtime truth points at the *generator* —
# `attribute_methods.rb`, `association.rb`, `enum.rb` — because that is where
# the `define_method` ran. trekr points at the macro that caused it:
# `belongs_to :supplier`, `enum :status`, the schema column. Those are
# different answers to different questions, and the macro is the one a person
# wants, so these are scored as their own bucket rather than blended in.
# The line Ruby ran is the only thing this needs to look at. What replaced an
# allowlist of three Rails files: that enumeration was never a principle, it
# missed `define_method` and `delegate` generators entirely, and it is what made
# session 29's model callbacks unscoreable.
SPEC_FILE = re.compile(r"(^|/)(spec|test)/|_spec\.rb$|_test\.rb$")
WRAPPER = re.compile(r"/sorbet-runtime-[^/]+/")
PLAIN_DEF = re.compile(r"^\s*def\s+[A-Za-z_\[]")


def truth_is_generated(site, cache={}):
    """Is the line Ruby ran a `def`, or something that *made* a method?

    A fact about the gold entry alone — it never looks at trekr's answer, which
    is what keeps it from excusing a wrong one.

    A `def` inside a `class_eval` heredoc is *generated*, and it does not always
    announce itself at the front: Rails writes `def build_#{name}(*args)`, whose
    first characters are an ordinary method name. Testing the keyword alone
    called two of those written definitions and turned two declaration answers
    into errors — which is what the one run beside the old test was for.
    """
    path, line = site.get("def_file", ""), int(site.get("def_line", 0))
    if path not in cache:
        try:
            cache[path] = open(path, encoding="utf-8", errors="replace").read().split("\n")
        except OSError:
            cache[path] = []
    lines = cache[path]
    text = lines[line - 1] if 0 < line <= len(lines) else ""
    if not PLAIN_DEF.match(text):
        return True
    return "#{" in text


def candidate_rank(site, answer):
    """1-based position of the true definition among the ranked candidates.

    The number the ranking features are for: a residue answer is only useful
    if the right guess is near the top of the list a reader actually scans.
    """
    for i, candidate in enumerate(answer.get("candidates") or [], 1):
        if hits([candidate.get("site", {})], site):
            return i
    return None


def verdict(site, answer):
    """One call site's outcome, split so that distinct realities do not share a name.

    Two published numbers have already been wrong because this function mapped
    unlike things to one bucket: a dead process scored `missed`, and an answer
    in `db/schema.rb` scored `residue`. Each verdict below is a claim that the
    realities inside it are the same reality.
    """
    if answer in ("crashed", "not-indexed"):
        return answer
    # trekr's own failure (`{"error", "kind", "code"}`): no answer to score.
    if isinstance(answer, dict) and "error" in answer and "code" in answer:
        return f"error:{answer.get('kind') or 'unknown'}"
    # sorbet-runtime replaces every `sig`'d method with a wrapper, and the
    # trace sees the wrapper's line — the same few lines for every method — so
    # the truth is not the method at all. A harness gap, kept out of the table.
    if WRAPPER.search(site.get("def_file", "")):
        return "wrapped"
    if not answer or answer.get("reason") == "no name at this position":
        return "no-name"

    # Not an engine verdict at all: the harness put the column on a different
    # token than the one Ruby dispatched, so whatever trekr says is an answer
    # to a different question. Counting these as engine errors overstates the
    # error rate and hides a fixable defect in the gold set.
    if answer.get("name") and answer["name"] != site["method"]:
        return "column-mismatch"
    # `scope = super`: the traced name is on the line once, as the local the
    # call's value is written to. A variable is never what Ruby dispatched.
    if answer.get("under") == "variable":
        return "column-mismatch"

    reported = answer.get("definition") or []
    if answer.get("status") == "resolved" or reported:
        if hits(reported, site):
            return "correct"
        # trekr's own disclosure, corroborated on the gold side. Both halves
        # are needed: the label alone would excuse every wrong macro answer,
        # and the gold check alone cannot tell a declaration from a miss.
        if answer.get("kind") == "declaration" and truth_is_generated(site):
            return "declaration"
        # Right method, wrong location, is not the same failure as resolving to
        # a different method: one is a location bug, the other a resolution bug.
        if answer.get("owner") and answer["owner"] == site.get("owner"):
            return "right-owner-wrong-site"
        # The product's claim is about *confident* answers, and `ambiguous`
        # exists precisely to withhold that confidence (DEC-027). An answer
        # that named its competitors and pointed at the wrong one is a
        # different failure from one that stood behind a single site, so it
        # gets its own verdict rather than inflating the headline.
        if answer.get("status") == "ambiguous":
            return "ambiguous-wrong"
        return "wrong"

    candidates = [c.get("site", {}) for c in answer.get("candidates") or []]
    if hits(candidates, site):
        return "residue-hit"
    offered_kinds = [c.get("kind") for c in answer.get("candidates") or []]
    if "declaration" in offered_kinds and truth_is_generated(site):
        return "declaration-offered"
    # Two coverage gaps, not a coverage gap and a ranking gap. Session 20
    # raised the candidate cap to 500 and this bucket did not shrink by a
    # single site: the truth is not in the pool at all, so no ordering can
    # reach it. It differs from `nothing-known` only in that *something* with
    # that name was found.
    return "residue-truth-absent" if candidates else "residue-nothing-known"


def in_checkout(path, known={}):
    """Is this file inside a git checkout? Cached per directory walked."""
    walked, at = [], os.path.dirname(os.path.realpath(path))
    while at not in known:
        walked.append(at)
        if os.path.exists(os.path.join(at, ".git")):
            known[at] = True
        elif os.path.dirname(at) == at:
            known[at] = False
        else:
            at = os.path.dirname(at)
    for dir in walked:
        known[dir] = known[at]
    return known[at]


def main(path):
    gold = [json.loads(line) for line in open(path)]
    gold = [g for g in gold if g.get("def_file", "").endswith(".rb")]
    # Session 15 needed a checkout root here, to tell an in-app answer from a
    # gem one — a proxy for "is this a declaration" that trekr now answers
    # itself. Nothing needs the root any more, and `checkout_root` goes with it.
    # App sites are the point and there are few, so all of them are scored;
    # the gem floor is sampled, because each site costs a tree rebuild.
    app = [g for g in gold if g["scope"] == "app"]
    gems = [g for g in gold if g["scope"] != "app"]
    if APP_SAMPLE and len(app) > APP_SAMPLE:
        random.Random(SEED).shuffle(app)
        app = app[:APP_SAMPLE]
    if SAMPLE and len(gems) > SAMPLE:
        random.Random(SEED).shuffle(gems)
        gems = gems[:SAMPLE]
    # A site in no checkout — an installed gem's file — is answered only when
    # the store has indexed an app that uses its gem, or CONTEXT pins one;
    # otherwise trekr refuses it, scored `error:not_a_repo`.
    outside = sum(not in_checkout(site["file"]) for site in app + gems)
    if outside and not CONTEXT:
        print(f"warning: {outside} of {len(app) + len(gems)} gold sites are in no git checkout; "
              "unless the store indexed their app, set CONTEXT to it", file=sys.stderr)
    if not os.path.exists(BIN):
        sys.exit("build first: make release")

    results = []
    ranks = []
    for i, site in enumerate(app + gems, 1):
        answer = ask(site)
        results.append((site, verdict(site, answer)))
        if i == min(FAIL_FAST, len(app) + len(gems)) and all(
            v.startswith("error:") for _, v in results
        ):
            first = answer.get("error") if isinstance(answer, dict) else ""
            sys.exit(f"the first {i} sites all failed ({results[0][1]}): {first}")
        if isinstance(answer, dict):
            site["_answer"] = {k: answer.get(k) for k in ("status", "confidence", "resolved_via")}
        scored = results[-1][1] not in ("column-mismatch", "wrapped")
        rank = candidate_rank(site, answer) if scored and isinstance(answer, dict) else None
        if rank:
            ranks.append((site["scope"], rank))
        if i % 50 == 0:
            print(f"  … {i}/{len(app) + len(gems)}")

    order = [
        "correct",
        "residue-hit",
        "declaration",
        "declaration-offered",
        "right-owner-wrong-site",
        "residue-truth-absent",
        "residue-nothing-known",
        "wrong",
        "ambiguous-wrong",
        "no-name",
        "not-indexed",
        "crashed",
        "column-mismatch",
        "wrapped",
    ]

    def report(label, rows):
        if not rows:
            return
        # A bad gold column is a defect in the harness, not an outcome for the
        # engine, so it is reported beside the table and kept out of its
        # denominator rather than counted as an error.
        harness = sum(1 for _, v in rows if v == "column-mismatch")
        wrapped = sum(1 for _, v in rows if v == "wrapped")
        scored = [r for r in rows if r[1] not in ("column-mismatch", "wrapped")]
        tally = collections.Counter(v for _, v in scored)
        total = len(scored) or 1
        print(f"\n{label} — {total} scored call sites")
        width = max(len(k) for k in order)
        errors = sorted(k for k in tally if k.startswith("error:"))
        for key in order + errors:
            if key not in ("column-mismatch", "wrapped") and tally[key]:
                print(f"  {key:<{width}}  {tally[key]:>4}  {100 * tally[key] / total:>5.1f}%")
        found = tally["correct"] + tally["residue-hit"]
        print(f"  {'found the definition':<{width}}  {found:>4}  {100 * found / total:>5.1f}%")
        print(f"  {'confidently wrong':<{width}}  {tally['wrong']:>4}  "
              f"{100 * tally['wrong'] / total:>5.1f}%")
        if harness:
            print(f"  ({harness} excluded: the gold column names a different token)")
        if wrapped:
            print(f"  ({wrapped} excluded: the trace saw sorbet-runtime's wrapper, not the method)")

    app_rows = [(s, v) for s, v in results if s["scope"] == "app"]
    report("APP CODE", app_rows)
    report("  of which the truth is a written `def`",
           [r for r in app_rows if not truth_is_generated(r[0])])
    # Broader than the old "Rails-generated" split, and more accurate: it now
    # catches `define_method`, `delegate`, and an app's own generators too.
    report("  of which the truth is generated",
           [r for r in app_rows if truth_is_generated(r[0])])
    # A gem's own suite calls into it from its specs, where the receiver is
    # usually RSpec's; split so the library's figure is not the DSL's.
    specs = [r for r in app_rows if SPEC_FILE.search(r[0]["file"])]
    if specs and len(specs) < len(app_rows):
        report("  of which the call site is a spec", specs)
        report("  of which the call site is not a spec",
               [r for r in app_rows if not SPEC_FILE.search(r[0]["file"])])
    report("GEM CODE (the floor)", [(s, v) for s, v in results if s["scope"] != "app"])
    # `super` sites, wherever they are: traced since the engine modelled them.
    report("SUPER SITES", [(s, v) for s, v in results if s.get("super")])

    if VERDICTS:
        with open(VERDICTS, "w") as out:
            for site, why in results:
                spec = f"{site['file']}:{site['line']}:{site['col']}"
                out.write(json.dumps({"site": spec, "method": site["method"],
                                      "super": bool(site.get("super")),
                                      "scope": site["scope"], "verdict": why,
                                      **site.get("_answer", {})}) + "\n")

    if ranks:
        print("\nranking quality, where the truth was offered as a candidate:")
        for label, want in (("app", "app"), ("gem", None)):
            rows = [r for scope, r in ranks if (scope == "app") == (want == "app")]
            if not rows:
                continue
            first = sum(1 for r in rows if r == 1)
            top3 = sum(1 for r in rows if r <= 3)
            mrr = sum(1 / r for r in rows) / len(rows)
            print(f"  {label:<4} {len(rows):>4} offered   #1 {100 * first / len(rows):>5.1f}%"
                  f"   top-3 {100 * top3 / len(rows):>5.1f}%   MRR {mrr:.3f}")

    misses = [
        (s, v)
        for s, v in app_rows
        if v
        in (
            "wrong",
            "ambiguous-wrong",
            "right-owner-wrong-site",
            "no-name",
            "residue-truth-absent",
            "residue-nothing-known",
            "crashed",
            "not-indexed",
            "column-mismatch",
        )
    ]
    if misses:
        print("\nevery app-code miss, which is the part worth reading:")
        for site, why in sorted(misses, key=lambda r: (r[0]["file"], r[0]["line"])):
            where = (os.path.relpath(site["file"], GOLD_ROOT) if GOLD_ROOT
                     else site["file"].split("/app/")[-1])
            print(f"  {why:<8} {where}:{site['line']}:{site['col']:<3} {site['method']:<18}"
                  f" → {os.path.basename(site['def_file'])}:{site['def_line']}")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "/tmp/trekr-gold.ndjson")
