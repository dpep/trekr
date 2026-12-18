//! The frame every file beside the store is written in (DEC-060): a header
//! saying what the bytes are and which inputs they answer to, then sections
//! of interned strings and `u32` words.
//!
//! Section 0 holds string bytes; every other section is little-endian `u32`
//! words, 8-byte aligned. A file is checked whole on open, so a reader never
//! acts on a torn, rotted or foreign one.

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
        Ok(Frame { bytes, sections })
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

    /// The string bytes from `start` to `end` of section 0.
    pub(super) fn raw(&self, start: u32, end: u32) -> &[u8] {
        let base = self.sections[0].0;
        &self.bytes[base + start as usize..base + end as usize]
    }
}

/// Lay out a file: `strings` as section 0, then each of `words` in turn.
pub(super) fn encode(kind: &Kind, key: &Key, strings: &[u8], words: &[&[u32]]) -> Vec<u8> {
    debug_assert_eq!(words.len() + 1, kind.sections);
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
