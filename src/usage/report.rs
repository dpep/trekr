//! `--usage`'s summary: the stored rows folded into one line per feature,
//! the CLI's commands and the LSP's operations in one view (DEC-063).

use super::{Outcome, Row};

/// LSP events that are the session's life rather than something asked of it.
const LIFECYCLE: [&str; 6] = [
    "session",
    "resume",
    "reload",
    "reload-failed",
    "retire",
    "index",
];

/// LSP operations a person asks for by a gesture of their own. The rest the
/// editor sends by itself, as the cursor or mouse moves, a file opens or a
/// key is typed (VS Code's completion and signature help included), so
/// their counts are not choices to compare with these.
const ASKED: [&str; 9] = [
    "definition",
    "declaration",
    "implementation",
    "typeDefinition",
    "references",
    "workspace/symbol",
    "prepareCallHierarchy",
    "callHierarchy/incomingCalls",
    "callHierarchy/outgoingCalls",
];

/// Fold daily rows into one line per feature, most used first.
pub(crate) fn summary(rows: &[Row], days: Option<u32>) -> String {
    use std::collections::BTreeMap;
    use std::fmt::Write;

    #[derive(Default)]
    struct Feature {
        /// Calls that reached the feature; `rejected` ones never did.
        uses: i64,
        rejected: i64,
        outcomes: BTreeMap<String, i64>,
        /// Warm latency buckets; an LSP session's first request is kept apart
        /// because it measures the disk and a tree build, not the engine.
        latency: BTreeMap<String, i64>,
        cold: BTreeMap<String, i64>,
        callers: BTreeMap<String, i64>,
    }
    let mut features: BTreeMap<(String, String), Feature> = BTreeMap::new();
    let mut flags: BTreeMap<String, i64> = BTreeMap::new();
    let mut kinds: BTreeMap<String, i64> = BTreeMap::new();
    let mut sizes: BTreeMap<String, i64> = BTreeMap::new();
    let mut versions: BTreeMap<String, i64> = BTreeMap::new();
    // Per surface: why calls were turned away, and who sent them.
    let mut rejections: BTreeMap<(String, String), i64> = BTreeMap::new();
    let mut rejecters: BTreeMap<(String, String), i64> = BTreeMap::new();
    for row in rows {
        let f = features
            .entry((row.surface.clone(), row.feature.clone()))
            .or_default();
        if row.rejected {
            f.rejected += row.count;
            *rejections
                .entry((row.surface.clone(), row.outcome.clone()))
                .or_default() += row.count;
            *rejecters
                .entry((row.surface.clone(), row.origin.clone()))
                .or_default() += row.count;
            continue;
        }
        f.uses += row.count;
        let version = match row.version.as_str() {
            "" => "unrecorded",
            v => v,
        };
        *versions.entry(version.to_string()).or_default() += row.count;
        *f.outcomes.entry(row.outcome.clone()).or_default() += row.count;
        *f.callers.entry(row.origin.clone()).or_default() += row.count;
        if !row.latency.is_empty() {
            let into = if row.cold {
                &mut f.cold
            } else {
                &mut f.latency
            };
            *into.entry(row.latency.clone()).or_default() += row.count;
        }
        for flag in row.flags.split(',').filter(|f| !f.is_empty()) {
            let key = format!("{} {flag}", row.feature);
            *flags.entry(key).or_default() += row.count;
        }
        // What answered: an empty answer had nothing to.
        let outcome = Outcome::parse(&row.outcome);
        if !row.kind.is_empty() && matches!(outcome, Some(Outcome::Hit | Outcome::Uncertain)) {
            let key = format!("{} {}", row.feature, row.kind);
            *kinds.entry(key).or_default() += row.count;
        }
        if !row.files.is_empty() {
            *sizes.entry(row.files.clone()).or_default() += row.count;
        }
    }

    let first = rows
        .iter()
        .map(|r| r.day.as_str())
        .min()
        .unwrap_or_default();
    let last = rows
        .iter()
        .map(|r| r.day.as_str())
        .max()
        .unwrap_or_default();
    let window = match days {
        Some(n) => format!("last {n} day{}", if n == 1 { "" } else { "s" }),
        None => format!("up to {} days kept", super::RETENTION_DAYS),
    };
    let mut text = format!("trekr usage, {window}: {first} — {last}\n");

    let count = |f: &Feature, outcome: &str| f.outcomes.get(outcome).copied().unwrap_or(0);
    let mut tabled = false;
    for (surface, title) in [("cli", "command line"), ("lsp", "editor (--lsp)")] {
        let mut shown: Vec<(&String, &Feature)> = features
            .iter()
            .filter(|((s, name), _)| {
                s == surface && !(s == "lsp" && LIFECYCLE.contains(&name.as_str()))
            })
            .map(|((_, name), f)| (name, f))
            .collect();
        // An editor that only opened and closed still has sessions to report;
        // skipping it printed a bare heading, a summary of nothing.
        let lifecycle = surface == "lsp"
            && features
                .keys()
                .any(|(s, name)| s == "lsp" && LIFECYCLE.contains(&name.as_str()));
        if shown.is_empty() && !lifecycle {
            continue;
        }
        // The editor's own requests after the ones a person asked for.
        let unasked = |name: &str| surface == "lsp" && !ASKED.contains(&name);
        shown.sort_by(|a, b| {
            (unasked(a.0), b.1.uses, b.1.rejected)
                .cmp(&(unasked(b.0), a.1.uses, a.1.rejected))
                .then_with(|| a.0.cmp(b.0))
        });
        tabled = true;
        let _ = writeln!(
            text,
            "\n{:<22}{:>6}{:>6}{:>8}{:>7}{:>7}{:>9}  {:<8}{:<8}callers",
            title, "uses", "hit", "unsure", "empty", "error", "rejected", "median", "p90"
        );
        let mut group = None;
        for (name, f) in &shown {
            if surface == "lsp" && group != Some(unasked(name)) {
                group = Some(unasked(name));
                let _ = writeln!(
                    text,
                    "{}",
                    match unasked(name) {
                        false => "  asked for:",
                        true => "  sent by the editor on its own:",
                    }
                );
            }
            let hit = count(f, "hit");
            let unsure = count(f, "uncertain");
            let empty = count(f, "empty");
            let _ = writeln!(
                text,
                "{:<22}{:>6}{:>6}{:>8}{:>7}{:>7}{:>9}  {:<8}{:<8}{}",
                name,
                f.uses,
                hit,
                unsure,
                empty,
                f.uses - hit - unsure - empty,
                f.rejected,
                bucket_at(&f.latency, 0.5),
                bucket_at(&f.latency, 0.9),
                ranked(&f.callers),
            );
        }
        // What the error column holds, so "error" is never a dead end.
        let mut failures: BTreeMap<&str, i64> = BTreeMap::new();
        for (_, f) in &shown {
            for (outcome, n) in &f.outcomes {
                if !matches!(
                    Outcome::parse(outcome),
                    Some(Outcome::Hit | Outcome::Uncertain | Outcome::Empty)
                ) {
                    *failures.entry(outcome.as_str()).or_default() += n;
                }
            }
        }
        if !failures.is_empty() {
            let mut failures: Vec<(String, i64)> = failures
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect();
            failures.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let list: Vec<String> = failures.iter().map(|(k, v)| format!("{k} {v}")).collect();
            let _ = writeln!(text, "  errors: {}", list.join(" · "));
        }
        let of_surface = |counts: &BTreeMap<(String, String), i64>| -> BTreeMap<String, i64> {
            counts
                .iter()
                .filter(|((s, _), _)| s == surface)
                .map(|((_, k), n)| (k.clone(), *n))
                .collect()
        };
        let rejected = of_surface(&rejections);
        if !rejected.is_empty() {
            let _ = writeln!(
                text,
                "  rejected, a wrong command or a path in no checkout: {}; from {}",
                ranked(&rejected),
                ranked(&of_surface(&rejecters)),
            );
        }
        if surface == "lsp" {
            let mut cold: BTreeMap<String, i64> = BTreeMap::new();
            for (_, f) in &shown {
                for (bucket, n) in &f.cold {
                    *cold.entry(bucket.clone()).or_default() += n;
                }
            }
            let n: i64 = cold.values().sum();
            if n > 0 {
                let _ = writeln!(
                    text,
                    "  a session's first request: median {} (n={n}), kept out of the columns above",
                    bucket_at(&cold, 0.5)
                );
            }
            let life = |name: &str| {
                features
                    .get(&("lsp".to_string(), name.to_string()))
                    .map(|f| (f.uses, f.uses - count(f, "hit")))
                    .unwrap_or((0, 0))
            };
            let (sessions, _) = life("session");
            let (resumed, _) = life("resume");
            let (reloads, _) = life("reload");
            let (reload_failed, _) = life("reload-failed");
            let (retired, _) = life("retire");
            let (indexes, index_failed) = life("index");
            let _ = writeln!(
                text,
                "  sessions {sessions} · resumed after a hot reload {resumed} · reloads {reloads} \
                 (failed {reload_failed}) · retired {retired} · background indexes {indexes} \
                 (failed {index_failed})"
            );
        }
    }

    if !flags.is_empty() {
        let mut flags: Vec<(String, i64)> = flags.into_iter().collect();
        flags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let list: Vec<String> = flags.iter().map(|(k, v)| format!("{k} {v}")).collect();
        let _ = writeln!(text, "\nflags and variants: {}", list.join(" · "));
    }
    if !kinds.is_empty() {
        let _ = writeln!(text, "answered via: {}", ranked(&kinds));
    }
    if !sizes.is_empty() {
        let list: Vec<String> = super::FILES_BUCKETS
            .iter()
            .filter_map(|b| sizes.get(*b).map(|n| format!("{b} {n}")))
            .collect();
        let _ = writeln!(text, "checkout files: {}", list.join(" · "));
    }
    if !versions.is_empty() {
        let _ = writeln!(text, "trekr versions: {}", ranked(&versions));
    }
    if tabled {
        text.push_str(LEGEND);
    }
    text
}

/// What the table's columns and the lines under it count.
const LEGEND: &str = "
uses: calls that reached the command or request, each a hit (answered),
  unsure (answered short of certain), empty (no answer) or an error
rejected: turned away before any work, and not among the uses
median, p90: time taken · callers: who called
answered via: the resolver behind each answer · trekr versions: each use's trekr
";

/// The latency bucket holding the `q` quantile of these counts.
fn bucket_at(counts: &std::collections::BTreeMap<String, i64>, q: f64) -> &'static str {
    let total: i64 = counts.values().sum();
    if total == 0 {
        return "—";
    }
    let wanted = (total as f64 * q).ceil().max(1.0) as i64;
    let mut seen = 0;
    for bucket in super::BUCKETS {
        seen += counts.get(bucket).copied().unwrap_or(0);
        if seen >= wanted {
            return bucket;
        }
    }
    "—"
}

/// `claude-code 205 · human 7`, most first.
fn ranked(counts: &std::collections::BTreeMap<String, i64>) -> String {
    let mut sorted: Vec<(&String, &i64)> = counts.iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    sorted
        .iter()
        .map(|(k, v)| format!("{k} {v}"))
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the editor sends by itself is listed apart from what a person
    /// asked for: 107 highlights are not 107 choices to compare with 6
    /// Find References.
    #[test]
    fn the_editors_own_requests_are_listed_apart_from_the_asked() {
        let row = |feature: &str, count| Row {
            day: "2026-01-01".into(),
            surface: "lsp".into(),
            feature: feature.into(),
            flags: String::new(),
            origin: "vscode".into(),
            outcome: "hit".into(),
            rejected: false,
            latency: String::new(),
            cold: false,
            version: String::new(),
            kind: String::new(),
            files: String::new(),
            count,
        };
        let text = summary(
            &[
                row("documentHighlight", 107),
                row("references", 6),
                row("hover", 9),
                row("definition", 2),
            ],
            None,
        );
        let names: Vec<&str> = text
            .lines()
            .skip_while(|line| !line.starts_with("editor"))
            .skip(1)
            .map(|line| line.split_whitespace().next().unwrap_or_default())
            .take(7)
            .collect();
        assert_eq!(
            names,
            [
                "asked",
                "references",
                "definition",
                "sent",
                "documentHighlight",
                "hover",
                "sessions"
            ],
            "{text}"
        );
    }

    #[test]
    fn an_editor_that_only_opened_still_has_sessions_to_report() {
        let row = |feature: &str| Row {
            day: "2026-01-01".into(),
            surface: "lsp".into(),
            feature: feature.into(),
            flags: String::new(),
            origin: "vscode".into(),
            outcome: "hit".into(),
            rejected: false,
            latency: String::new(),
            cold: false,
            version: String::new(),
            kind: String::new(),
            files: String::new(),
            count: 2,
        };
        let text = summary(&[row("session")], None);
        assert!(text.contains("editor (--lsp)"), "{text}");
        assert!(text.contains("sessions 2"), "{text}");
    }

    /// A call turned away before any work is no use of the feature: its own
    /// column, out of `uses`, the latency and the flags.
    #[test]
    fn a_rejected_call_is_counted_apart_from_the_uses() {
        let row = |outcome: &str, flags: &str, count| Row {
            day: "2026-01-01".into(),
            surface: "cli".into(),
            feature: "def".into(),
            flags: flags.into(),
            origin: "claude-code".into(),
            outcome: outcome.into(),
            rejected: Outcome::parse(outcome).is_some_and(|o| o.rejected()),
            latency: "<10ms".into(),
            cold: false,
            version: String::new(),
            kind: String::new(),
            files: String::new(),
            count,
        };
        let text = summary(
            &[
                row("hit", "", 2),
                row("error:internal", "", 1),
                row("error:not_a_repo", "json", 5),
            ],
            None,
        );
        let line = format!(
            "{:<22}{:>6}{:>6}{:>8}{:>7}{:>7}{:>9}",
            "def", 3, 2, 0, 0, 1, 5
        );
        assert!(text.contains(&line), "{text}");
        assert!(text.contains("errors: error:internal 1\n"), "{text}");
        assert!(
            text.contains("rejected, a wrong command or a path in no checkout: error:not_a_repo 5; from claude-code 5"),
            "{text}"
        );
        assert!(!text.contains("def json"), "{text}");
        assert!(text.contains("trekr versions: unrecorded 3\n"), "{text}");
        // Every column is said under the table.
        assert!(text.ends_with(LEGEND), "{text}");
        for column in [
            "uses:",
            "hit (",
            "unsure (",
            "empty (",
            "error",
            "rejected:",
            "median",
            "p90",
            "callers:",
        ] {
            assert!(LEGEND.contains(column), "{column}");
        }
    }

    /// A row an older trekr counted with `--jobs`, a flag since removed
    /// (DEC-951), is still summarized with its flag.
    #[test]
    fn a_removed_flag_in_an_old_row_is_still_read() {
        let row = Row {
            day: "2026-01-01".into(),
            surface: "cli".into(),
            feature: "index".into(),
            flags: "jobs,no-gems".into(),
            origin: "terminal".into(),
            outcome: "hit".into(),
            rejected: false,
            latency: "<10ms".into(),
            cold: false,
            version: "0.12.1".into(),
            kind: String::new(),
            files: String::new(),
            count: 2,
        };
        let text = summary(&[row], None);
        assert!(text.contains("index jobs 2"), "{text}");
        assert!(text.contains("index no-gems 2"), "{text}");
    }

    #[test]
    fn the_summary_says_which_resolver_answered() {
        let row = |kind: &str, outcome: &str, count| Row {
            day: "2026-01-01".into(),
            surface: "cli".into(),
            feature: "def".into(),
            flags: String::new(),
            origin: "claude-code".into(),
            outcome: outcome.into(),
            rejected: false,
            latency: "<10ms".into(),
            cold: false,
            version: String::new(),
            kind: kind.into(),
            files: String::new(),
            count,
        };
        let rows = [
            row("route", "hit", 2),
            row("chain", "hit", 1),
            row("chain", "uncertain", 2),
            row("", "hit", 4),
            // An empty answer had nothing to answer it.
            row("route", "empty", 9),
        ];
        let text = summary(&rows, None);
        assert!(
            text.contains("answered via: def chain 3 · def route 2\n"),
            "{text}"
        );
    }

    #[test]
    fn the_summary_counts_each_version_and_the_rows_from_before_them() {
        let row = |version: &str, count| Row {
            day: "2026-01-01".into(),
            surface: "cli".into(),
            feature: "refs".into(),
            flags: String::new(),
            origin: "human".into(),
            outcome: "hit".into(),
            rejected: false,
            latency: String::new(),
            cold: false,
            version: version.into(),
            kind: String::new(),
            files: String::new(),
            count,
        };
        let text = summary(&[row("", 5), row("1.0.0", 2)], None);
        assert!(
            text.contains("trekr versions: unrecorded 5 · 1.0.0 2"),
            "{text}"
        );
    }
}
