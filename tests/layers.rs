//! The fronts sit on the engine, never the engine on a front, and neither
//! front on the other: the LSP does not borrow the CLI's query logic, and
//! resolve does not reach into the LSP for a helper. Extraction is a function
//! of one file's bytes, so it names nothing that reads a checkout. A leak
//! compiles fine, so this reads the source for one.

#![allow(
    clippy::disallowed_methods,
    reason = "a test reads its own fixtures and scratch files"
)]

use std::path::{Path, PathBuf};

/// The layers a module under `src/<top>` may not name.
fn forbidden(top: &str) -> &'static [&'static str] {
    match top {
        "main.rs" | "lib.rs" => &[],
        "cli" => &["serve"],
        "serve" => &["cli"],
        "extract" => &["cli", "serve", "query", "resolve", "tree", "store"],
        _ => &["cli", "serve"],
    }
}

fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("src is readable").flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

/// Does `line` name `crate::<front>`, directly or in a `use crate::{…}` group?
fn names(line: &str, front: &str) -> bool {
    let direct = format!("crate::{front}");
    let at_boundary = |text: &str, word: &str| {
        text.match_indices(word).any(|(at, _)| {
            !text[at + word.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
        })
    };
    at_boundary(line, &direct)
        || line.split("crate::{").skip(1).any(|group| {
            let group = group.split('}').next().unwrap_or_default();
            group
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|word| word == front)
        })
}

#[test]
fn no_layer_imports_one_above_it() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let mut leaks = Vec::new();
    for file in &files {
        let relative = file.strip_prefix(&src).unwrap();
        let top = relative.components().next().unwrap().as_os_str();
        let fronts = forbidden(&top.to_string_lossy());
        let text = std::fs::read_to_string(file).unwrap();
        for (n, line) in text.lines().enumerate() {
            for front in fronts.iter().filter(|front| names(line, front)) {
                leaks.push(format!(
                    "{}:{} names crate::{front}",
                    relative.display(),
                    n + 1
                ));
            }
        }
    }
    assert!(leaks.is_empty(), "{}", leaks.join("\n"));
}

#[test]
fn a_front_is_found_however_it_is_imported() {
    assert!(names("use crate::cli::position;", "cli"));
    assert!(names(
        "    let x = crate::serve::vars::analyze(s);",
        "serve"
    ));
    assert!(names("use crate::{core, serve::fresh};", "serve"));
    assert!(!names("use crate::client::x;", "cli"));
    assert!(!names("use crate::{core, server};", "serve"));
}

/// Past the blob layer, whether a module is a concern's `ClassMethods`, and
/// what `self` can be, are asked of the tree (`holders_of`, `self_is`): a
/// name test there disagreed with the tree's and bred two hunts' regressions
/// (DEC-903). The extractor's is a hint, made before any tree exists.
#[test]
fn only_the_extractor_and_the_tree_name_class_methods() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let mut tests = Vec::new();
    for file in &files {
        let relative = file.strip_prefix(&src).unwrap();
        let top = relative.components().next().unwrap().as_os_str();
        if top == "extract" || top == "tree" {
            continue;
        }
        let text = std::fs::read_to_string(file).unwrap();
        for (n, line) in text.lines().enumerate() {
            if line.contains("\"ClassMethods\"") || line.contains("\"::ClassMethods\"") {
                tests.push(format!("{}:{}", relative.display(), n + 1));
            }
        }
    }
    assert!(
        tests.is_empty(),
        "a ClassMethods name test: {}",
        tests.join(", ")
    );
}

/// A key over the tree's code reads `files::SOURCES`, never a list of its
/// own: a hand-picked list is how a key came to miss code it ran on
/// (DEC-942). So the tree's and core's Rust sources are named by
/// `include_str!` only there.
#[test]
fn only_the_code_digest_includes_tree_and_core_sources() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .canonicalize()
        .unwrap();
    let digest = src.join("tree/files.rs");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let mut found = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        for (n, line) in text.lines().enumerate() {
            let Some((_, rest)) = line.split_once("include_str!(\"") else {
                continue;
            };
            let Some((included, _)) = rest.split_once('"') else {
                continue;
            };
            let target = file.parent().unwrap().join(included);
            let target = target.canonicalize().unwrap_or(target);
            let code = ["tree", "core"]
                .iter()
                .any(|dir| target.starts_with(src.join(dir)));
            if code && included.ends_with(".rs") && *file != digest {
                let relative = file.strip_prefix(&src).unwrap();
                found.push(format!("{}:{}", relative.display(), n + 1));
            }
        }
    }
    assert!(
        found.is_empty(),
        "a code digest of its own: {}",
        found.join(", ")
    );
}
