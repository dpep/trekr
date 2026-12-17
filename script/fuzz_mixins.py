#!/usr/bin/env python3
"""Compare trekr's mixin order with Ruby's on generated programs.

    script/fuzz_mixins.py [SEED] [COUNT]

Each program is a few modules, some of them `ActiveSupport::Concern`s, mixed
into two classes. Ruby says which ancestors each class has and which module's
`m` it runs, on an instance and on the class; trekr is asked the same. A
disagreement is printed, smallest program first, and exits 1. Not part of the
gate: run it after touching how the tree orders mixins (DEC-899).

TREKR_BIN is the trekr to ask (default: target/release/trekr), and RUBY a Ruby
with activesupport installed (default: ruby).
"""

import json
import os
import random
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TREKR = os.path.abspath(os.environ.get("TREKR_BIN", ROOT / "target/release/trekr"))
RUBY = os.environ.get("RUBY", "ruby")

TRUTH = r"""
require "json"
require "active_support"
require "active_support/concern"
own = ->(m, i) { m.to_s[/\A(?:#<Class:)?(P#{i}::[\w:]+)/, 1] }
rows = ARGV.each_with_index.map do |file, i|
  load file
  %w[X Y].to_h do |name|
    c = Object.const_get("P#{i}::#{name}")
    [name, { "ancestors" => c.ancestors.filter_map { |m| own.(m, i) },
             "instance" => own.(c.instance_method(:m).owner, i),
             "class" => own.(c.method(:m).owner, i) }]
  end
rescue StandardError => e
  { "raised" => e.message }
end
puts JSON.dump(rows)
"""


def program(rand, i):
    """One program, and the lines its `new.m` and `.m` calls are on."""
    lines, modules = [f"module P{i}"], []
    for name in "ABCDE"[: rand.randint(2, 5)]:
        lines.append(f"  module {name}")
        concern = rand.random() < 0.6
        if concern:
            lines.append("    extend ActiveSupport::Concern")
        for other in rand.sample(modules, min(len(modules), rand.choice([0, 1, 1, 2]))):
            how = rand.choice(["include", "include", "include", "prepend", "extend"])
            lines.append(f"    {how} {other}")
        if rand.random() < 0.7:
            lines.append("    def m = 1")
        if concern and rand.random() < 0.6:
            lines += ["    module ClassMethods", "      def m = 1", "    end"]
        lines.append("  end")
        modules.append(name)
    for name, parent in (("X", "Root"), ("Y", "X")):
        lines.append(f"  class {name} < {parent}")
        for _ in range(rand.randint(1, 3)):
            how = rand.choice(["include", "include", "prepend", "extend"])
            mixed = rand.sample(modules, rand.choice([1, 1, 2]))
            lines.append(f"    {how} {', '.join(mixed)}")
        lines.append("  end")
    root = ["  class Root", "    def m = 1", "    def self.m = 1", "  end"]
    lines[1:1] = root
    asked = {}
    for name in "XY":
        for side, call in (("instance", f"{name}.new.m"), ("class", f"{name}.m")):
            lines.append(f"  {call} if false")
            asked[name, side] = (len(lines), 2 + len(call))
    return "\n".join([*lines, "end", ""]), asked


def main():
    seed, count = (int(n) for n in (sys.argv[1:] + ["1", "300"][len(sys.argv) - 1 :])[:2])
    rand = random.Random(seed)
    with tempfile.TemporaryDirectory() as home:
        checkout = Path(home, "checkout")
        checkout.mkdir()
        env = {**os.environ, "TREKR_DB": f"{home}/t.db", "TREKR_LOG": "off", "TREKR_USAGE": "off"}

        def run(*command):
            done = subprocess.run(command, cwd=checkout, env=env, capture_output=True, text=True)
            if not done.stdout.strip():
                sys.exit(f"{command[0]} said nothing ({done.returncode}): {done.stderr[-800:]}")
            return done.stdout

        programs = [program(rand, i) for i in range(count)]
        files = [f"p{i}.rb" for i in range(count)]
        for file, (source, _) in zip(files, programs):
            (checkout / file).write_text(source)
        subprocess.run(["git", "init", "-q"], cwd=checkout, check=True)
        truth = json.loads(run(RUBY, "-e", TRUTH, *(f"./{f}" for f in files)))
        subprocess.run([TREKR, "--index", "."], cwd=checkout, env=env, check=True, capture_output=True)

        def questions():
            for i, (said, (_, asked)) in enumerate(zip(truth, programs)):
                for name, rows in said.items() if "raised" not in said else ():
                    yield i, name, "ancestors", ["--ancestors", f"P{i}::{name}"], rows["ancestors"]
                    for side in ("instance", "class"):
                        line, col = asked[name, side]
                        yield i, name, side, ["--def", f"p{i}.rb:{line}:{col}"], rows[side]

        def wrong(question):
            i, name, what, ask, ruby = question
            answer = json.loads(run(TREKR, *ask, "--json"))
            if what == "ancestors":
                ours = [a for a in answer["ancestors"] if a.startswith(f"P{i}::")]
            else:
                ours = answer.get("owner")
            return None if ours == ruby else (len(programs[i][0]), i, name, what, ruby, ours)

        asked = list(questions())
        with ThreadPoolExecutor(8) as pool:
            found = sorted(w for w in pool.map(wrong, asked) if w)
    raised = sum("raised" in said for said in truth)
    if not asked:
        sys.exit("Ruby ran none of the programs")
    print(f"{count} programs ({raised} raise), {len(asked)} questions, {len(found)} wrong")
    for _, i, name, what, ruby, ours in found[:3]:
        print(f"\n{programs[i][0]}{name} {what}\n  ruby  {ruby}\n  trekr {ours}")
    return bool(found)


if __name__ == "__main__":
    sys.exit(main())
