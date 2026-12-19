//! The frame every file beside the store is written in (DEC-060): a header
//! saying what the bytes are and which inputs they answer to, then sections
//! of interned strings and `u32` words.
//!
//! Section 0 holds string bytes and section 1 where each starts (`Strings`);
//! every other section is little-endian `u32` words, 8-byte aligned. A file
//! is checked whole on open, so a reader never acts on a torn, rotted or
//! foreign one, and never slices a string out of bounds.

use std::collections::HashMap;

/// Where each string starts in section 0, and one past the last.
pub(super) const OFFSETS: usize = 1;

/// No value: an absent target, an empty slot.
pub(super) const NONE: u32 = u32::MAX;

/// What a file was built from. Stored in the header, so a file that answers
/// to the wrong inputs is refused even under the right name.
pub(super) type Key = [u8; 20];

/// Which kind of file: its magic, its layout's format number, and how many
/// sections it has.
pub(super) struct Kind {
    pub(super) magic: &'static [u8; 8],
    pub(super) format: u32,
    pub(super) sections: usize,
}

/// Why a file was not used. Any of these means "build it again".
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Invalid {
    Magic,
    Format(u32),
    Key,
    /// Shorter or longer than its header says — a torn or truncated write.
    Length,
    Checksum,
    Layout,
}

pub(super) enum Bytes {
    Owned(Vec<u8>),
    /// A file's pages, shared with every process that maps it.
    Mapped(memmap2::Mmap),
}

impl std::ops::Deref for Bytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Bytes::Owned(v) => v,
            Bytes::Mapped(m) => m,
        }
    }
}

/// magic, format + pad, key (32), length, checksum, then the section table.
fn header(kind: &Kind) -> usize {
    8 + 8 + 32 + 8 + 8 + kind.sections * 16
}

pub(super) struct Frame {
    bytes: Bytes,
    /// (offset, length) of each section, in bytes.
    sections: Vec<(usize, usize)>,
}

/// A file's strings as they are written: each stored once, its id the order
/// it was first met in.
pub(super) struct Strings<'a> {
    bytes: Vec<u8>,
    offsets: Vec<u32>,
    ids: HashMap<&'a str, u32, Fx>,
}

impl Default for Strings<'_> {
    fn default() -> Self {
        Strings::new()
    }
}

impl<'a> Strings<'a> {
    pub(super) fn new() -> Strings<'a> {
        Strings {
            bytes: Vec::new(),
            offsets: vec![0],
            ids: HashMap::default(),
        }
    }

    pub(super) fn id(&mut self, s: &'a str) -> anyhow::Result<u32> {
        if let Some(&id) = self.ids.get(s) {
            return Ok(id);
        }
        let next = id(self.offsets.len() - 1)?;
        self.bytes.extend_from_slice(s.as_bytes());
        self.offsets.push(id(self.bytes.len())?);
        self.ids.insert(s, next);
        Ok(next)
    }

    /// Strings laid out as given, offsets and all: how a test writes a file
    /// whose checksum passes and whose layout is wrong.
    #[cfg(test)]
    pub(super) fn laid_out(bytes: &[u8], offsets: &[u32]) -> Strings<'a> {
        Strings {
            bytes: bytes.to_vec(),
            offsets: offsets.to_vec(),
            ids: HashMap::default(),
        }
    }

    /// `id`, or `NONE` for no string.
    pub(super) fn maybe(&mut self, s: Option<&'a str>) -> anyhow::Result<u32> {
        s.map_or(Ok(NONE), |s| self.id(s))
    }
}

impl Frame {
    /// Check a file's bytes against its kind and the key it should answer
    /// to. Reads every byte once, for the checksum: a mapped file's pages are
    /// the page cache's, so that costs faults, not private memory.
    pub(super) fn parse(bytes: Bytes, kind: &Kind, key: &Key) -> Result<Frame, Invalid> {
        let b: &[u8] = &bytes;
        let head = header(kind);
        if b.len() < head || &b[..8] != kind.magic {
            return Err(Invalid::Magic);
        }
        let format = u32_at(b, 8);
        if format != kind.format {
            return Err(Invalid::Format(format));
        }
        if b[16..16 + key.len()] != key[..] {
            return Err(Invalid::Key);
        }
        if u64_at(b, 48) != b.len() as u64 {
            return Err(Invalid::Length);
        }
        if u64_at(b, 56) != checksum(&b[head..]) {
            return Err(Invalid::Checksum);
        }
        let mut sections = Vec::with_capacity(kind.sections);
        for i in 0..kind.sections {
            let at = 64 + i * 16;
            let (off, len) = (u64_at(b, at) as usize, u64_at(b, at + 8) as usize);
            let fits = off.checked_add(len).is_some_and(|end| end <= b.len());
            if !fits || off % 8 != 0 || (i != 0 && len % 4 != 0) {
                return Err(Invalid::Layout);
            }
            sections.push((off, len));
        }
        let frame = Frame { bytes, sections };
        if !frame.strings_fit() {
            return Err(Invalid::Layout);
        }
        Ok(frame)
    }

    /// Whether the string offsets bound section 0: then no string's slice
    /// can fall outside it.
    fn strings_fit(&self) -> bool {
        self.ascending(OFFSETS, self.sections[0].1)
    }

    /// Whether a section of offsets starts at 0, never goes back, and ends
    /// at `end`: each consecutive pair then bounds a run of `0..end`.
    pub(super) fn ascending(&self, section: usize, end: usize) -> bool {
        let count = self.count(section, 1);
        let mut last = 0;
        for at in 0..count {
            let offset = self.word(section, at);
            if (at == 0 && offset != 0) || offset < last {
                return false;
            }
            last = offset;
        }
        count > 0 && last as usize == end
    }

    /// Whether this one is a file mapping rather than bytes on the heap.
    #[cfg(test)]
    pub(super) fn is_mapped(&self) -> bool {
        matches!(self.bytes, Bytes::Mapped(_))
    }

    /// How many records of `words` words a section holds.
    pub(super) fn count(&self, section: usize, words: usize) -> usize {
        self.sections[section].1 / (4 * words)
    }

    /// Whether a section holds whole records of `words` words.
    pub(super) fn whole(&self, section: usize, words: usize) -> bool {
        self.sections[section].1.is_multiple_of(4 * words)
    }

    pub(super) fn word(&self, section: usize, i: usize) -> u32 {
        u32_at(&self.bytes, self.sections[section].0 + 4 * i)
    }

    /// How many strings the file holds.
    pub(super) fn strings(&self) -> usize {
        self.count(OFFSETS, 1) - 1
    }

    /// String `at`'s bytes; `None` past the last.
    pub(super) fn string(&self, at: usize) -> Option<&[u8]> {
        if at >= self.strings() {
            return None;
        }
        let base = self.sections[0].0;
        let (start, end) = (self.word(OFFSETS, at), self.word(OFFSETS, at + 1));
        Some(&self.bytes[base + start as usize..base + end as usize])
    }
}

/// Lay out a file: `strings` as sections 0 and 1, then each of `words` in
/// turn.
pub(super) fn encode(kind: &Kind, key: &Key, strings: &Strings, words: &[&[u32]]) -> Vec<u8> {
    debug_assert_eq!(words.len() + 2, kind.sections);
    let offsets: &[u32] = &strings.offsets;
    let words: Vec<&[u32]> = std::iter::once(offsets)
        .chain(words.iter().copied())
        .collect();
    let strings = &strings.bytes;
    let head = header(kind);
    let total = head + strings.len() + words.iter().map(|v| 4 * v.len() + 8).sum::<usize>() + 8;
    let mut out = Vec::with_capacity(total);
    out.resize(head, 0);
    out[..8].copy_from_slice(kind.magic);
    out[8..12].copy_from_slice(&kind.format.to_le_bytes());
    out[16..16 + key.len()].copy_from_slice(key);
    let section = |i: usize, out: &mut Vec<u8>, write: &dyn Fn(&mut Vec<u8>)| {
        out.resize(out.len().next_multiple_of(8), 0);
        let start = out.len();
        write(out);
        let len = (out.len() - start) as u64;
        let at = 64 + i * 16;
        out[at..at + 8].copy_from_slice(&(start as u64).to_le_bytes());
        out[at + 8..at + 16].copy_from_slice(&len.to_le_bytes());
    };
    section(0, &mut out, &|out| out.extend_from_slice(strings));
    for (i, v) in words.iter().enumerate() {
        section(i + 1, &mut out, &|out| {
            for word in *v {
                out.extend_from_slice(&word.to_le_bytes());
            }
        });
    }
    let len = out.len() as u64;
    out[48..56].copy_from_slice(&len.to_le_bytes());
    let sum = checksum(&out[head..]);
    out[56..64].copy_from_slice(&sum.to_le_bytes());
    out
}

/// Every count and offset is a `u32`. 4 GiB of namespace is past any repo
/// measured, so running out is an error rather than a wider format.
pub(super) fn id(n: usize) -> anyhow::Result<u32> {
    u32::try_from(n).map_err(|_| anyhow::anyhow!("tree file: too large for a u32 offset"))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("a four-byte slice"))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("an eight-byte slice"))
}

/// rustc's Fx hash. A writer interns every string it lays out, and SipHash's
/// DoS resistance buys nothing over names the store already holds. Only
/// lookups go through it: ids are assigned in first-met order, so the
/// encoded bytes do not depend on it.
#[derive(Default, Clone, Copy)]
pub(super) struct Fx;

impl std::hash::BuildHasher for Fx {
    type Hasher = FxHasher;
    fn build_hasher(&self) -> FxHasher {
        FxHasher(0)
    }
}

pub(super) struct FxHasher(u64);

impl std::hash::Hasher for FxHasher {
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.add(u64::from_le_bytes(*word));
        }
        for byte in rest {
            self.add(*byte as u64);
        }
    }
    fn write_u32(&mut self, n: u32) {
        self.add(n as u64);
    }
    fn write_u64(&mut self, n: u64) {
        self.add(n);
    }
    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

impl FxHasher {
    fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

/// A tripwire for a torn or rotted file, not a defence against a crafted one.
/// Four independent lanes, so it runs at memory speed rather than one
/// multiply per byte.
fn checksum(bytes: &[u8]) -> u64 {
    const K: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut lanes = [1u64, 2, 3, 4];
    let (blocks, rest) = bytes.as_chunks::<32>();
    for block in blocks {
        for (lane, word) in lanes.iter_mut().zip(block.as_chunks::<8>().0) {
            *lane = (*lane ^ u64::from_le_bytes(*word))
                .wrapping_mul(K)
                .rotate_left(31);
        }
    }
    let mut hash = bytes.len() as u64;
    for lane in lanes {
        hash = (hash ^ lane).wrapping_mul(K).rotate_left(27);
    }
    for byte in rest {
        hash = (hash ^ *byte as u64).wrapping_mul(K);
    }
    hash ^ (hash >> 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KIND: Kind = Kind {
        magic: b"trekrtst",
        format: 1,
        sections: 3,
    };

    /// A file whose checksum passes and whose string offsets are wrong is
    /// refused on open, so no reader slices past its strings.
    #[test]
    fn string_offsets_that_do_not_bound_the_strings_are_refused() {
        let key = [7; 20];
        let open = |bytes: &[u8], offsets: &[u32]| {
            let strings = Strings::laid_out(bytes, offsets);
            Frame::parse(
                Bytes::Owned(encode(&KIND, &key, &strings, &[&[]])),
                &KIND,
                &key,
            )
        };
        let bad: [(&str, &[u32]); 5] = [
            ("none", &[]),
            ("past the end", &[0, 5]),
            ("short of the end", &[0, 1]),
            ("going back", &[0, 2, 1, 3]),
            ("not from 0", &[1, 3]),
        ];
        for (what, offsets) in bad {
            assert_eq!(open(b"abc", offsets).err(), Some(Invalid::Layout), "{what}");
        }
        let good = open(b"abc", &[0, 1, 3]).expect("bounded");
        assert_eq!(good.strings(), 2);
        assert_eq!(good.string(0), Some(&b"a"[..]));
        assert_eq!(good.string(1), Some(&b"bc"[..]));
        assert_eq!(good.string(2), None);
    }
}
