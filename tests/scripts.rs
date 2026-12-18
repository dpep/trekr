//! A measurement script runs trekr thousands of times, and every run it lets
//! count lands in the one usage file that says what trekr is used for.

#![allow(
    clippy::disallowed_methods,
    reason = "a test reads its own fixtures and scratch files"
)]

use std::path::Path;

#[test]
fn a_script_that_runs_trekr_keeps_out_of_the_usage_counts() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("script");
    let mut counting = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "py") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let runs_trekr = source.contains("TREKR_BIN") || source.contains("target/release/trekr");
        if runs_trekr && !source.contains(r#""TREKR_USAGE""#) {
            counting.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    counting.sort();
    assert!(
        counting.is_empty(),
        "these scripts count their runs as uses; set TREKR_USAGE=off: {counting:?}"
    );
}
