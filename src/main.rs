// Fewer instructions than the system allocator, and, returning freed pages
// at once, a smaller resident language server (DEC-924).
#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// jemalloc's options, read at its first allocation; `_RJEM_MALLOC_CONF`
/// overrides them. Freed pages are returned at once rather than after ten
/// seconds, and four arenas serve every thread rather than four per CPU.
#[unsafe(export_name = "_rjem_malloc_conf")]
static MALLOC_CONF: Conf = Conf(c"dirty_decay_ms:0,muzzy_decay_ms:0,narenas:4".as_ptr());

/// The `const char *` jemalloc declares the options as.
#[repr(transparent)]
struct Conf(*const std::ffi::c_char);

// SAFETY: it points at a static C string, which nothing writes.
unsafe impl Sync for Conf {}

fn main() -> std::process::ExitCode {
    // Rust ignores SIGPIPE, so `trekr --refs each | head` panics on the first
    // write past the closed pipe instead of exiting quietly. Piping into `head`
    // is the most ordinary thing a caller does with a long result.
    // SAFETY: before any thread starts, restoring a signal's default handler.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    trekr::run()
}
