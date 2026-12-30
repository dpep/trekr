//! Which of a checkout's files a few files most likely need (DEC-322).
//!
//! A first index reads the files someone is looking at before the rest, and
//! with them the files their constants most likely live in. "Most likely" is
//! the autoloader's own convention — `Admin::UserReport` in
//! `admin/user_report.rb`, under whichever root — tried for each scope the
//! reference is written in, as Ruby's lookup would. Only an order: a wrong
//! guess costs a file read early, never an answer.

use super::Files;
use crate::core::Facts;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

/// At most this many files for one constant: a name every copy of a gem
/// defines would otherwise pull them all forward.
const PER_NAME: usize = 4;

/// Files `facts` (each read from the path beside it) most likely name,
/// nearest first, at most `cap` of them, none of `from` itself.
pub(crate) fn nearby(files: &Files, from: &[(String, Facts)], cap: usize) -> Vec<String> {
    let by_name = ByName::of(files);
    let mut seen: HashSet<&str> = from.iter().map(|(path, _)| path.as_str()).collect();
    let mut out = Vec::new();
    for (name, nesting) in from.iter().flat_map(|(_, facts)| written(facts)) {
        for path in by_name.holding(name, nesting) {
            if seen.insert(path) {
                out.push(path.to_string());
                if out.len() >= cap {
                    return out;
                }
            }
        }
    }
    out
}

/// The files `from`'s classes and modules inherit through, by the same
/// convention: their superclasses' and mixins' files, those files' own, and
/// so on up, nearest first, at most `cap`. A method called on `self` is as
/// likely in any of them, and only the first hop is a constant `from` names.
pub(crate) fn ancestors(
    files: &Files,
    from: &[(String, Facts)],
    cap: usize,
    read: impl Fn(&str) -> Option<Facts>,
) -> Vec<(String, Facts)> {
    let by_name = ByName::of(files);
    let mut seen: HashSet<&str> = from.iter().map(|(path, _)| path.as_str()).collect();
    let mut out: Vec<(String, Facts)> = Vec::new();
    let mut at = 0usize;
    loop {
        let facts = match at.checked_sub(from.len()) {
            None => &from[at].1,
            Some(at) => match out.get(at) {
                Some((_, facts)) => facts,
                None => return out,
            },
        };
        let above: Vec<&str> = inherited(facts)
            .flat_map(|(name, nesting)| by_name.holding(name, nesting))
            .filter(|path| seen.insert(path))
            .collect();
        for path in above {
            if out.len() >= cap {
                return out;
            }
            out.extend(read(path).map(|facts| (path.to_string(), facts)));
        }
        at += 1;
    }
}

/// A checkout's paths by file name, to find a constant's file under any root.
struct ByName<'a>(HashMap<&'a str, Vec<&'a str>>);

impl<'a> ByName<'a> {
    fn of(files: &'a Files) -> ByName<'a> {
        let mut by_name: HashMap<&str, Vec<&str>> = HashMap::new();
        for path in files.keys() {
            let name = path.rsplit('/').next().unwrap_or(path);
            by_name.entry(name).or_default().push(path);
        }
        ByName(by_name)
    }

    /// The files `name`, written inside `nesting`, most likely lives in.
    fn holding(&self, name: &str, nesting: &[String]) -> Vec<&'a str> {
        let mut out = Vec::new();
        for candidate in candidates(name, nesting) {
            let file = candidate.rsplit('/').next().unwrap_or(&candidate);
            let paths = self.0.get(file).into_iter().flatten();
            let found = paths.filter(|path| {
                **path == candidate
                    || path
                        .strip_suffix(candidate.as_str())
                        .is_some_and(|dir| dir.ends_with('/'))
            });
            out.extend(found.take(PER_NAME));
        }
        out
    }
}

/// Which of `gems` (each with its listed `lib/`) hold a file `from`'s
/// constants most likely live in, by the same convention: the gem whose
/// `lib/` has `active_support/concern.rb` for `ActiveSupport::Concern`.
pub(crate) fn gems_named(
    gems: &[(PathBuf, Vec<String>)],
    from: &[(String, Facts)],
) -> HashSet<usize> {
    let holding = by_path(gems);
    let mut named = HashSet::new();
    for (name, nesting) in from.iter().flat_map(|(_, facts)| written(facts)) {
        for candidate in candidates(name, nesting) {
            if let Some(gems) = holding.get(format!("lib/{candidate}").as_str()) {
                named.extend(gems);
            }
        }
    }
    named
}

/// Which of `gems` the classes and modules of `from` inherit through:
/// `ActiveRecord::Base`'s gem, and the ones its own mixins live in, where
/// `validates` is. At most `cap` of the gems' files are read to find out.
pub(crate) fn gems_inherited<'a>(
    gems: &[(PathBuf, Vec<String>)],
    from: impl Iterator<Item = &'a Facts>,
    cap: usize,
    read: impl Fn(&Path, &str) -> Option<Facts>,
) -> HashSet<usize> {
    let holding = by_path(gems);
    let mut seen: HashSet<(usize, String)> = HashSet::new();
    let mut queue: VecDeque<(usize, String)> = VecDeque::new();
    let mut climb = |facts: &Facts, queue: &mut VecDeque<(usize, String)>| {
        for (name, nesting) in inherited(facts) {
            // A name no file is called by (`Sidekiq::Worker`, an alias) is
            // most likely written in the gem its namespace is.
            let mut name = name;
            loop {
                let mut held = false;
                for candidate in candidates(name, nesting) {
                    let path = format!("lib/{candidate}");
                    for &gem in holding.get(path.as_str()).into_iter().flatten() {
                        held = true;
                        if seen.insert((gem, path.clone())) {
                            queue.push_back((gem, path.clone()));
                        }
                    }
                }
                match name.rsplit_once("::") {
                    Some((namespace, _)) if !held && !namespace.is_empty() => name = namespace,
                    _ => break,
                }
            }
        }
    };
    from.for_each(|facts| climb(facts, &mut queue));
    let mut through = HashSet::new();
    let mut left = cap;
    while let Some((gem, path)) = queue.pop_front() {
        through.insert(gem);
        if left > 0 {
            left -= 1;
            if let Some(facts) = read(&gems[gem].0, &path) {
                climb(&facts, &mut queue);
            }
        }
    }
    through
}

/// Which of `gems` list each path.
fn by_path(gems: &[(PathBuf, Vec<String>)]) -> HashMap<&str, Vec<usize>> {
    let mut holding: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, (_, paths)) in gems.iter().enumerate() {
        for path in paths {
            holding.entry(path.as_str()).or_default().push(at);
        }
    }
    holding
}

/// The constants a file's code names, each with the scopes it is written in:
/// its references, and the targets of its `include`s, superclasses and kin.
fn written(facts: &Facts) -> impl Iterator<Item = (&str, &[String])> {
    facts
        .const_refs
        .iter()
        .map(|r| (r.name.as_str(), r.nesting.as_slice()))
        .chain(inherited(facts))
}

/// The superclasses and mixins a file names, each with the scopes around it.
fn inherited(facts: &Facts) -> impl Iterator<Item = (&str, &[String])> {
    facts
        .ancestry
        .iter()
        .filter(|edge| edge.target != "self")
        .map(|edge| (edge.target.as_str(), edge.owner.get(1..).unwrap_or(&[])))
}

/// Where the autoloader would look for `name` written inside `nesting`
/// (innermost first): each enclosing scope's file for it, innermost first,
/// then the top level's. `::Foo` is only the top level's.
fn candidates(name: &str, nesting: &[String]) -> Vec<String> {
    if let Some(top) = name.strip_prefix("::") {
        return vec![file_of(top)];
    }
    let mut out: Vec<String> = (0..nesting.len())
        .map(|at| {
            let scope: Vec<&str> = nesting[at..].iter().rev().map(String::as_str).collect();
            file_of(&format!("{}::{name}", scope.join("::")))
        })
        .collect();
    out.push(file_of(name));
    out
}

/// `Admin::UserReport` → `admin/user_report.rb`, as ActiveSupport's
/// `underscore` spells it: `HTMLParser` → `html_parser`.
fn file_of(constant: &str) -> String {
    let parts: Vec<String> = constant.split("::").map(underscore).collect();
    format!("{}.rb", parts.join("/"))
}

pub(crate) fn underscore(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut out = String::with_capacity(word.len() + 4);
    for (at, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() && at > 0 {
            let before = chars[at - 1];
            let after_lower = chars.get(at + 1).is_some_and(char::is_ascii_lowercase);
            if before.is_ascii_lowercase()
                || before.is_ascii_digit()
                || (before.is_ascii_uppercase() && after_lower)
            {
                out.push('_');
            }
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Oid;

    fn files(paths: &[&str]) -> Files {
        paths
            .iter()
            .map(|p| (p.to_string(), Oid(String::new())))
            .collect()
    }

    #[test]
    fn spells_a_constant_as_the_autoloader_does() {
        assert_eq!(file_of("Admin::UserReport"), "admin/user_report.rb");
        assert_eq!(file_of("HTMLParser"), "html_parser.rb");
        assert_eq!(file_of("OAuth2Token"), "o_auth2_token.rb");
        assert_eq!(file_of("Widget"), "widget.rb");
    }

    #[test]
    fn finds_a_constants_file_under_any_root_innermost_scope_first() {
        let source =
            b"class Shop\n  def go\n    Report.new\n    Widget\n    ::Gadget\n  end\nend\n";
        let facts = crate::extract::extract(source);
        let tree = files(&[
            "app/models/shop.rb",
            "app/models/shop/report.rb",
            "app/models/report.rb",
            "lib/widget.rb",
            "lib/gadget.rb",
            "lib/not_widget.rb",
            "app/models/unrelated.rb",
        ]);
        let near = nearby(&tree, &[("app/models/shop.rb".into(), facts)], 10);
        assert_eq!(
            near,
            [
                "app/models/shop/report.rb",
                "app/models/report.rb",
                "lib/widget.rb",
                "lib/gadget.rb"
            ]
        );
    }

    #[test]
    fn names_the_gem_whose_lib_holds_a_constants_file() {
        let facts = crate::extract::extract(b"class Widget\n  include Kit::Sorting\nend\n");
        let listed = |paths: &[&str]| paths.iter().map(|p| p.to_string()).collect();
        let gems = vec![
            (
                "/gems/other".into(),
                listed(&["lib/other.rb", "lib/sorting.rb"]),
            ),
            (
                "/gems/kit".into(),
                listed(&["lib/kit.rb", "lib/kit/sorting.rb"]),
            ),
        ];
        let named = gems_named(&gems, &[("widget.rb".into(), facts)]);
        assert_eq!(named, HashSet::from([1]));
    }

    /// Files by path, read as an index would.
    fn sources<'a>(of: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<Facts> + 'a {
        move |path| {
            let (_, source) = of.iter().find(|(at, _)| *at == path)?;
            Some(crate::extract::extract(source.as_bytes()))
        }
    }

    #[test]
    fn climbs_to_the_files_a_class_inherits_through_and_ends_on_a_loop() {
        let of = [
            (
                "app/base.rb",
                "class Base\n  include Kit\n  Unrelated\nend\n",
            ),
            ("lib/kit.rb", "module Kit\n  include Kit::Deep\nend\n"),
            ("lib/kit/deep.rb", "module Kit::Deep\n  include Kit\nend\n"),
            ("lib/unrelated.rb", "module Unrelated\nend\n"),
        ];
        let paths: Vec<&str> = of.iter().map(|(path, _)| *path).collect();
        let open = [(
            "app/widget.rb".to_string(),
            crate::extract::extract(b"class Widget < Base\nend\n"),
        )];
        let climbed = |cap| -> Vec<String> {
            let found = ancestors(&files(&paths), &open, cap, sources(&of));
            found.into_iter().map(|(path, _)| path).collect()
        };
        assert_eq!(
            climbed(10),
            ["app/base.rb", "lib/kit.rb", "lib/kit/deep.rb"]
        );
        assert_eq!(climbed(2), ["app/base.rb", "lib/kit.rb"]);
    }

    #[test]
    fn names_the_gems_a_class_inherits_through_past_the_one_it_names() {
        let of = [
            (
                "lib/record/base.rb",
                "module Record\n  class Base\n    include Checks\n    Other\n  end\nend\n",
            ),
            (
                "lib/record/checks.rb",
                "module Record::Checks\n  include Model::Checks\nend\n",
            ),
            ("lib/model/checks.rb", "module Model::Checks\nend\n"),
        ];
        let gem = |root: &str, paths: &[&str]| -> (PathBuf, Vec<String>) {
            (root.into(), paths.iter().map(|p| p.to_string()).collect())
        };
        let gems = [
            gem(
                "/gems/record",
                &["lib/record/base.rb", "lib/record/checks.rb"],
            ),
            gem("/gems/other", &["lib/other.rb"]),
            gem("/gems/model", &["lib/model/checks.rb"]),
        ];
        let open = crate::extract::extract(b"class Widget < Record::Base\nend\n");
        let through = |cap| {
            gems_inherited(&gems, std::iter::once(&open), cap, |_, path| {
                sources(&of)(path)
            })
        };
        assert_eq!(through(10), HashSet::from([0, 2]));
        assert_eq!(through(1), HashSet::from([0]));
    }

    #[test]
    fn a_mixin_no_file_is_named_for_is_in_its_namespaces_gem() {
        let listed = |path: &str| vec![path.to_string()];
        let gems = [
            ("/gems/other".into(), listed("lib/other.rb")),
            ("/gems/queue".into(), listed("lib/queue.rb")),
        ];
        let open = crate::extract::extract(
            b"class Send\n  include Queue::Worker\n  include Gone::Worker\nend\n",
        );
        let through = gems_inherited(&gems, std::iter::once(&open), 10, |_, _| None);
        assert_eq!(through, HashSet::from([1]));
    }

    #[test]
    fn stops_at_its_cap_and_never_lists_a_file_it_was_given() {
        let facts = crate::extract::extract(b"A\nB\nC\nSelf\n");
        let tree = files(&["a.rb", "b.rb", "c.rb", "self.rb"]);
        let near = nearby(&tree, &[("self.rb".into(), facts)], 2);
        assert_eq!(near, ["a.rb", "b.rb"]);
    }
}
