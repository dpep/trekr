//! The command line's side of a position: the `FILE:LINE:COL` argument, and
//! a variable's answer. What is under the cursor is [`crate::query::position`].

use std::num::NonZeroU32;

/// A `FILE:LINE:COL` argument. Lines and columns count from 1; a `FILE:LINE`
/// has no column, and the line chooses.
pub(crate) struct Spec {
    pub(crate) path: String,
    pub(crate) line: NonZeroU32,
    pub(crate) col: Option<NonZeroU32>,
}

impl Spec {
    /// `None` when the input is not position-shaped; an `Err` saying why when
    /// it is, but names no position: a 0, or a number a line cannot be
    /// (`-1`, more than `u32` holds), which is a position typed wrong and
    /// not a path ending in digits.
    ///
    /// Windows drive letters are not a concern here, but a path *can* contain a
    /// colon, so the split is from the right and only the last two fields.
    pub(crate) fn parse(spec: &str) -> Option<Result<Spec, String>> {
        let (rest, last) = spec.rsplit_once(':')?;
        if !numeric(last) {
            return None;
        }
        // `FILE:LINE:COL`, when the field before the column is also a number.
        // An empty path there is malformed, not a two-field spec: `:1:2` must
        // stay a refusal rather than becoming the file `:1`.
        let (path, line, col) = match rest.rsplit_once(':') {
            Some((path, line)) if numeric(line) => {
                if path.is_empty() {
                    return None;
                }
                (path, line, Some(last))
            }
            // `FILE:LINE`, which is what a hand typing it produces.
            _ if rest.is_empty() => return None,
            _ => (rest, last, None),
        };
        let range = || {
            format!(
                "`{spec}`: lines and columns are numbers from 1 to {}",
                u32::MAX
            )
        };
        let Ok(line) = line.parse::<u32>() else {
            return Some(Err(range()));
        };
        let col = match col.map(str::parse::<u32>) {
            Some(Err(_)) => return Some(Err(range())),
            Some(Ok(col)) => Some(col),
            None => None,
        };
        let zero = || format!("`{spec}`: lines and columns count from 1, so 0 names no position");
        let Some(line) = NonZeroU32::new(line) else {
            return Some(Err(zero()));
        };
        let col = match col.map(NonZeroU32::new) {
            Some(None) => return Some(Err(zero())),
            Some(col) => col,
            None => None,
        };
        Some(Ok(Spec {
            path: path.to_string(),
            line,
            col,
        }))
    }
}

/// A field written as a whole number, signed or not, whether or not a
/// position can hold it.
fn numeric(field: &str) -> bool {
    let digits = field.strip_prefix(['+', '-']).unwrap_or(field);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// A variable's answer, from the file alone, the way the LSP answers one
/// (DEC-064): a local or parameter by the writes its read can see, an
/// instance or class variable by the writes to it in this file.
pub(crate) fn variable_answer(
    source: &[u8],
    found: &crate::extract::vars::Vars,
    under: &crate::extract::vars::Occurrence,
    path: &str,
) -> serde_json::Value {
    use crate::extract::vars::{self, Binding, Sigil};
    let writes: Vec<&vars::Occurrence> = match under.sigil {
        Sigil::Local => found.local_definitions(under),
        Sigil::Instance | Sigil::Class => found
            .same(under)
            .into_iter()
            .filter(|o| o.is_write())
            .collect(),
    };
    let variable = match under.sigil {
        Sigil::Local
            if !writes.is_empty()
                && writes
                    .iter()
                    .all(|w| matches!(w.write, Some(Binding::Param | Binding::BlockParam))) =>
        {
            "parameter"
        }
        Sigil::Local => "local",
        Sigil::Instance => "ivar",
        Sigil::Class => "cvar",
    };
    let lines = crate::extract::LineIndex::new(source);
    let sites: Vec<serde_json::Value> = writes
        .iter()
        .map(|w| {
            let at = lines.pos(w.span.start);
            serde_json::json!({
                "path": path, "line": at.line, "col": at.col,
                "kind": w.write.map_or("assigned", Binding::describe),
            })
        })
        .collect();
    let mut answer = serde_json::json!({
        "under": "variable",
        "variable": variable,
        "name": under.name,
        "status": if sites.is_empty() { "residue" } else { "resolved" },
        "confidence": if sites.is_empty() { 0.0 } else { 1.0 },
        "resolved_via": "flow",
        "definition": sites,
    });
    let reason = match (under.sigil, writes.is_empty()) {
        (Sigil::Local, true) => Some("no write to this local reaches here"),
        (Sigil::Local, false) => None,
        // Until `set_across_the_class` reads the others: say where we looked.
        (_, true) => Some("not set in this file; its class's other files were not searched"),
        (_, false) => Some("writes in this file; its class's other files were not searched"),
    };
    if let (Some(reason), Some(object)) = (reason, answer.as_object_mut()) {
        object.insert("reason".into(), reason.into());
    }
    answer
}

/// A member's answer, once its class's other files are read: `writes` in
/// place of the ones in the file at hand.
pub(super) fn set_across_the_class(answer: &mut serde_json::Value, writes: &[super::Mention]) {
    let found = !writes.is_empty();
    answer["definition"] = writes
        .iter()
        .map(|w| {
            serde_json::json!({
                "path": w.path, "line": w.line, "col": w.col,
                "kind": w.set.map_or("assigned", crate::extract::vars::Binding::describe),
            })
        })
        .collect();
    answer["status"] = if found { "resolved" } else { "residue" }.into();
    answer["confidence"] = if found { 1.0 } else { 0.0 }.into();
    if let Some(object) = answer.as_object_mut() {
        object.remove("reason");
    }
    if !found {
        answer["reason"] =
            "no assignment found in the files that open its class or an ancestor".into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_position_even_when_the_path_has_a_colon() {
        let parsed = |s: &str| {
            Spec::parse(s)
                .and_then(Result::ok)
                .map(|spec| (spec.path, spec.line.get(), spec.col.map(NonZeroU32::get)))
        };
        let path = |p: &str| p.to_string();
        // (written, parsed)
        let cases = [
            ("a:b/c.rb:12:5", Some((path("a:b/c.rb"), 12, Some(5)))),
            // `FILE:LINE` is what a hand types; the line chooses.
            (
                "app/models/user.rb:42",
                Some((path("app/models/user.rb"), 42, None)),
            ),
            (
                "/tmp/a:b/user.rb:42",
                Some((path("/tmp/a:b/user.rb"), 42, None)),
            ),
            ("no-position.rb", None),
            ("app.rb", None),
            (":1:2", None),
            (":42", None),
        ];
        for (written, want) in cases {
            assert_eq!(parsed(written), want, "{written}");
        }

        // Zero is a position shape, so it is refused as one rather than
        // dispatched elsewhere.
        let zero = |s: &str| matches!(Spec::parse(s), Some(Err(_)));
        assert!(zero("a.rb:0:0") && zero("a.rb:0") && zero("a.rb:3:0"));
        assert!(!zero("a.rb:3") && !zero("a.rb:3:1"));
    }

    #[test]
    fn a_number_no_position_can_hold_is_refused_not_read_as_a_path() {
        for written in [
            "a.rb:99999999999:1",
            "a.rb:-1:2",
            "a.rb:3:-2",
            "a.rb:99999999999",
            "a.rb:-1",
        ] {
            assert!(matches!(Spec::parse(written), Some(Err(_))), "{written}");
        }
    }
}
