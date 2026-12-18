#!/usr/bin/env python3
"""What trekr costs in instructions, memory and disk, per corpus, as JSON.

    script/resources.py run --bin head=target/release/trekr [--bin new=…] \\
        [--env new:KEY=VALUE] [--corpus gq,rails,disc,k32] [--n 3] [--no-lsp] \\
        [--tables] --out runs/x.json
    script/resources.py compare BASE.json[:label] NEW.json[:label] [--threshold 5]

`run` gives each binary its own throwaway store per corpus and, for every
query, runs the binaries interleaved, run by run, so load lands on both. Per
query it keeps the median of instructions retired and of peak footprint (not
RSS: that counts the mapped snapshot), and a hash of stdout, so two builds can
be checked for identical output from the same file. Then:

- an LSP session per corpus, driving a fixed series of requests for several
  rounds: its instructions, its footprint once idle after the last round
  (steady), and its lifetime peak;
- the store's bytes on disk: database, WAL, tree snapshots and every other
  derived file, and with `--tables` each table's and index's share (`dbstat`).

Wall time is recorded but not compared: on a loaded machine it is fiction,
and instructions and footprint are what survive load. macOS reads all of it
from `/usr/bin/time -l` and `proc_pid_rusage`. Linux reads footprint as
max RSS (`/usr/bin/time -v`, `VmHWM`/`RssAnon`) and instructions from
`perf stat` when present — a different measure, so compare Linux to Linux.

Corpora: `gq`, `rails`, `disc` are the checkouts under ~/code/lib/ruby; `k32`
is generated (32k classes, a concern included by every 50th) on first use.
"""

import argparse, ctypes, hashlib, json, os, platform, re, shutil, sqlite3
import statistics, subprocess, sys, threading, queue, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RUBY = os.path.expanduser("~/code/lib/ruby")
WORK = "/tmp/trekr-resources"
MAC = platform.system() == "Darwin"

# Positions are the earlier reviews', so their numbers carry over.
CORPORA = {
    "gq": {
        "root": f"{RUBY}/graphql",
        "queries": [
            ["def implicit", ["--def", "lib/graphql/schema.rb:301:11", "--json"]],
            ["def concern self", ["--def", "lib/graphql/schema/member/has_fields.rb:90:11", "--json"]],
            ["refs HasFields#field", ["--refs", "GraphQL::Schema::Member::HasFields#field", "--json"]],
            ["refs Query#context", ["--refs", "GraphQL::Query#context", "--json"]],
            ["dead .", ["--dead", ".", "--json"]],
        ],
        "lsp": [
            ["definition", "lib/graphql/schema.rb", 300, 10],
            ["definition", "lib/graphql/schema/member/has_fields.rb", 89, 10],
            ["hover", "lib/graphql/schema/member/has_fields.rb", 89, 10],
            ["completion", "lib/graphql/schema/member/has_fields.rb", 89, 13],
            ["completion", "lib/graphql/schema.rb", 300, 14],
            ["references", "lib/graphql/schema/member/has_fields.rb", 57, 13],
        ],
    },
    "rails": {
        "root": f"{RUBY}/rails",
        "queries": [
            ["def implicit", ["--def", "activerecord/lib/active_record/persistence.rb:361:7", "--json"]],
            ["def module self", ["--def", "activerecord/lib/active_record/callbacks.rb:479:7", "--json"]],
            ["refs Persistence#save", ["--refs", "ActiveRecord::Persistence#save", "--json"]],
            ["dead associations", ["--dead", "activerecord/lib/active_record/associations", "--json"]],
        ],
        "lsp": [
            ["definition", "activerecord/lib/active_record/persistence.rb", 360, 6],
            ["definition", "activerecord/lib/active_record/callbacks.rb", 478, 6],
            ["hover", "activerecord/lib/active_record/callbacks.rb", 478, 6],
            ["completion", "activerecord/lib/active_record/callbacks.rb", 478, 10],
            ["completion", "activerecord/lib/active_record/persistence.rb", 360, 10],
            ["references", "activerecord/lib/active_record/persistence.rb", 360, 6],
        ],
    },
    "disc": {
        "root": f"{RUBY}/discourse",
        "queries": [
            ["def implicit", ["--def", "app/models/topic.rb:1199:5", "--json"]],
            ["def concern self", ["--def", "app/models/concerns/trashable.rb:35:5", "--json"]],
            ["refs Topic#title", ["--refs", "Topic#title", "--json"]],
            ["dead concerns", ["--dead", "app/models/concerns", "--json"]],
        ],
        "lsp": [
            ["definition", "app/models/topic.rb", 1198, 4],
            ["definition", "app/models/concerns/trashable.rb", 34, 4],
            ["hover", "app/models/concerns/trashable.rb", 34, 4],
            ["completion", "app/models/topic.rb", 1198, 8],
            ["references", "app/models/concerns/trashable.rb", 34, 4],
        ],
    },
    "k32": {
        "root": None,  # generated under --work
        "queries": [
            ["def concern self", ["--def", "concern.rb:3:5", "--json"]],
            ["def plain", ["--def", "c0.rb:3:9", "--json"]],
            ["refs track", ["--refs", "Trackable#track", "--json"]],
            ["dead .", ["--dead", ".", "--json"]],
        ],
        "lsp": [
            ["definition", "concern.rb", 2, 4],
            ["hover", "concern.rb", 2, 4],
            ["completion", "c0.rb", 2, 8],
            ["references", "concern.rb", 1, 8],
        ],
    },
}


def synth(root, classes=32000, per=200):
    """The 32k synthetic app: chains of ten classes, every 50th includes a concern."""
    if os.path.isdir(f"{root}/.git"):
        return
    os.makedirs(root, exist_ok=True)
    with open(f"{root}/concern.rb", "w") as f:
        f.write("module Trackable\n  def track\n    undefined_thing(1)\n  end\nend\n")
    for first in range(0, classes, per):
        with open(f"{root}/c{first}.rb", "w") as f:
            f.write(f"module NS{first}\n")
            for i in range(first, min(classes, first + per)):
                sup = f" < NS{first}::C{i - 1}" if i % 10 and i > first else ""
                inc = "  include Trackable\n" if i % 50 == 0 else ""
                f.write(f"  class C{i}{sup}\n{inc}    def m{i}; end\n  end\n")
            f.write("end\n")
    for cmd in (["init", "-q"], ["add", "."],
                ["-c", "user.name=x", "-c", "user.email=x@x", "commit", "-qm", "synth"]):
        subprocess.run(["git", "-C", root, *cmd], check=True)


# Extra environment per binary label, from `--env label:KEY=VALUE`.
EXTRA = {}


def env_for(db, label=None):
    return dict(os.environ, TREKR_DB=db, TREKR_USAGE="off", TREKR_LOG="off", **EXTRA.get(label, {}))


def measured(binary, args, cwd, db, label=None):
    """One run: (instructions M, peak footprint MB, wall s, stdout sha)."""
    if MAC:
        cmd = ["/usr/bin/time", "-l", binary, *args]
    elif shutil.which("perf"):
        cmd = ["perf", "stat", "-x,", "-e", "instructions:u", "/usr/bin/time", "-v", binary, *args]
    else:
        cmd = ["/usr/bin/time", "-v", binary, *args]
    start = time.perf_counter()
    p = subprocess.run(cmd, cwd=cwd, env=env_for(db, label), capture_output=True, text=True, timeout=3600)
    wall = time.perf_counter() - start
    err = p.stderr
    if p.returncode not in (0, 1):
        sys.exit(f"{binary} {' '.join(args)} exited {p.returncode}:\n{err[-2000:]}")

    def num(pat):
        m = re.search(pat, err)
        return float(m.group(1)) if m else None

    if MAC:
        instr = num(r"(\d+)\s+instructions retired")
        fp = num(r"(\d+)\s+peak memory footprint")
    else:
        instr = num(r"^(\d+),[^,]*,instructions")
        fp = (num(r"Maximum resident set size \(kbytes\): (\d+)") or 0) * 1024
    # An answer citing a core stub names the store's own directory.
    out = p.stdout.replace(os.path.dirname(db), "<store>")
    sha = hashlib.sha1(out.encode()).hexdigest()[:12]
    return (instr or 0) / 1e6, (fp or 0) / 1e6, wall, sha


def median_row(runs):
    return {
        "instr_m": round(statistics.median(r[0] for r in runs)),
        "fp_mb": round(statistics.median(r[1] for r in runs), 1),
        "wall_s": round(statistics.median(r[2] for r in runs), 3),
        "out": sorted({r[3] for r in runs}),
    }


def disk(db, tables):
    """Bytes under the store: the database and its WAL, and each kind of derived file."""
    out = {}
    folder = os.path.dirname(db)
    for name in sorted(os.listdir(folder)):
        path = os.path.join(folder, name)
        if os.path.isdir(path):
            for sub, _, files in os.walk(path):
                for f in files:
                    kind = os.path.splitext(f)[1].lstrip(".") or "other"
                    key = f"{name}/*.{kind}"
                    out[key] = out.get(key, 0) + os.path.getsize(os.path.join(sub, f))
        else:
            out[name] = os.path.getsize(path)
    row = {"files": {k: round(v / 1e6, 2) for k, v in out.items()},
           "total_mb": round(sum(out.values()) / 1e6, 1)}
    c = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    pragma = lambda p: c.execute(f"PRAGMA {p}").fetchone()[0]
    row["sqlite"] = {p: pragma(p) for p in ("page_size", "page_count", "freelist_count", "auto_vacuum")}
    if tables:
        sizes = c.execute("SELECT name, SUM(pgsize) FROM dbstat GROUP BY name ORDER BY 2 DESC").fetchall()
        row["tables_mb"] = {n: round(s / 1e6, 2) for n, s in sizes}
    c.close()
    return row


# ── LSP ──────────────────────────────────────────────────────────────────────

class RusageInfoV4(ctypes.Structure):
    _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [(n, ctypes.c_uint64) for n in (
        "user_time", "system_time", "pkg_idle_wkups", "interrupt_wkups", "pageins",
        "wired_size", "resident_size", "phys_footprint", "proc_start_abstime",
        "proc_exit_abstime", "child_user_time", "child_system_time",
        "child_pkg_idle_wkups", "child_interrupt_wkups", "child_pageins",
        "child_elapsed_abstime", "diskio_bytesread", "diskio_byteswritten",
        "cpu_time_qos_default", "cpu_time_qos_maintenance", "cpu_time_qos_background",
        "cpu_time_qos_utility", "cpu_time_qos_legacy", "cpu_time_qos_user_initiated",
        "cpu_time_qos_user_interactive", "billed_system_time", "serviced_system_time",
        "logical_writes", "lifetime_max_phys_footprint", "instructions", "cycles",
        "billed_energy", "serviced_energy", "interval_max_phys_footprint", "runnable_time")]


def process_cost(pid):
    """(footprint MB now, peak MB, instructions M) of a live process."""
    if MAC:
        libc = ctypes.CDLL("/usr/lib/libSystem.dylib")
        info = RusageInfoV4()
        if libc.proc_pid_rusage(pid, 4, ctypes.byref(info)) != 0:
            return None, None, None
        return info.phys_footprint / 1e6, info.lifetime_max_phys_footprint / 1e6, info.instructions / 1e6
    status = open(f"/proc/{pid}/status").read()
    kb = lambda k: int(re.search(rf"{k}:\s+(\d+)", status).group(1)) / 1e3
    return kb("RssAnon"), kb("VmHWM"), None


class Lsp:
    def __init__(self, binary, root, db, label=None):
        self.root = root
        self.p = subprocess.Popen([binary, "--lsp"], cwd=root, env=env_for(db, label),
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL)
        self.q, self.next = queue.Queue(), 0
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        f = self.p.stdout
        while (line := f.readline()):
            n = 0
            while line.strip():
                if line.lower().startswith(b"content-length"):
                    n = int(line.split(b":")[1])
                line = f.readline()
            self.q.put(json.loads(f.read(n)))
        self.q.put(None)

    def send(self, msg):
        body = json.dumps({"jsonrpc": "2.0", **msg}).encode()
        self.p.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.p.stdin.flush()

    def call(self, method, params):
        self.next += 1
        self.send({"id": self.next, "method": method, "params": params})
        while True:
            m = self.q.get(timeout=600)
            if m is None:
                sys.exit("the LSP exited mid-session")
            if m.get("id") == self.next and "method" not in m:
                return m
            if "method" in m and "id" in m:  # a request of the server's own: decline
                self.send({"id": m["id"], "result": None})

    def uri(self, rel):
        return f"file://{self.root}/{rel}"


def lsp_session(binary, root, db, requests, rounds, label=None):
    lsp = Lsp(binary, root, db, label)
    lsp.call("initialize", {"rootUri": f"file://{root}", "capabilities": {}, "processId": None})
    lsp.send({"method": "initialized", "params": {}})
    opened = set()
    for _ in range(rounds):
        for method, rel, line, col in requests:
            if rel not in opened:
                text = open(f"{root}/{rel}").read()
                lsp.send({"method": "textDocument/didOpen", "params": {"textDocument": {
                    "uri": lsp.uri(rel), "languageId": "ruby", "version": 1, "text": text}}})
                opened.add(rel)
            params = {"textDocument": {"uri": lsp.uri(rel)}, "position": {"line": line, "character": col}}
            if method == "references":
                params["context"] = {"includeDeclaration": True}
            lsp.call(f"textDocument/{method}", params)
    # Idle long enough for background work (a completion listing) to land.
    time.sleep(2)
    steady, peak, instr = process_cost(lsp.p.pid)
    lsp.call("shutdown", None)
    lsp.send({"method": "exit", "params": None})
    lsp.p.wait(timeout=60)
    return steady, peak, instr


# ── run ──────────────────────────────────────────────────────────────────────

def run(a):
    bins = dict(b.split("=", 1) for b in a.bin)
    for e in a.env:
        label, _, pair = e.partition(":")
        key, _, value = pair.partition("=")
        EXTRA.setdefault(label, {})[key] = value
    for label, path in bins.items():
        bins[label] = os.path.abspath(path)
        if not os.path.exists(bins[label]):
            sys.exit(f"no binary for {label}: {path}")
    result = {
        "meta": {"host": platform.node(), "os": platform.platform(), "n": a.n,
                 "bins": {l: hashlib.sha1(open(p, "rb").read()).hexdigest()[:12] for l, p in bins.items()},
                 "env": EXTRA,
                 "measure": "phys_footprint" if MAC else "max RSS",
                 "started": time.strftime("%Y-%m-%dT%H:%M:%S")},
        "rows": [], "lsp": [], "disk": [],
    }
    order = list(bins)
    for corpus in a.corpus.split(","):
        spec = CORPORA[corpus]
        root = spec["root"] or f"{a.work}/{corpus}"
        if corpus == "k32":
            synth(root)
        dbs = {}
        for label in order:
            folder = f"{a.work}/{label}/{corpus}"
            shutil.rmtree(folder, ignore_errors=True)
            os.makedirs(folder)
            dbs[label] = f"{folder}/trekr.db"

        def row(name, runs_by_label):
            for label, runs in runs_by_label.items():
                r = {"bin": label, "corpus": corpus, "query": name, **median_row(runs),
                     "load": round(os.getloadavg()[0])}
                result["rows"].append(r)
                print(json.dumps(r), flush=True)

        # Cold once, by definition; the binaries one after the other.
        row("cold index", {l: [measured(bins[l], ["--index", "."], root, dbs[l], l)] for l in order})
        queries = [] if a.no_queries else [["noop index", ["--index", "."]]] + spec["queries"]
        for name, args in queries:
            runs = {l: [] for l in order}
            for l in order:  # warm: snapshot and kept files written, page cache filled
                measured(bins[l], args, root, dbs[l], l)
            for i in range(a.n):
                for l in order[i % len(order):] + order[:i % len(order)]:
                    runs[l].append(measured(bins[l], args, root, dbs[l], l))
            row(name, runs)
        if not a.no_lsp:
            for i in range(a.lsp_n):
                for l in order[i % len(order):] + order[:i % len(order)]:
                    steady, peak, instr = lsp_session(bins[l], root, dbs[l], spec["lsp"], a.rounds, l)
                    r = {"bin": l, "corpus": corpus, "i": i, "steady_mb": round(steady, 1),
                         "peak_mb": round(peak, 1), "instr_m": round(instr) if instr else None,
                         "load": round(os.getloadavg()[0])}
                    result["lsp"].append(r)
                    print(json.dumps(r), flush=True)
        for l in order:
            d = {"bin": l, "corpus": corpus, **disk(dbs[l], a.tables)}
            result["disk"].append(d)
            print(json.dumps(d), flush=True)
    os.makedirs(os.path.dirname(os.path.abspath(a.out)), exist_ok=True)
    json.dump(result, open(a.out, "w"), indent=1)
    print(f"wrote {a.out}")


# ── compare ──────────────────────────────────────────────────────────────────

def load(spec):
    path, _, label = spec.partition(":")
    data = json.load(open(path))
    labels = list(data["meta"]["bins"])
    label = label or labels[0]
    if label not in labels:
        sys.exit(f"{path} has no bin {label} (has {', '.join(labels)})")
    pick = lambda rows: [r for r in rows if r["bin"] == label]
    lsp = {}
    for r in pick(data["lsp"]):
        lsp.setdefault(r["corpus"], []).append(r)
    return {
        "rows": {(r["corpus"], r["query"]): r for r in pick(data["rows"])},
        "lsp": {c: {k: statistics.median(r[k] for r in rs) for k in ("steady_mb", "peak_mb", "instr_m")
                    if all(r.get(k) is not None for r in rs)} for c, rs in lsp.items()},
        "disk": {r["corpus"]: r for r in pick(data["disk"])},
    }


def compare(a):
    base, new = load(a.base), load(a.new)
    worse = []

    def line(where, what, b, n):
        if not b:
            return
        pct = 100 * (n - b) / b
        flag = "REGRESSED" if pct > a.threshold else ("improved" if pct < -a.threshold else "")
        print(f"{where:<34} {what:<10} {b:>10,.1f} {n:>10,.1f} {pct:>+7.1f}%  {flag}")
        if flag == "REGRESSED":
            worse.append(f"{where} {what}")

    print(f"{'':<34} {'':<10} {'base':>10} {'new':>10} {'change':>8}")
    for key, b in base["rows"].items():
        n = new["rows"].get(key)
        if not n:
            continue
        where = f"{key[0]} {key[1]}"
        line(where, "instr M", b["instr_m"], n["instr_m"])
        line(where, "peak MB", b["fp_mb"], n["fp_mb"])
        if b["out"] != n["out"] and "index" not in key[1]:
            print(f"{where:<34} output differs: {b['out']} → {n['out']}")
            worse.append(f"{where} output")
    for corpus, b in base["lsp"].items():
        n = new["lsp"].get(corpus, {})
        for k in ("instr_m", "steady_mb", "peak_mb"):
            if k in b and k in n:
                line(f"{corpus} lsp", k, b[k], n[k])
    for corpus, b in base["disk"].items():
        n = new["disk"].get(corpus)
        if n:
            line(f"{corpus} disk", "total MB", b["total_mb"], n["total_mb"])
            for f in sorted(set(b["files"]) | set(n["files"])):
                line(f"{corpus} disk {f}", "MB", b["files"].get(f, 0), n["files"].get(f, 0))
    if worse:
        print(f"\n{len(worse)} past {a.threshold}%: " + "; ".join(worse))
        sys.exit(1)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("--bin", action="append", required=True, help="label=path, repeatable")
    r.add_argument("--env", action="append", default=[], help="label:KEY=VALUE for one binary, repeatable")
    r.add_argument("--corpus", default="gq,rails,disc,k32")
    r.add_argument("--n", type=int, default=3, help="interleaved runs per query")
    r.add_argument("--lsp-n", type=int, default=1, help="LSP sessions per binary")
    r.add_argument("--rounds", type=int, default=5, help="request rounds per LSP session")
    r.add_argument("--no-lsp", action="store_true")
    r.add_argument("--no-queries", action="store_true", help="only the cold index, the LSP and disk")
    r.add_argument("--tables", action="store_true", help="per-table sizes from dbstat")
    r.add_argument("--work", default=WORK)
    r.add_argument("--out", required=True)
    c = sub.add_parser("compare")
    c.add_argument("base")
    c.add_argument("new")
    c.add_argument("--threshold", type=float, default=5.0, help="percent")
    a = ap.parse_args()
    run(a) if a.cmd == "run" else compare(a)


if __name__ == "__main__":
    main()
