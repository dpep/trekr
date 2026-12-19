//! A Prism location as the byte offsets trekr slices and counts lines with.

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
