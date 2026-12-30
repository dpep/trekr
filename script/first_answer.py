#!/usr/bin/env python3
"""How soon after an editor opens an unindexed checkout is Go to Definition
right? (DEC-963)

    script/first_answer.py GOLD ROOT --bin old=TREKR --bin new=TREKR
                           [--sites 12] [--seed 5] [--budget 60]

GOLD is a TracePoint gold set traced in some checkout, ROOT a checkout of the
same commit. For each site, one per file: a fresh store, a server, that file
open, and the site's definition asked for until it is the method Ruby ran or
the index has ended. The binaries take turns on each site, so a busy machine
slows both. ROOT's bundle must be found as `trekr` finds it
(`TREKR_RUBY_BIN`), and a fresh clone wants a `git status` first (DEC-963).
"""
import argparse, json, os, queue, random, signal, statistics, subprocess, tempfile, threading, time

from compare import checkout_root, hits, locations, uri

ASK_EVERY = 0.05
GIVE_UP = 40


def sites(gold, root, seed):
    """App call sites outside the specs, moved to `root`, one per file."""
    found = [json.loads(line) for line in open(gold)]
    found = [s for s in found if s["scope"] == "app" and s["def_file"].endswith(".rb")]
    old = checkout_root([s["file"] for s in found])
    moved = lambda path: root + path[len(old):] if path.startswith(old + "/") else path
    random.Random(seed).shuffle(found)
    seen = set()
    for site in found:
        site = dict(site, file=moved(site["file"]), def_file=moved(site["def_file"]))
        if site["file"] in seen or "/spec/" in site["file"] or not os.path.exists(site["file"]):
            continue
        seen.add(site["file"])
        yield site


class Server:
    def __init__(self, binary, root, store):
        env = dict(os.environ, TREKR_DB=f"{store}/trekr.db", TREKR_USAGE="off", TREKR_LOG=f"{store}/log")
        self.started = time.monotonic()
        # Its own process group: the index is its child, and outlives it.
        self.proc = subprocess.Popen([binary, "--lsp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.DEVNULL, env=env, cwd=root, start_new_session=True)
        self.inbox = queue.Queue()
        threading.Thread(target=self._receive, daemon=True).start()

    def _receive(self):
        while True:
            length = 0
            while (line := self.proc.stdout.readline()) != b"\r\n":
                if not line:
                    return
                if line.lower().startswith(b"content-length:"):
                    length = int(line.split(b":")[1])
            message = json.loads(self.proc.stdout.read(length))
            self.inbox.put((time.monotonic() - self.started, message))

    def send(self, **message):
        body = json.dumps(dict(jsonrpc="2.0", **message)).encode()
        self.proc.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.proc.stdin.flush()

    def stop(self):
        os.killpg(self.proc.pid, signal.SIGKILL)
        self.proc.wait()


def first_right(binary, root, site):
    """(seconds to the right answer or None, seconds to the index's end or None)."""
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as store:
        server = Server(binary, root, store)
        try:
            return converse(server, root, site)
        finally:
            server.stop()


def converse(server, root, site):
    document = {"uri": uri(site["file"])}
    at = {"line": site["line"] - 1, "character": site["col"] - 1}
    capabilities = {"window": {"workDoneProgress": True}}
    server.send(id=1, method="initialize", params={"processId": None, "rootUri": uri(root), "capabilities": capabilities})
    asked, ended = 1, None
    while True:
        try:
            when, message = server.inbox.get(timeout=GIVE_UP)
        except queue.Empty:
            return None, ended
        if "method" in message:
            if "id" in message:
                server.send(id=message["id"], result=None)
            elif message["method"] == "$/progress" and message["params"]["value"]["kind"] == "end":
                ended = when
            continue
        if message.get("id") != asked:
            continue
        if asked == 1:
            text = open(site["file"], errors="replace").read()
            server.send(method="initialized", params={})
            server.send(method="textDocument/didOpen",
                        params={"textDocument": dict(document, languageId="ruby", version=1, text=text)})
        else:
            places = locations(message.get("result"))
            if places and hits(places[0], site):
                return when, ended
            if ended is not None or when > GIVE_UP:
                return None, ended
            time.sleep(ASK_EVERY)
        asked += 1
        server.send(id=asked, method="textDocument/definition", params={"textDocument": document, "position": at})


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("gold")
    parser.add_argument("root")
    parser.add_argument("--bin", action="append", required=True, metavar="LABEL=PATH")
    parser.add_argument("--sites", type=int, default=12)
    parser.add_argument("--seed", type=int, default=5)
    parser.add_argument("--budget", type=float, default=60, help="start no site after this many seconds")
    args = parser.parse_args()
    root = os.path.realpath(args.root)
    bins = [(label, os.path.realpath(path)) for label, path in (b.split("=", 1) for b in args.bin)]
    took = {label: [] for label, _ in bins}
    started = time.monotonic()
    for n, site in enumerate(sites(args.gold, root, args.seed)):
        if n == args.sites or time.monotonic() - started > args.budget:
            break
        for label, binary in bins if n % 2 else bins[::-1]:
            right, ended = first_right(binary, root, site)
            took[label].append(right)
            shown = f"{right:.2f} s" if right else "never" + (f" (index ended {ended:.1f} s)" if ended else "")
            print(f"{label:8} {shown:28} {site['owner']}#{site['method']}", flush=True)
    for label, times in took.items():
        right = [t for t in times if t]
        middle = f"median {statistics.median(right):.2f} s, max {max(right):.2f} s" if right else "none"
        print(f"{label}: {len(right)} of {len(times)} right, {sum(t <= 1 for t in right)} within 1 s; {middle}")


if __name__ == "__main__":
    main()
