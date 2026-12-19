//! How trekr asks Prism to parse, and a location as the byte offsets trekr
//! slices and counts lines with.

use ruby_prism::{Options, ParseOptions, ParseResult, Version};
use std::sync::LazyLock;

/// Ruby 4.0's syntax, whatever the newest Prism knows. Facts are a function
/// of a blob's bytes alone, so the syntax cannot follow the checkout's Ruby;
/// a newer one changes what valid older code parses to.
static OPTIONS: LazyLock<Shared> =
    LazyLock::new(|| Shared(Options::default().version(Version::CRuby4_0).build()));

struct Shared(ParseOptions);

// SAFETY: `pm_parser_new` only reads the options, copying what it keeps into
// the parser (`pm_parser_init`, prism.c), and nothing writes them after
// `build`, so concurrent parses share them as plain immutable data.
unsafe impl Sync for Shared {}
// SAFETY: as above; the options are never freed, and owned by no thread.
unsafe impl Send for Shared {}

/// `ruby_prism::parse`, at trekr's syntax version.
#[allow(
    clippy::disallowed_methods,
    reason = "the one caller, with the syntax version fixed"
)]
pub(crate) fn parse(source: &[u8]) -> ParseResult<'_> {
    ruby_prism::parse_with_options(source, &OPTIONS.0)
}

/// Prism keeps a location as `u32`; trekr indexes `&[u8]` with `usize`.
pub(crate) trait Offsets {
    fn start_offset(&self) -> usize;
    fn end_offset(&self) -> usize;
}

impl Offsets for ruby_prism::Location<'_> {
    fn start_offset(&self) -> usize {
        self.start() as usize
    }

    fn end_offset(&self) -> usize {
        self.end() as usize
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    /// Rejected by Ruby 4.1 (bug 21168), valid in 4.0; parsed from several
    /// threads at once, as the index does.
    #[test]
    fn parses_ruby_4_0_from_any_thread() {
        let src = b"def lookup(table)\n  table[fetch_key :id do 1 end]\nend\n";
        std::thread::scope(|scope| {
            let parses: Vec<_> = (0..8)
                .map(|_| crate::stack::spawn_scoped(scope, || parse(src).errors().count()))
                .collect();
            for errors in parses {
                assert_eq!(errors.join().unwrap(), 0);
            }
        });
    }
}
