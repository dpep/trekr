//! What a Gemfile or gemspec declares, line by line, and what a lockfile
//! says depends on what: the half of `--dead Gemfile` (DEC-670) that reads
//! no index. Read with Prism, never run.
//!
//! `declared.rs` reads the same files to *resolve* versions and drops what
//! it cannot install (`path:`, `platforms:`); this keeps every line, with
//! where it is and the options that decide how Bundler loads the gem.

use crate::prism::Offsets as _;
use ruby_prism::{Node, Visit};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// How Bundler loads a gem at `Bundler.require`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Require {
    /// No `require:` option: its name is required.
    Auto,
    /// `require: false`: nothing is, until the app requires it.
    Off,
    /// `require: "x"` or a list: these paths instead of its name.
    Paths(Vec<String>),
}

/// One `gem` line, or one gemspec `add_*dependency`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Declaration {
    pub(crate) name: String,
    pub(crate) line: u32,
    pub(crate) col: u32,
    /// Bundler groups, as written (`development`, `test`); empty for the
    /// default group. A gemspec's development dependency is `development`.
    pub(crate) groups: Vec<String>,
    pub(crate) require: Require,
    /// `platforms:` or a `platforms` block; empty for every platform.
    pub(crate) platforms: Vec<String>,
    /// `path:`, `git:` or `github:`: not a release from a gem server.
    pub(crate) local: bool,
    /// `path:`'s directory, or a `path` block's, as written: where its
    /// gemspec is looked for.
    pub(crate) path: Option<String>,
}

/// What a Gemfile or gemspec declares, in source order. Each `gemspec` (a
/// Gemfile pulling in a gemspec's dependencies) is the directory it reads,
/// `.` unless `path:` names another. Each `eval_gemfile` is the file it
/// reads, relative to the file evaling it: a literal, or
/// `File.expand_path(literal, __dir__)` and its kin (`eval_path`). One whose
/// path is computed otherwise is in `unread_evals`, as written.
#[derive(Debug, Default)]
pub(crate) struct Declared {
    pub(crate) gems: Vec<Declaration>,
    pub(crate) gemspecs: Vec<String>,
    pub(crate) evals: Vec<String>,
    pub(crate) unread_evals: Vec<String>,
}

pub(crate) fn declarations(source: &[u8]) -> Declared {
    let parsed = crate::prism::parse(source);
    let mut reader = Reader {
        source,
        groups: Vec::new(),
        platforms: Vec::new(),
        paths: Vec::new(),
        git_sources: ["github", "gist", "bitbucket"].map(String::from).to_vec(),
        found: Declared::default(),
    };
    reader.visit(&parsed.node());
    reader.found
}

struct Reader<'s> {
    source: &'s [u8],
    /// The `group` blocks the reader is inside, outermost first.
    groups: Vec<Vec<String>>,
    platforms: Vec<Vec<String>>,
    /// The `path "dir" do` blocks the reader is inside, innermost last.
    paths: Vec<String>,
    /// The options naming a git repository: Bundler's own and each
    /// `git_source(:name)` the Gemfile adds.
    git_sources: Vec<String>,
    found: Declared,
}

impl Reader<'_> {
    fn place(&self, offset: usize) -> (u32, u32) {
        let before = &self.source[..offset.min(self.source.len())];
        let line = before.iter().filter(|b| **b == b'\n').count() as u32 + 1;
        let col = before.iter().rev().take_while(|b| **b != b'\n').count() as u32 + 1;
        (line, col)
    }

    fn declaration(
        &self,
        call: &ruby_prism::CallNode<'_>,
        development: bool,
    ) -> Option<Declaration> {
        let gemfile = call.name().as_slice() == b"gem";
        let args: Vec<Node<'_>> = call.arguments()?.arguments().iter().collect();
        let name = string(args.first()?)?;
        let mut groups: Vec<String> = self.groups.iter().flatten().cloned().collect();
        let mut platforms: Vec<String> = self.platforms.iter().flatten().cloned().collect();
        if development {
            groups.push("development".to_string());
        }
        let mut require = Require::Auto;
        let mut path = self.paths.last().cloned().filter(|_| gemfile);
        let mut local = path.is_some();
        for arg in &args[1..] {
            let Some(options) = arg.as_keyword_hash_node() else {
                continue;
            };
            if !gemfile {
                continue;
            }
            for assoc in options.elements().iter().filter_map(|e| e.as_assoc_node()) {
                let value = assoc.value();
                let key = symbol(&assoc.key());
                // A source of its own overrides an enclosing `path` block's.
                if let Some(key) = key.as_deref()
                    && (key == "git"
                        || key == "source"
                        || self.git_sources.iter().any(|g| g == key))
                {
                    local = key != "source";
                    path = None;
                }
                match key.as_deref() {
                    Some("group" | "groups") => groups.extend(names(&value)),
                    Some("platform" | "platforms") => platforms.extend(names(&value)),
                    Some("path") => {
                        local = true;
                        path = string(&value);
                    }
                    Some("require") => {
                        require = if value.as_false_node().is_some() {
                            Require::Off
                        } else {
                            Require::Paths(names(&value))
                        }
                    }
                    _ => {}
                }
            }
        }
        let (line, col) = self.place(call.location().start_offset());
        groups.sort();
        groups.dedup();
        Some(Declaration {
            name,
            line,
            col,
            groups,
            require,
            platforms,
            local,
            path,
        })
    }
}

impl<'pr> Visit<'pr> for Reader<'_> {
    fn visit_call_node(&mut self, node: &ruby_prism::CallNode<'pr>) {
        let name = node.name();
        if name.as_slice() == b"path"
            && node.receiver().is_none()
            && let Some(block) = node.block().and_then(|b| b.as_block_node())
            && let Some(dir) = node
                .arguments()
                .and_then(|args| args.arguments().iter().next())
                .and_then(|arg| string(&arg))
        {
            self.paths.push(dir);
            if let Some(body) = block.body() {
                self.visit(&body);
            }
            self.paths.pop();
            return;
        }
        if name.as_slice() == b"git_source"
            && node.receiver().is_none()
            && let Some(source) = node
                .arguments()
                .and_then(|args| args.arguments().iter().next())
                .and_then(|arg| symbol(&arg))
        {
            self.git_sources.push(source);
        }
        let scoped = match name.as_slice() {
            b"group" => Some(true),
            b"platforms" | b"platform" => Some(false),
            _ => None,
        };
        if let Some(group) = scoped
            && node.receiver().is_none()
            && let Some(block) = node.block().and_then(|b| b.as_block_node())
        {
            let named: Vec<String> = node
                .arguments()
                .map(|args| args.arguments().iter().flat_map(|a| names(&a)).collect())
                .unwrap_or_default();
            match group {
                true => self.groups.push(named),
                false => self.platforms.push(named),
            }
            if let Some(body) = block.body() {
                self.visit(&body);
            }
            match group {
                true => self.groups.pop(),
                false => self.platforms.pop(),
            };
            return;
        }
        let development = match name.as_slice() {
            b"gem" if node.receiver().is_none() => Some(false),
            b"add_dependency" | b"add_runtime_dependency" => Some(false),
            b"add_development_dependency" => Some(true),
            b"gemspec" if node.receiver().is_none() => {
                let path = node
                    .arguments()
                    .into_iter()
                    .flat_map(|args| args.arguments().iter())
                    .filter_map(|arg| arg.as_keyword_hash_node())
                    .flat_map(|options| options.elements().iter())
                    .filter_map(|e| e.as_assoc_node())
                    .find(|assoc| symbol(&assoc.key()).as_deref() == Some("path"))
                    .and_then(|assoc| string(&assoc.value()));
                self.found
                    .gemspecs
                    .push(path.unwrap_or_else(|| ".".to_string()));
                None
            }
            b"eval_gemfile" if node.receiver().is_none() => {
                if let Some(arg) = node
                    .arguments()
                    .and_then(|args| args.arguments().iter().next())
                {
                    match eval_path(&arg) {
                        Some(file) => self.found.evals.push(file),
                        None => self
                            .found
                            .unread_evals
                            .push(String::from_utf8_lossy(arg.location().as_slice()).into_owned()),
                    }
                }
                None
            }
            _ => None,
        };
        if let Some(development) = development
            && let Some(declaration) = self.declaration(node, development)
        {
            self.found.gems.push(declaration);
        }
        ruby_prism::visit_call_node(self, node);
    }
}

fn string(node: &Node<'_>) -> Option<String> {
    if let Some(call) = node.as_call_node()
        && call.name().as_slice() == b"freeze"
    {
        return string(&call.receiver()?);
    }
    let string = node.as_string_node()?;
    String::from_utf8(string.unescaped().to_vec()).ok()
}

fn symbol(node: &Node<'_>) -> Option<String> {
    let symbol = node.as_symbol_node()?;
    String::from_utf8(symbol.unescaped().to_vec()).ok()
}

/// The file an `eval_gemfile` names, relative to the file evaling it: a
/// literal; `File.expand_path(literal, __dir__)` or `File.join(__dir__,
/// literal)`, the same; `File.expand_path("../x", __FILE__)`, `x`, as the
/// path is taken from the file's name. None for anything else.
fn eval_path(node: &Node<'_>) -> Option<String> {
    if let Some(literal) = string(node) {
        return Some(literal);
    }
    let call = node.as_call_node()?;
    let on_file = call
        .receiver()?
        .as_constant_read_node()
        .is_some_and(|c| c.name().as_slice() == b"File");
    let args: Vec<Node<'_>> = call.arguments()?.arguments().iter().collect();
    let dir = |node: &Node<'_>| {
        node.as_call_node().is_some_and(|c| {
            c.name().as_slice() == b"__dir__" && c.receiver().is_none() && c.arguments().is_none()
        })
    };
    match (call.name().as_slice(), args.as_slice()) {
        _ if !on_file => None,
        (b"expand_path", [path, base]) if dir(base) => string(path),
        (b"expand_path", [path, base]) if base.as_source_file_node().is_some() => {
            string(path)?.strip_prefix("../").map(str::to_string)
        }
        (b"join", [base, path]) if dir(base) => string(path),
        _ => None,
    }
}

/// The names a symbol, string, or a list of them writes.
fn names(node: &Node<'_>) -> Vec<String> {
    if let Some(array) = node.as_array_node() {
        return array.elements().iter().flat_map(|e| names(&e)).collect();
    }
    symbol(node).or_else(|| string(node)).into_iter().collect()
}

/// What a lockfile says: each gem's own dependencies, by name, and the
/// gems the Gemfile asked for (`DEPENDENCIES`).
#[derive(Debug, Default)]
pub(crate) struct Lock {
    pub(crate) needs: HashMap<String, BTreeSet<String>>,
    pub(crate) direct: BTreeSet<String>,
    /// Specs from a `GIT` or `PATH` source: no release on a gem server.
    pub(crate) local: BTreeSet<String>,
}

impl Lock {
    /// A spec is indented four spaces, `name (version)`; its dependencies
    /// six. `DEPENDENCIES` lists the asked-for gems at two, `name!` for one
    /// from a git or path source.
    pub(crate) fn parse(text: &str) -> Lock {
        let mut lock = Lock::default();
        let mut section = "";
        let mut spec: Option<String> = None;
        for line in text.lines() {
            let trimmed = line.trim_end();
            if trimmed.is_empty() {
                continue;
            }
            if !trimmed.starts_with(' ') {
                section = trimmed;
                spec = None;
                continue;
            }
            let indent = trimmed.len() - trimmed.trim_start().len();
            let name = trimmed
                .trim_start()
                .split([' ', '!'])
                .next()
                .unwrap_or_default()
                .to_string();
            if name.is_empty() || name.ends_with(':') {
                continue;
            }
            match (section, indent) {
                ("DEPENDENCIES", 2) => {
                    lock.direct.insert(name);
                }
                ("GEM" | "GIT" | "PATH", 4) => {
                    lock.needs.entry(name.clone()).or_default();
                    if section != "GEM" {
                        lock.local.insert(name.clone());
                    }
                    spec = Some(name);
                }
                ("GEM" | "GIT" | "PATH", 6) => {
                    if let Some(spec) = &spec {
                        lock.needs.entry(spec.clone()).or_default().insert(name);
                    }
                }
                _ => {}
            }
        }
        lock
    }

    /// With no lockfile, what each installed gem's specification says it
    /// needs: a gem without a lock still brings its dependencies.
    pub(crate) fn from_installed(installed: &HashMap<String, String>) -> Lock {
        let mut lock = Lock::default();
        for (name, dir) in installed {
            let dir = std::path::Path::new(dir);
            let version = dir
                .file_name()
                .and_then(|base| base.to_str()?.strip_prefix(&format!("{name}-")))
                .unwrap_or_default();
            let needs = super::declared::runtime_needs(dir, name, version);
            lock.needs.insert(name.clone(), needs.into_iter().collect());
        }
        lock
    }

    /// Every gem `name` brings into the bundle, itself excluded.
    pub(crate) fn closure(&self, name: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut todo = vec![name.to_string()];
        while let Some(next) = todo.pop() {
            for dep in self.needs.get(&next).into_iter().flatten() {
                if dep != name && seen.insert(dep.clone()) {
                    todo.push(dep.clone());
                }
            }
        }
        seen
    }

    /// The gems that need `name`, directly.
    pub(crate) fn needed_by(&self, name: &str) -> Vec<String> {
        let by: BTreeMap<&String, ()> = self
            .needs
            .iter()
            .filter(|(_, deps)| deps.contains(name))
            .map(|(spec, _)| (spec, ()))
            .collect();
        by.into_keys().cloned().collect()
    }
}

/// The name a gemspec gives its gem (`s.name = "billing-engine"`), which is
/// how Bundler picks a path or git source's gemspec, whatever the file is
/// called. `None` when it is not written as a literal.
pub(crate) fn gemspec_name(source: &[u8]) -> Option<String> {
    struct Finder(Option<String>);
    impl<'pr> Visit<'pr> for Finder {
        fn visit_call_node(&mut self, node: &ruby_prism::CallNode<'pr>) {
            // `s.name = "x"`, or `Gem::Specification.new("x", "1.0")`.
            let named = match node.name().as_slice() {
                b"name=" => true,
                b"new" => node.receiver().is_some_and(|r| {
                    r.as_constant_path_node().is_some_and(|path| {
                        path.name()
                            .is_some_and(|n| n.as_slice() == b"Specification")
                    })
                }),
                _ => false,
            };
            if self.0.is_none()
                && named
                && let Some(value) = node.arguments().and_then(|a| a.arguments().iter().next())
            {
                self.0 = string(&value);
            }
            ruby_prism::visit_call_node(self, node);
        }
    }
    let parsed = crate::prism::parse(source);
    let mut finder = Finder(None);
    finder.visit(&parsed.node());
    finder.0
}

/// An installed gem's specification, as rubygems writes it: the commands
/// it installs (`executables`) and whether it compiles (`extensions`). A
/// list written any way but one literal array (`s.executables << "x"`, a
/// computed list) is `None`, for the caller to look on disk; one not
/// written is empty, as rubygems defaults it (mini_mime ships a
/// `bin/db_pull_request` it does not install).
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Spec {
    pub(crate) executables: Option<Vec<String>>,
    pub(crate) extensions: bool,
}

pub(crate) fn spec(source: &[u8]) -> Spec {
    /// The spec as read, and whether `executables` was written any way
    /// but one literal array.
    struct Finder(Spec, bool);
    impl<'pr> Visit<'pr> for Finder {
        fn visit_call_operator_write_node(
            &mut self,
            node: &ruby_prism::CallOperatorWriteNode<'pr>,
        ) {
            self.1 |= node.read_name().as_slice() == b"executables";
            ruby_prism::visit_call_operator_write_node(self, node);
        }

        fn visit_call_or_write_node(&mut self, node: &ruby_prism::CallOrWriteNode<'pr>) {
            self.1 |= node.read_name().as_slice() == b"executables";
            ruby_prism::visit_call_or_write_node(self, node);
        }

        fn visit_call_node(&mut self, node: &ruby_prism::CallNode<'pr>) {
            let value = node
                .arguments()
                .and_then(|args| args.arguments().iter().next());
            match (node.name().as_slice(), value) {
                // Read to be added to: `s.executables << "x"`, `.push`.
                (b"executables", _) => self.1 = true,
                (b"executables=", Some(value)) => {
                    let literal = value.as_array_node().is_some()
                        && value
                            .as_array_node()
                            .is_some_and(|a| a.elements().iter().all(|e| string(&e).is_some()));
                    self.1 |= !literal;
                    self.0.executables = Some(names(&value));
                }
                (b"extensions=", Some(value)) => {
                    self.0.extensions = value
                        .as_array_node()
                        .is_none_or(|a| a.elements().iter().next().is_some());
                }
                _ => {}
            }
            ruby_prism::visit_call_node(self, node);
        }
    }
    let parsed = crate::prism::parse(source);
    let mut finder = Finder(
        Spec {
            executables: Some(Vec::new()),
            extensions: false,
        },
        false,
    );
    finder.visit(&parsed.node());
    let Finder(mut spec, unknown) = finder;
    if unknown {
        spec.executables = None;
    }
    spec
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gem_line_keeps_its_place_its_groups_and_how_it_loads() {
        let found = declarations(
            br#"source "https://rubygems.org"
gem "rails", "~> 7.1"
gem "pg", require: false
group :development, :test do
  gem "rspec-rails"
  platforms :mri do
    gem "debug", require: "debug/prelude"
  end
end
gem "lograge", group: [:production]
gem "local", path: "vendor/local"
git_source(:forge) { |repo| "https://forge.example/#{repo}.git" }
path "components" do
  gem "billing"
  gem "remote", github: "acme/remote"
  gem "forged", forge: "acme/forged"
  gem "hosted", source: "https://gems.example.com"
end
gemspec
gemspec path: "engines/widget"
"#,
        );
        assert_eq!(found.gemspecs, [".", "engines/widget"]);
        let by = |name: &str| found.gems.iter().find(|g| g.name == name).unwrap();
        assert_eq!((by("rails").line, by("rails").col), (2, 1));
        assert_eq!(by("rails").require, Require::Auto);
        assert!(by("rails").groups.is_empty());
        assert_eq!(by("pg").require, Require::Off);
        assert_eq!(by("rspec-rails").groups, ["development", "test"]);
        assert_eq!(by("rspec-rails").line, 5);
        assert_eq!(by("debug").platforms, ["mri"]);
        assert_eq!(
            by("debug").require,
            Require::Paths(vec!["debug/prelude".into()])
        );
        assert_eq!(by("lograge").groups, ["production"]);
        assert!(by("local").local);
        assert_eq!(by("local").path.as_deref(), Some("vendor/local"));
        assert!(!by("rails").local);
        assert!(by("billing").local);
        assert_eq!(by("billing").path.as_deref(), Some("components"));
        // A source of its own overrides the block's path.
        for (name, local) in [("remote", true), ("forged", true), ("hosted", false)] {
            assert_eq!(
                (by(name).path.as_deref(), by(name).local),
                (None, local),
                "{name}"
            );
        }
    }

    #[test]
    fn a_gemspec_names_its_gem_by_name_or_by_new() {
        let named = |s: &str| gemspec_name(s.as_bytes());
        assert_eq!(
            named("Gem::Specification.new do |s|\n  s.name = \"a\"\nend\n").as_deref(),
            Some("a")
        );
        assert_eq!(
            named("Gem::Specification.new(\"b\", \"1.0\") do |s|\nend\n").as_deref(),
            Some("b")
        );
        assert_eq!(
            named("Gem::Specification.new do |s|\n  s.name = File.basename(__FILE__)\nend\n"),
            None
        );
    }

    #[test]
    fn a_gemspec_development_dependency_is_in_the_development_group() {
        let found = declarations(
            br#"Gem::Specification.new do |s|
  s.add_dependency "rack", ">= 2"
  s.add_development_dependency "rspec"
end
"#,
        );
        let names: Vec<(&str, &[String])> = found
            .gems
            .iter()
            .map(|g| (g.name.as_str(), g.groups.as_slice()))
            .collect();
        assert_eq!(names[0], ("rack", &[][..]));
        assert_eq!(names[1].0, "rspec");
        assert_eq!(names[1].1, ["development"]);
    }

    #[test]
    fn a_lockfile_says_what_each_gem_brings_and_what_was_asked_for() {
        let lock = Lock::parse(
            "GEM\n  remote: https://rubygems.org/\n  specs:\n    a (1.0)\n      b (>= 1)\n    \
             b (1.0)\n      c\n    c (1.0)\n    d (1.0)\n\nPLATFORMS\n  ruby\n\n\
             DEPENDENCIES\n  a (~> 1)\n  d!\n\nBUNDLED WITH\n   2.5.0\n",
        );
        assert_eq!(lock.direct, ["a", "d"].map(String::from).into());
        assert_eq!(lock.closure("a"), ["b", "c"].map(String::from).into());
        assert_eq!(lock.needed_by("c"), ["b"]);
        assert!(lock.closure("d").is_empty());
    }

    #[test]
    fn a_specification_names_its_commands_when_it_lists_them() {
        let found = spec(
            br#"Gem::Specification.new do |s|
  s.executables = ["rubocop".freeze]
  s.extensions = ["ext/x/extconf.rb".freeze]
end
"#,
        );
        assert_eq!(found.executables, Some(vec!["rubocop".to_string()]));
        assert!(found.extensions);
        let computed =
            spec(b"Gem::Specification.new { |s| s.executables = s.files.grep(%r{^exe/}) }");
        assert_eq!(computed.executables, None);
        assert!(!computed.extensions);
        let unwritten = spec(b"Gem::Specification.new { |s| s.name = \"mini_mime\" }");
        assert_eq!(unwritten.executables, Some(Vec::new()));
        for added in [
            "s.executables << \"lint\"",
            "s.executables.push(\"lint\")",
            "s.executables += [\"lint\"]",
            "s.executables = [\"a\"]; s.executables << \"lint\"",
        ] {
            let source = format!("Gem::Specification.new {{ |s| {added} }}");
            assert_eq!(spec(source.as_bytes()).executables, None, "{added}");
        }
    }
}
