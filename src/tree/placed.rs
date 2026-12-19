//! Where macro mixins (DEC-313) and dynamic markers (DEC-162) land, as a
//! function of the tree's stamp: two trees whose stamps agree place the
//! same edges and markers on the same classes.

#[cfg(test)]
mod tests {
    #![allow(clippy::disallowed_methods, reason = "a test reads its own fixtures")]

    use super::super::Tree;
    use crate::store::Store;
    use std::collections::HashMap;
    use std::fmt::Write;
    use std::path::{Path, PathBuf};

    const ROOT: &str = "/repo";

    type Files = Vec<(String, String)>;

    /// A store in a fresh directory, so its trees keep files beside it.
    fn store(name: &str) -> (PathBuf, Store) {
        let dir = std::env::temp_dir().join(format!("trekr-placed-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("t.db")).unwrap();
        (dir, store)
    }

    /// The checkout's map becomes exactly `files`.
    fn index(store: &mut Store, files: &Files) {
        let mut map = crate::scan::Files::new();
        let mut facts = Vec::new();
        for (path, source) in files {
            let oid = crate::scan::hash_blob(source.as_bytes());
            map.insert(path.clone(), oid.clone());
            if !store.has_blob(&oid).unwrap() {
                facts.push((oid, crate::extract::extract(source.as_bytes())));
            }
        }
        store.write(ROOT, &map, facts, 0).unwrap();
    }

    /// Everything a tree places, as text two trees compare by: the macro
    /// mixins by class, every marker, and the markers placed by owner and
    /// by file, each list in its own order.
    fn placements(tree: &Tree) -> String {
        let mut out = String::new();
        let mut mixins: Vec<_> = tree.macro_mixins.iter().collect();
        mixins.sort_by(|a, b| a.0.cmp(b.0));
        for (class, edges) in mixins {
            for (how, target) in edges {
                let (name, nesting) = (&target.name, &target.nesting);
                writeln!(out, "mixin {class} {} {name} {nesting:?}", how.as_str()).unwrap();
            }
        }
        for (owner, how) in tree.markers().iter() {
            writeln!(out, "marker {owner} {how:?}").unwrap();
        }
        let placed = tree.placed();
        for (by, map) in [("owner", &placed.by_owner), ("file", &placed.by_file)] {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                for how in &map[key] {
                    writeln!(out, "by {by} {key} {how:?}").unwrap();
                }
            }
        }
        out
    }

    /// What every tree built over the store now places, checked against
    /// what any earlier state with the same stamp placed.
    struct Stamps {
        seen: HashMap<[u8; 20], (String, String)>,
        /// States whose stamp an earlier one had: the checks that prove
        /// anything.
        revisits: usize,
    }

    impl Stamps {
        fn new() -> Stamps {
            Stamps {
                seen: HashMap::new(),
                revisits: 0,
            }
        }

        /// This state's placements, after checking them against an earlier
        /// state's under the same stamp.
        fn check(&mut self, store: &Store, what: &str) -> String {
            let stamp = Tree::stamp(store, ROOT).unwrap();
            let placed = placements(&Tree::build(store, ROOT).unwrap());
            match self.seen.get(&stamp) {
                Some((was, when)) => {
                    self.revisits += 1;
                    assert_eq!(
                        was, &placed,
                        "the stamp after {what} is the one after {when}, the placements are not"
                    );
                }
                None => {
                    self.seen.insert(stamp, (placed.clone(), what.to_string()));
                }
            }
            placed
        }
    }

    fn files(sources: &[(&str, &str)]) -> Files {
        sources
            .iter()
            .map(|(path, source)| (path.to_string(), source.to_string()))
            .collect()
    }

    fn edit(files: &mut Files, path: &str, from: &str, to: &str) {
        let (_, source) = files.iter_mut().find(|(p, _)| p == path).unwrap();
        assert!(source.contains(from), "{path} has no {from:?}");
        *source = source.replacen(from, to, 1);
    }

    const MACROS: &str = "module Macros\n  def add_reader(name)\n    define_method(name) { }\n  end\n\n  def add_helper(name)\n    class_eval \"def #{name}_helper; end\"\n  end\n\n  def method_missing(name, *args)\n    target.send(name, *args)\n  end\nend\n";
    const BASE: &str = "class Base\n  extend Macros\n\n  def self.delegate_all\n    include Delegation\n  end\nend\n\nmodule Delegation\nend\n\nmodule Other\nend\n";
    const WIDGET: &str = "class Widget < Base\n  add_reader :color\n  add_helper :shiny\n  delegate_all\n\n  def paint\n    color\n  end\nend\n";

    /// Each edit that moves a placement moves the stamp: a macro's body, a
    /// file that calls it, what its caller's lookup lands on, the constant a
    /// caller's superclass resolves to, the marker's file and its shape, a
    /// macro swapped in place, and a branch switched away and back. An edit
    /// that moves no placement fact leaves both.
    #[test]
    fn a_placement_moves_only_with_the_stamp() {
        let (dir, mut store) = store("edits");
        let mut stamps = Stamps::new();
        let mut now = files(&[
            ("macros.rb", MACROS),
            ("base.rb", BASE),
            ("widget.rb", WIDGET),
        ]);
        index(&mut store, &now);
        let mut placed = stamps.check(&store, "the first index");
        assert!(
            placed.contains("mixin Widget include Delegation"),
            "{placed}"
        );
        assert!(placed.contains("by owner Widget"), "{placed}");
        let start = now.clone();

        let edits: &[(&str, &str, &str, &str)] = &[
            (
                "the macro's body",
                "base.rb",
                "include Delegation",
                "include Other",
            ),
            (
                "a caller dropping it",
                "widget.rb",
                "  delegate_all\n",
                "\n",
            ),
            (
                "a caller calling it again",
                "widget.rb",
                "  add_helper :shiny\n\n",
                "  add_helper :shiny\n  delegate_all\n",
            ),
            (
                "the marker's shape",
                "macros.rb",
                "define_method(name)",
                "define_method(\"#{name}?\")",
            ),
            (
                "the superclass naming another Base",
                "widget.rb",
                "class Widget < Base\n",
                "module Shop\n  class Base\n  end\nend\n\nclass Widget < Shop::Base\n",
            ),
            (
                "the superclass named back",
                "widget.rb",
                "Widget < Shop::Base",
                "Widget < ::Base",
            ),
            (
                "a macro swapped in place",
                "widget.rb",
                "add_reader :color",
                "add_helper :color",
            ),
            (
                "a nearer class method of its name",
                "widget.rb",
                "class Widget < ::Base\n",
                "class Middle < Base\n  def self.delegate_all\n  end\nend\n\nclass Widget < Middle\n",
            ),
        ];
        for (what, path, from, to) in edits {
            edit(&mut now, path, from, to);
            index(&mut store, &now);
            let moved = stamps.check(&store, what);
            assert_ne!(moved, placed, "{what} moves a placement");
            placed = moved;
        }

        // The marker's file, moved: every marker in it now says so.
        let (path, _) = now.iter_mut().find(|(p, _)| p == "macros.rb").unwrap();
        *path = "lib/macros.rb".to_string();
        index(&mut store, &now);
        let moved = stamps.check(&store, "the marker's file moved");
        assert_ne!(moved, placed);

        // A call in a method body is no placement fact.
        edit(&mut now, "widget.rb", "    color\n", "    colour\n");
        index(&mut store, &now);
        assert_eq!(stamps.check(&store, "a call in a method body"), moved);

        // Away to another branch, and back.
        index(&mut store, &files(&[("other.rb", "class Other\nend\n")]));
        stamps.check(&store, "another branch");
        index(&mut store, &start);
        stamps.check(&store, "the first branch again");
        assert!(stamps.revisits >= 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A seeded xorshift: the same seed edits the same lines.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n.max(1) as u64) as usize
        }
    }

    /// Words that make a line a placement fact, likelier to be edited.
    const PLACING: &[&str] = &[
        "define_method",
        "class_eval",
        "module_eval",
        "instance_eval",
        "method_missing",
        "def self.",
        "include",
        "extend",
        "prepend",
        "class ",
        "module ",
    ];

    /// A line that may be a placement fact: one of `PLACING`, or what reads
    /// as a call a body makes on itself (`add_reader :color`).
    fn placing(line: &str) -> bool {
        let first = line
            .trim_start()
            .split([' ', '('])
            .next()
            .unwrap_or_default();
        let call = first.starts_with(|c: char| c.is_ascii_lowercase())
            && first.chars().all(|c| c.is_alphanumeric() || c == '_')
            && !matches!(
                first,
                "def" | "end" | "if" | "unless" | "do" | "else" | "return"
            );
        call || PLACING.iter().any(|word| line.contains(word))
    }

    /// One random edit of the kinds that move placements or should not:
    /// drop, copy or move a line, swap a word for another the files use,
    /// rename a file, or append a comment. What it did, for a failure.
    fn mutate(files: &mut Files, rng: &mut Rng, words: &Words) -> String {
        let at = rng.below(files.len());
        let mut lines: Vec<String> = files[at].1.lines().map(str::to_string).collect();
        let line = {
            let wanted: Vec<usize> = (0..lines.len()).filter(|&i| placing(&lines[i])).collect();
            match (wanted.is_empty(), rng.below(2)) {
                (false, 0) => wanted[rng.below(wanted.len())],
                _ => rng.below(lines.len()),
            }
        };
        let path = files[at].0.clone();
        let what = match (rng.below(6), lines.is_empty()) {
            (0, false) => format!("{path}:{} dropped", line + 1),
            (1, false) => {
                lines.insert(line, lines[line].clone());
                format!("{path}:{} copied", line + 1)
            }
            (2, false) if files.len() > 1 => {
                let moved = lines.remove(line);
                let to = (at + 1 + rng.below(files.len() - 1)) % files.len();
                let mut there: Vec<String> = files[to].1.lines().map(str::to_string).collect();
                let into = rng.below(there.len() + 1);
                there.insert(into, moved);
                files[to].1 = there.join("\n") + "\n";
                format!("{path}:{} moved to {}:{}", line + 1, files[to].0, into + 1)
            }
            (3, false) if !words.all.is_empty() => {
                let old: Vec<String> = lines[line]
                    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .filter(|w| !w.is_empty())
                    .map(str::to_string)
                    .collect();
                // Half the time a call's name for another's: a macro
                // swapped in place.
                let (pick, from) = match rng.below(2) {
                    0 if !words.heads.is_empty() => (0, &words.heads),
                    _ => (rng.below(old.len()), &words.all),
                };
                let Some(old) = old.get(pick) else {
                    return format!("{path}:{} left", line + 1);
                };
                let (from, to) = (old, &from[rng.below(from.len())]);
                let swapped = lines[line].replacen(from.as_str(), to, 1);
                lines[line] = swapped;
                format!("{path}:{} {from} → {to}", line + 1)
            }
            (4, _) => {
                files[at].0 = format!("moved/{path}");
                return format!("{path} renamed");
            }
            _ => {
                lines.push("# touched".to_string());
                format!("{path} commented")
            }
        };
        if what.ends_with("dropped") {
            lines.remove(line);
        }
        files[at].1 = lines.join("\n") + "\n";
        what
    }

    /// The words a case's files use, and the first word of each line that
    /// reads as a call: what an edit swaps in.
    struct Words {
        all: Vec<String>,
        heads: Vec<String>,
    }

    impl Words {
        fn of(files: &Files) -> Words {
            let mut all = Vec::new();
            let mut heads = Vec::new();
            for (_, source) in files {
                for line in source.lines() {
                    let mut words = line
                        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .filter(|w| w.len() > 2);
                    if placing(line)
                        && let Some(head) = line.trim_start().split([' ', '(']).next()
                    {
                        heads.push(head.to_string());
                    }
                    all.extend(words.by_ref().map(str::to_string));
                }
            }
            for list in [&mut all, &mut heads] {
                list.sort();
                list.dedup();
            }
            Words { all, heads }
        }
    }

    fn ruby_files(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                ruby_files(&path, found);
            } else if path.extension().is_some_and(|ext| ext == "rb") {
                found.push(path);
            }
        }
    }

    /// Random edits of the testbed's cases that place markers or mixins,
    /// and of each directory under `TREKR_PLACED_ORACLE` (colon-separated)
    /// taken as one case: no two states under one stamp place differently.
    /// `TREKR_PLACED_STEPS` sets the edits per case, and a run that sets it
    /// takes every such case rather than a sample.
    #[test]
    fn random_edits_place_by_the_stamp() {
        let testbed = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testbed");
        let mut cases: Vec<PathBuf> = std::fs::read_dir(&testbed)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        cases.sort();
        let steps: Option<usize> = std::env::var("TREKR_PLACED_STEPS")
            .ok()
            .map(|n| n.parse().unwrap());
        let oracle = std::env::var("TREKR_PLACED_ORACLE").unwrap_or_default();
        let extra: Vec<PathBuf> = oracle
            .split(':')
            .filter(|root| !root.is_empty())
            .map(PathBuf::from)
            .collect();
        let seed = std::env::var("TREKR_PLACED_SEED").map_or(1, |n| n.parse().unwrap());
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ seed);
        let mut revisits = 0;
        let mut checked = 0;
        for (n, case) in cases.iter().chain(&extra).enumerate() {
            let mut paths = Vec::new();
            ruby_files(case, &mut paths);
            let mut now: Files = paths
                .iter()
                .filter_map(|path| {
                    let source = crate::scan::read_text(path).ok()?;
                    let relative = path.strip_prefix(case).ok()?.to_string_lossy();
                    Some((relative.into_owned(), source))
                })
                .collect();
            now.sort();
            let places = now.iter().any(|(_, source)| {
                [
                    "define_method",
                    "class_eval",
                    "module_eval",
                    "method_missing",
                    "def self.",
                ]
                .iter()
                .any(|word| source.contains(word))
            });
            // The gate's run: every fourth case that places anything.
            if now.is_empty() || !places || (steps.is_none() && n % 4 != 0 && n < cases.len()) {
                continue;
            }
            checked += 1;
            let words = Words::of(&now);
            let (dir, mut store) = store(&format!("random-{n}"));
            let mut stamps = Stamps::new();
            let mut history = vec![now.clone()];
            index(&mut store, &now);
            stamps.check(&store, &format!("{} as written", case.display()));
            let mut done = Vec::new();
            for _ in 0..steps.unwrap_or(12) {
                let what = match rng.below(8) {
                    // A branch switched back to an earlier state.
                    0 => {
                        now = history[rng.below(history.len())].clone();
                        "a branch switched back".to_string()
                    }
                    _ => mutate(&mut now, &mut rng, &words),
                };
                done.push(what);
                history.push(now.clone());
                index(&mut store, &now);
                stamps.check(&store, &format!("{}: {}", case.display(), done.join("; ")));
            }
            revisits += stamps.revisits;
            let _ = std::fs::remove_dir_all(dir);
        }
        assert!(checked > 20, "checked {checked} cases");
        assert!(revisits > checked, "{revisits} states revisited a stamp");
    }
}
