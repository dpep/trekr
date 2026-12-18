//! LSP's coordinates and ours.
//!
//! LSP counts lines from zero and characters in UTF-16 code units; this engine
//! counts lines from one and columns in bytes, because that is what `file:line:col`
//! means everywhere else. The conversion needs the line's text, so it lives
//! here rather than being guessed at each call site.

use crate::core::Pos;
use lsp_types::{Position, Range};
use std::path::PathBuf;

/// `file:///a/b.rb` → `/a/b.rb`. Percent-decoding only; no other scheme is
/// answerable, and neither is a malformed escape, so either is `None` rather
/// than a wrong path. The decoded bytes are the path's, UTF-8 or not.
pub(crate) fn uri_to_path(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let rest = uri.strip_prefix("file://")?;
    // A `file://host/path` form is not something a local editor sends.
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    Some(PathBuf::from(std::ffi::OsString::from_vec(percent_decode(
        rest,
    )?)))
}

pub(crate) fn path_to_uri(path: &std::path::Path) -> String {
    let mut out = String::from("file://");
    for byte in path.to_string_lossy().bytes() {
        match byte {
            b'/' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            b if b.is_ascii_alphanumeric() => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Byte by byte: a `%` must be followed by two hex digits, or the text is
/// no URI.
fn percent_decode(text: &str) -> Option<Vec<u8>> {
    let hex = |byte: u8| (byte as char).to_digit(16);
    let mut bytes = text.bytes();
    let mut out = Vec::with_capacity(text.len());
    while let Some(byte) = bytes.next() {
        out.push(match byte {
            b'%' => (hex(bytes.next()?)? * 16 + hex(bytes.next()?)?) as u8,
            byte => byte,
        });
    }
    Some(out)
}

/// An LSP position in a document → our 1-based line and byte column.
pub(crate) fn to_pos(text: &str, position: Position) -> Pos {
    let line = text.lines().nth(position.line as usize).unwrap_or("");
    // `character` counts UTF-16 code units; walk them until the budget is
    // spent, which is exact for ASCII and correct for everything else.
    let mut utf16 = 0u32;
    let mut byte = 0usize;
    for ch in line.chars() {
        if utf16 >= position.character {
            break;
        }
        utf16 += ch.len_utf16() as u32;
        byte += ch.len_utf8();
    }
    Pos {
        line: position.line + 1,
        col: byte as u32 + 1,
    }
}

/// Our 1-based line and byte column → an LSP position. `text` is the file the
/// position is in, when we have it; without it the column is assumed ASCII,
/// which is right for the overwhelming majority of Ruby and never crashes.
pub(crate) fn to_position(text: Option<&str>, line: u32, col: u32) -> Position {
    let character = match text.and_then(|t| t.lines().nth(line.saturating_sub(1) as usize)) {
        Some(source) => {
            let byte = col.saturating_sub(1) as usize;
            source
                .char_indices()
                .take_while(|(index, _)| *index < byte)
                .map(|(_, ch)| ch.len_utf16() as u32)
                .sum()
        }
        None => col.saturating_sub(1),
    };
    Position {
        line: line.saturating_sub(1),
        character,
    }
}

/// The byte offset of an LSP position in `text`, clamped to the text: a
/// position past the end of a line is the end of that line, and past the last
/// line is the end of the text.
pub(crate) fn offset_of(text: &str, position: Position) -> usize {
    let mut start = 0;
    for _ in 0..position.line {
        match text[start..].find('\n') {
            Some(newline) => start += newline + 1,
            None => return text.len(),
        }
    }
    let line_end = text[start..].find('\n').map_or(text.len(), |n| start + n);
    let mut utf16 = 0u32;
    for (index, ch) in text[start..line_end].char_indices() {
        if utf16 >= position.character {
            return start + index;
        }
        utf16 += ch.len_utf16() as u32;
    }
    line_end
}

/// Apply one ranged edit, as an incremental `didChange` carries it.
pub(crate) fn apply_edit(text: &mut String, range: Range, replacement: &str) {
    let start = offset_of(text, range.start);
    let end = offset_of(text, range.end).max(start);
    text.replace_range(start..end, replacement);
}

/// A file's line starts, built once so that converting many positions in one
/// file costs a line each rather than a scan from the top each.
///
/// A file with thousands of references was converting each by walking
/// `lines()` from the start — quadratic, and the whole cost of a large
/// `references` answer.
pub(crate) struct LineIndex<'a> {
    text: &'a str,
    starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    pub(crate) fn new(text: &'a str) -> LineIndex<'a> {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        LineIndex { text, starts }
    }

    /// Our 1-based line and byte column → an LSP position.
    pub(crate) fn position(&self, line: u32, col: u32) -> Position {
        let Some(&start) = self.starts.get(line.saturating_sub(1) as usize) else {
            return to_position(None, line, col);
        };
        let end = self.text[start..]
            .find('\n')
            .map_or(self.text.len(), |n| start + n);
        let byte = (start + col.saturating_sub(1) as usize).min(end);
        // Snap back to a character boundary: a column inside a multibyte
        // character is the character it is inside.
        let byte = (start..=byte)
            .rev()
            .find(|&b| self.text.is_char_boundary(b))
            .unwrap_or(start);
        Position {
            line: line.saturating_sub(1),
            character: self.text[start..byte]
                .chars()
                .map(|ch| ch.len_utf16() as u32)
                .sum(),
        }
    }

    /// A byte offset into the text → an LSP position.
    pub(crate) fn at(&self, offset: usize) -> Position {
        let line = self.starts.partition_point(|&start| start <= offset) - 1;
        self.position(line as u32 + 1, (offset - self.starts[line]) as u32 + 1)
    }

    /// Bytes `range` of the text → an LSP range.
    pub(crate) fn range(&self, range: std::ops::Range<usize>) -> Range {
        Range {
            start: self.at(range.start),
            end: self.at(range.end),
        }
    }

    /// `len` bytes of a name at our 1-based line and byte column.
    pub(crate) fn span(&self, line: u32, col: u32, len: usize) -> Range {
        Range {
            start: self.position(line, col),
            end: self.position(line, col + len as u32),
        }
    }
}

/// The range a name occupies: `len` bytes from our 1-based line and byte
/// column. Both ends are converted, so a name after a multibyte character is
/// highlighted where it is rather than shifted.
pub(crate) fn span(text: Option<&str>, line: u32, col: u32, len: usize) -> Range {
    Range {
        start: to_position(text, line, col),
        end: to_position(text, line, col + len as u32),
    }
}

/// The name written at our 1-based line and byte column: its column and
/// byte length. A site's name is not always the one asked about — an alias
/// lands on the method it names (`map` on `def collect`), a `delegate` on a
/// symbol (`:each`) or a splat (`*QUERYING_METHODS`) — so a range sized by
/// the question spans the wrong text. A symbol's colon is left out; a splat
/// is kept, since the name it hides is not written. `None` when no name
/// starts there (an operator method), so the caller keeps its own width.
pub(crate) fn written_at(text: &str, line: u32, col: u32) -> Option<(u32, usize)> {
    let source = text.lines().nth(line.checked_sub(1)? as usize)?;
    let rest = source.get(col.checked_sub(1)? as usize..)?;
    let (skip, keep) = match rest.as_bytes().first()? {
        b':' => (1, 0),
        b'*' | b'&' => (0, 1),
        _ => (0, 0),
    };
    let name = &rest[skip + keep..];
    let ident = name
        .find(|c: char| !crate::core::text::is_ident(c))
        .unwrap_or(name.len());
    if ident == 0 {
        return None;
    }
    // `empty?`, `save!`, `name=` — but not the start of `!=`, `==`, `=~`, `=>`.
    let after = &name.as_bytes()[ident..];
    let suffix = match after {
        [b'?' | b'!', b'=', ..] | [b'=', b'=' | b'~' | b'>', ..] => 0,
        [b'?' | b'!' | b'=', ..] => 1,
        _ => 0,
    };
    Some((col + skip as u32, keep + ident + suffix))
}

/// Whole lines `first..=last` — a definition's extent, from its first line to
/// the end of its last, which is what an outline or a call-hierarchy item
/// spans.
pub(crate) fn block(text: Option<&str>, first: u32, last: u32) -> Range {
    let last = last.max(first);
    let end = match text.and_then(|t| t.lines().nth(last.saturating_sub(1) as usize)) {
        Some(source) => source.chars().map(|ch| ch.len_utf16() as u32).sum(),
        None => 0,
    };
    Range {
        start: Position {
            line: first.saturating_sub(1),
            character: 0,
        },
        end: Position {
            line: last.saturating_sub(1),
            character: end,
        },
    }
}

/// A zero-width range at a position — what a "go here" answer needs.
pub(crate) fn point(text: Option<&str>, line: u32, col: u32) -> Range {
    let position = to_position(text, line, col);
    Range {
        start: position,
        end: position,
    }
}

/// Where 1-based `line` of `disk` is in `buffer`, an unsaved edit of it:
/// past the lines both start and end with, it moved by what the edit added;
/// inside the edit, to the nearest line that reads the same, else to the
/// nearest the edit wrote that starts as it does up to one of `names`
/// (`  def save` in `  def save(force)`). Any other line the edit rewrote
/// stays where it was.
pub(crate) fn buffer_line(disk: &str, buffer: &str, line: u32, names: &[&str]) -> u32 {
    let (old, new): (Vec<&str>, Vec<&str>) = (disk.lines().collect(), buffer.lines().collect());
    let at = (line as usize).saturating_sub(1);
    let shortest = old.len().min(new.len());
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(shortest - head)
        .take_while(|(a, b)| a == b)
        .count();
    let moved = if at < head {
        at
    } else if at >= old.len().saturating_sub(tail) {
        at + new.len() - old.len()
    } else {
        let nearest = |found: &dyn Fn(usize, &str) -> bool| {
            let lines = new.iter().enumerate().filter(|(i, l)| found(*i, l));
            lines.min_by_key(|(i, _)| i.abs_diff(at)).map(|(i, _)| i)
        };
        let leads: Vec<&str> = old
            .get(at)
            .map(|line| {
                names
                    .iter()
                    .filter_map(|name| lead_to(line, name))
                    .collect()
            })
            .unwrap_or_default();
        let edited = head..new.len().saturating_sub(tail);
        let rewritten = |i: usize, line: &str| {
            edited.contains(&i)
                && leads.iter().any(|lead| {
                    let rest = line.strip_prefix(lead);
                    rest.is_some_and(|rest| !goes_on(rest))
                })
        };
        // A line inside the disk's edit can only be inside the buffer's.
        let same = |i: usize, line: &str| edited.contains(&i) && Some(&line) == old.get(at);
        nearest(&same).or_else(|| nearest(&rewritten)).unwrap_or(at)
    };
    moved as u32 + 1
}

/// `line` up to the end of the first place it writes `name` as a word.
fn lead_to<'l>(line: &'l str, name: &str) -> Option<&'l str> {
    if name.is_empty() {
        return None;
    }
    let ident = crate::core::text::is_ident;
    line.match_indices(name).find_map(|(at, _)| {
        let end = at + name.len();
        let before = line[..at].chars().next_back();
        (!before.is_some_and(ident) && !goes_on(&line[end..])).then(|| &line[..end])
    })
}

/// Does a name go on into `rest`: `save` into `save!`, `save?`, `save=`?
fn goes_on(rest: &str) -> bool {
    let mut chars = rest.chars();
    match chars.next() {
        Some('?' | '!') => true,
        Some('=') => !matches!(chars.next(), Some('=' | '~' | '>')),
        Some(c) => crate::core::text::is_ident(c),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_line_is_found_in_the_unsaved_buffer() {
        let disk = "a\nb\nc\nd\n";
        let at = |buffer: &str, line| buffer_line(disk, buffer, line, &[]);
        assert_eq!(at("x\ny\na\nb\nc\nd\n", 3), 5, "two lines added above");
        assert_eq!(at("a\nb\nc\nd\nx\n", 2), 2, "added below");
        assert_eq!(at("b\nc\nd\n", 4), 3, "one taken away above");
        assert_eq!(at(disk, 3), 3);
        // Inside the edit: the line that reads the same, nearest first.
        assert_eq!(at("a\nB\nx\nc\nD\n", 3), 4);
        assert_eq!(at("a\nB\nX\nD\n", 3), 3, "rewritten: left where it was");
        assert_eq!(at("", 2), 2);
    }

    #[test]
    fn a_rewritten_definition_is_found_by_what_leads_to_its_name() {
        let disk = "class W\n  def save\n  end\nend\n";
        let at = |buffer: &str, names: &[&str]| buffer_line(disk, buffer, 2, names);
        let edited = "class W\n  # a\n  # b\n  def save(force)\n  end\nend\n";
        assert_eq!(at(edited, &["save"]), 4, "lines added above it in one edit");
        assert_eq!(at(edited, &[]), 2, "no name to know it by");
        let renamed = "class W\n  # a\n  def saved\n  end\nend\n";
        assert_eq!(at(renamed, &["save"]), 2, "another name is not it");
        let called = "class W\n  # a\n  # b\n  save\n  def save!\n  end\nend\n";
        assert_eq!(at(called, &["save"]), 2, "a call of it is not it");
        // The same line before the edit is another class's.
        let disk = "class V\n  def save\n  end\nend\nclass W\n  def save\n  end\nend\n";
        let twin = disk.replace("class W\n  def save\n", "# a\nclass W\n  def save(force)\n");
        assert_eq!(buffer_line(disk, &twin, 6, &["save"]), 7);
    }

    #[test]
    fn a_landing_spans_the_name_written_there() {
        let text = "def collect\nalias map collect\ndelegate :each, to: :x\n\
                    delegate(*QUERYING, to: :all)\ndef empty?; end\ndef []; end\n";
        assert_eq!(written_at(text, 1, 5), Some((5, 7)), "collect, not map");
        assert_eq!(
            written_at(text, 3, 10),
            Some((11, 4)),
            "each, without its colon"
        );
        assert_eq!(written_at(text, 4, 10), Some((10, 9)), "the splat, whole");
        assert_eq!(
            written_at(text, 5, 5),
            Some((5, 6)),
            "a predicate keeps its ?"
        );
        assert_eq!(
            written_at(text, 6, 5),
            None,
            "an operator keeps the asked width"
        );
        assert_eq!(
            written_at("a==b\nc!=d\n", 1, 1),
            Some((1, 1)),
            "not a setter"
        );
        assert_eq!(written_at("a==b\nc!=d\n", 2, 1), Some((1, 1)), "not a bang");
    }

    #[test]
    fn round_trips_a_path_through_a_uri() {
        let path = PathBuf::from("/tmp/a b/c.rb");
        let uri = path_to_uri(&path);
        assert!(uri.starts_with("file:///tmp/a%20b/"), "{uri}");
        assert_eq!(uri_to_path(&uri), Some(path));
    }

    #[test]
    fn refuses_a_scheme_it_cannot_answer_for() {
        assert_eq!(uri_to_path("untitled:Untitled-1"), None);
    }

    #[test]
    fn a_malformed_escape_is_no_path_rather_than_a_panic() {
        // `%a` then a two-byte character: a slice of the text there would
        // split the character.
        assert_eq!(uri_to_path("file:///a/x%a\u{e9}.rb"), None);
        assert_eq!(uri_to_path("file:///a/x%zz.rb"), None);
        assert_eq!(uri_to_path("file:///a/x%2"), None);
        assert_eq!(
            uri_to_path("file:///a/caf%C3%A9.rb"),
            Some(PathBuf::from("/a/caf\u{e9}.rb"))
        );
        // A path's bytes need not be UTF-8, and are kept as they are.
        use std::os::unix::ffi::OsStrExt;
        let raw = uri_to_path("file:///a/%FF.rb").unwrap();
        assert_eq!(raw.as_os_str().as_bytes(), b"/a/\xFF.rb");
    }

    #[test]
    fn counts_characters_in_utf16_and_columns_in_bytes() {
        // `é` is one UTF-16 unit and two bytes, so the two coordinate systems
        // disagree from the second character onward.
        let text = "é = 1\n";
        let pos = to_pos(
            text,
            Position {
                line: 0,
                character: 2,
            },
        );
        assert_eq!((pos.line, pos.col), (1, 4));
        assert_eq!(
            to_position(Some(text), 1, 4),
            Position {
                line: 0,
                character: 2
            },
            "and back again"
        );
    }

    #[test]
    fn a_ranged_edit_lands_where_the_client_meant_it() {
        let mut text = "a = 1\né = 2\n".to_string();
        let at = |line, character| Position { line, character };
        // Replace the `2` after a two-byte, one-unit character.
        apply_edit(&mut text, Range::new(at(1, 4), at(1, 5)), "3");
        assert_eq!(text, "a = 1\né = 3\n");
        // Past the end clamps rather than panicking.
        apply_edit(&mut text, Range::new(at(9, 0), at(9, 9)), "# end\n");
        assert_eq!(text, "a = 1\né = 3\n# end\n");
        assert_eq!(offset_of("abc", at(0, 99)), 3);
    }

    #[test]
    fn a_missing_line_falls_back_to_bytes_rather_than_failing() {
        assert_eq!(
            to_position(None, 3, 5),
            Position {
                line: 2,
                character: 4
            }
        );
    }
}
