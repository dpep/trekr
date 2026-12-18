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

/// Gold sites in no checkout are refused as `not_a_repo` unless `CONTEXT`
/// pins one, and the score would count every refusal as residue: the
/// scorer refuses to start instead.
#[test]
fn gold_refuses_sites_in_no_checkout_without_a_pinned_context() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("trekr-gold-guard-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let site = dir.join("gem.rb");
    std::fs::write(&site, "x\n").unwrap();
    let gold = dir.join("gold.ndjson");
    let line = serde_json::json!({
        "file": site, "line": 1, "col": 1, "method": "x", "owner": "X",
        "def_file": site, "def_line": 1, "scope": "gem",
    });
    std::fs::write(&gold, format!("{line}\n")).unwrap();
    let run = |context: Option<&str>| {
        let mut command = std::process::Command::new("python3");
        command
            .arg(root.join("script/gold.py"))
            .arg(&gold)
            .env("TREKR_BIN", dir.join("no-such-trekr"))
            .env_remove("CONTEXT");
        if let Some(context) = context {
            command.env("CONTEXT", context);
        }
        let out = command.output().expect("python3 runs");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ok, said) = run(None);
    assert!(!ok && said.contains("set CONTEXT"), "{said}");
    let (ok, said) = run(Some("/anywhere"));
    assert!(
        !ok && said.contains("build first"),
        "past the guard: {said}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// trekr's own failure is no answer: scored as residue, a store the run
/// could not open read as 3,151 residues. The first sites all failing stops
/// the run and names the failure.
#[cfg(unix)]
#[test]
fn gold_stops_when_trekr_fails_on_every_site_rather_than_scoring_residue() {
    use std::os::unix::fs::PermissionsExt;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("trekr-gold-errors-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let failing = dir.join("trekr");
    std::fs::write(
        &failing,
        "#!/bin/sh\necho '{\"code\": 74, \"error\": \"no store here\", \"kind\": \"database\"}'\nexit 74\n",
    )
    .unwrap();
    std::fs::set_permissions(&failing, std::fs::Permissions::from_mode(0o755)).unwrap();
    let site = dir.join("app.rb");
    std::fs::write(&site, "x\n").unwrap();
    let line = serde_json::json!({
        "file": site, "line": 1, "col": 1, "method": "x", "owner": "X",
        "def_file": site, "def_line": 1, "scope": "app",
    });
    let gold = dir.join("gold.ndjson");
    std::fs::write(&gold, format!("{line}\n{line}\n")).unwrap();
    let out = std::process::Command::new("python3")
        .arg(root.join("script/gold.py"))
        .arg(&gold)
        .env("TREKR_BIN", &failing)
        .env("CONTEXT", &dir)
        .output()
        .expect("python3 runs");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("the first 2 sites all failed (error:database): no store here"),
        "{said}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
