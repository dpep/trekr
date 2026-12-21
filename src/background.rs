//! An index run in the background: the side of DEC-322 and DEC-500 that
//! runs in the `trekr --index` child a language server or a query spawned —
//! the files it is asked to read first, and the priority it yields.

use crate::log::Log;
use std::path::{Path, PathBuf};

/// Set on the index child: this run is background work, so it lowers its own
/// CPU and disk priority. The child does it rather than the spawn, so a
/// `trekr --index` someone runs by hand stays at full speed.
pub(crate) const BACKGROUND: &str = "TREKR_BACKGROUND";

/// Is this an index run the LSP spawned?
pub(crate) fn in_background() -> bool {
    std::env::var_os(BACKGROUND).is_some()
}

/// Files the language server wants read first: the ones open in the editor,
/// a path a line on the index child's stdin, as the editor opens them
/// (DEC-322). Read on a thread of their own, so the index never waits for one.
#[derive(Default)]
pub(crate) struct Hints {
    sent: std::sync::Arc<std::sync::Mutex<Vec<PathBuf>>>,
    /// Someone may send any: this index was spawned by a language server.
    pub(crate) listening: bool,
}

impl Hints {
    /// Listen on stdin, in an index the language server or a query
    /// spawned (DEC-500), which `spawned` says. Never a
    /// terminal: a background job reading one would be stopped by the shell.
    pub(crate) fn listen(spawned: bool) -> Hints {
        let mut hints = Hints::default();
        // SAFETY: asks whether a descriptor is a terminal; nothing is read.
        if !spawned || unsafe { libc::isatty(0) } == 1 {
            return hints;
        }
        hints.listening = true;
        let sink = hints.sent.clone();
        let read = move || {
            use std::io::BufRead;
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else {
                    return;
                };
                if let Ok(mut sink) = sink.lock() {
                    sink.push(PathBuf::from(line));
                }
            }
        };
        // A query writes its one file and closes the pipe at spawn: read it
        // now, or the first part may be written without it.
        match in_background() {
            true => drop(crate::stack::spawn(read)),
            false => read(),
        }
        hints
    }

    /// Also read the hints other processes append to `file` (DEC-512),
    /// from its start, as they arrive. Someone may send some now.
    pub(crate) fn tail(&mut self, file: PathBuf) {
        self.listening = true;
        let sink = self.sent.clone();
        crate::stack::spawn(move || {
            use std::io::{Read, Seek};
            let (mut at, mut partial) = (0u64, Vec::new());
            loop {
                if let Ok(mut opened) = crate::store::early::open_hints(&file)
                    && opened.seek(std::io::SeekFrom::Start(at)).is_ok()
                {
                    let mut more = Vec::new();
                    if let Ok(read) = opened.read_to_end(&mut more) {
                        at += read as u64;
                        partial.extend_from_slice(&more);
                    }
                }
                while let Some(end) = partial.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = partial.drain(..=end).collect();
                    let line = String::from_utf8_lossy(&line[..end]).into_owned();
                    if let Ok(mut sink) = sink.lock() {
                        sink.push(PathBuf::from(line));
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        });
    }

    /// The hints that arrived since the last call, as they were sent: for a
    /// losing index to hand to the winning one.
    pub(crate) fn take_sent(&self) -> Vec<PathBuf> {
        self.sent
            .lock()
            .map(|mut sent| std::mem::take(&mut *sent))
            .unwrap_or_default()
    }

    /// Hints as if sent already.
    #[cfg(test)]
    pub(crate) fn sent(paths: &[PathBuf]) -> Hints {
        let hints = Hints {
            listening: true,
            ..Hints::default()
        };
        hints.sent.lock().unwrap().extend_from_slice(paths);
        hints
    }

    /// The hints that arrived since the last call, as paths in `root`.
    pub(crate) fn take(&self, root: &Path) -> Vec<String> {
        let Ok(mut hints) = self.sent.lock() else {
            return Vec::new();
        };
        std::mem::take(&mut *hints)
            .into_iter()
            .filter_map(|path| {
                let path = std::fs::canonicalize(&path).unwrap_or(path);
                Some(path.strip_prefix(root).ok()?.to_string_lossy().into_owned())
            })
            .collect()
    }
}

/// In an index run the LSP spawned: drop CPU priority by 10 and log what
/// the kernel then holds — read back, not assumed, so a refused request
/// shows. Any other run: nothing.
///
/// Disk I/O stays at the default tier: macOS holds back a lowered tier's
/// I/O whenever other I/O is in flight, and the index writes under SQLite's
/// write lock, so a lower tier stretches both the index and the lock a save
/// or a CLI query waits on (DEC-062).
///
/// Call before the run starts a thread: on Linux priority is per-thread,
/// and only threads created afterwards inherit it.
pub(crate) fn yield_if_background() {
    if !in_background() {
        return;
    }
    // Best-effort: a refusal just means a less polite index.
    // SAFETY: plain syscalls on this process; no memory crosses them.
    let nice = unsafe {
        libc::nice(10);
        libc::getpriority(libc::PRIO_PROCESS, 0)
    };
    Log::open().event(
        "index_priority",
        serde_json::json!({ "pid": std::process::id(), "nice": nice }),
    );
}
