#!/usr/bin/env python3
"""Compare the routes trekr says may make a helper with what Rails draws.

    script/fuzz_routes.py [SEED] [COUNT]

Each program is an app whose `config/routes.rb` draws one name, `x`, several
times: given by `as:` or made up from the path, under an `if`, `unless`,
`case`, modifier or `&&`/`||`, each reading an ENV variable of its own. Rails
draws it under every assignment of those variables, and the lines of the
routes that make `x_path` where the draw boots are the truth; trekr is asked
`--def` at a call of `x_path`, and its answer's route lines (the definition,
then the other routes it lists) are compared. A disagreement is printed,
smallest program first, and exits 1. Not part of the gate: run it after
touching how routes under conditions are settled (DEC-902).

TREKR_BIN is the trekr to ask (default: target/release/trekr), and RUBY a Ruby
with actionpack and railties installed (default: ruby).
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
VARS = 4

TRUTH = r"""
require "json"
require "action_controller"
require "action_dispatch"
require "rails"
ActionDispatch::Routing::Mapper.route_source_locations = true
module Rails; def self.application = @app; def self.application=(app); @app = app; end; end
rows = ARGV.map do |file|
  source = File.read(file)
  lines = []
  [nil, "1", "2"].repeated_permutation(VARS) do |values|
    values.each_with_index { |v, k| v ? ENV["V#{k}"] = v : ENV.delete("V#{k}") }
    set = ActionDispatch::Routing::RouteSet.new
    Rails.application = Struct.new(:routes).new(set)
    begin
      eval(source, TOPLEVEL_BINDING, file)
    rescue ArgumentError
      next
    end
    route = set.named_routes[:x] or next
    lines << route.source_location.to_s[/:(\d+)/, 1].to_i
  end
  lines.uniq.sort
end
puts JSON.dump(rows)
""".replace("VARS", str(VARS))


def program(rand):
    """One `config/routes.rb` drawing `x`, each branch on a variable of its own."""
    made = {"vars": 0, "routes": 0}

    def route():
        made["routes"] += 1
        n = made["routes"]
        if rand.random() < 0.5:
            return "get", f'"g{n}", to: "p#a{n}", as: :x'
        return "get", f'"x", to: "p#a{n}"'

    def var():
        made["vars"] += 1
        return f'ENV["V{made["vars"] - 1}"]'

    def body(depth, indent):
        lines = []
        for _ in range(rand.randint(1, 3)):
            k = rand.random()
            if depth >= 2 or k < 0.35 or made["vars"] >= VARS:
                verb, args = route()
                lines.append(f"{indent}{verb} {args}")
            elif k < 0.5:
                verb, args = route()
                lines.append(f"{indent}{verb} {args} {rand.choice(['if', 'unless'])} {var()}")
            elif k < 0.65:
                verb, args = route()
                op = rand.choice(["&&", "and", "||", "or"])
                lines.append(f"{indent}{var()} {op} {verb}({args})")
            elif k < 0.85:
                lines.append(f"{indent}if {var()}")
                lines += body(depth + 1, indent + "  ")
                if rand.random() < 0.6:
                    lines.append(f"{indent}else")
                    lines += body(depth + 1, indent + "  ")
                lines.append(f"{indent}end")
            else:
                lines.append(f"{indent}case {var()}")
                for when in ['"1"', '"2"'][: rand.randint(1, 2)]:
                    lines.append(f"{indent}when {when}")
                    lines += body(depth + 1, indent + "  ")
                if rand.random() < 0.5:
                    lines.append(f"{indent}else")
                    lines += body(depth + 1, indent + "  ")
                lines.append(f"{indent}end")
        return lines

    lines = ["Rails.application.routes.draw do", *body(0, "  "), "end", ""]
    return "\n".join(lines)


PROBE = "class PController < ActionController::Base\n  def probe\n    x_path\n  end\nend\n"


def main():
    seed, count = (int(n) for n in (sys.argv[1:] + ["1", "300"][len(sys.argv) - 1 :])[:2])
    rand = random.Random(seed)
    with tempfile.TemporaryDirectory() as home:
        checkout = Path(home, "checkout")
        env = {**os.environ, "TREKR_DB": f"{home}/t.db", "TREKR_LOG": "off", "TREKR_USAGE": "off"}

        def run(*command):
            done = subprocess.run(command, cwd=checkout, env=env, capture_output=True, text=True)
            if not done.stdout.strip():
                sys.exit(f"{command[0]} said nothing ({done.returncode}): {done.stderr[-800:]}")
            return done.stdout

        programs = [program(rand) for _ in range(count)]
        for i, source in enumerate(programs):
            app = checkout / f"p{i}"
            (app / "config").mkdir(parents=True)
            (app / "config/routes.rb").write_text(source)
            (app / "app/controllers").mkdir(parents=True)
            (app / "app/controllers/p_controller.rb").write_text(PROBE)
        subprocess.run(["git", "init", "-q"], cwd=checkout, check=True)
        truth = json.loads(run(RUBY, "-e", TRUTH, *(f"p{i}/config/routes.rb" for i in range(count))))
        subprocess.run([TREKR, "--index", "."], cwd=checkout, env=env, check=True, capture_output=True)

        def wrong(i):
            answer = json.loads(run(TREKR, "--def", f"p{i}/app/controllers/p_controller.rb:3:5", "--json"))
            # The route answered, then the others it lists as candidates.
            listed = [c.get("site", {}) for c in answer.get("candidates") or []]
            sites = [*(answer.get("definition") or []), *listed]
            ours = sorted({s["line"] for s in sites if s.get("kind") == "route"})
            return None if ours == truth[i] else (len(programs[i]), i, truth[i], ours)

        asked = [i for i in range(count) if truth[i]]
        with ThreadPoolExecutor(8) as pool:
            found = sorted(w for w in pool.map(wrong, asked) if w)
    if not asked:
        sys.exit("Rails drew `x` in none of the programs")
    print(f"{count} programs, {len(asked)} draw `x` where they boot, {len(found)} wrong")
    for _, i, ruby, ours in found[:3]:
        print(f"\n{programs[i]}  rails {ruby}\n  trekr {ours}")
    return bool(found)


if __name__ == "__main__":
    sys.exit(main())
