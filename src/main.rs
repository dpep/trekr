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
    sqlite::allocate_with_jemalloc();
    trekr::run()
}

/// SQLite's allocations go to jemalloc too (DEC-940): the system allocator
/// keeps the pages SQLite frees. Prism's stay on the system allocator.
mod sqlite {
    use rusqlite::ffi;
    use std::ffi::{c_int, c_void};
    use tikv_jemalloc_sys as je;

    // Thread caches on: bypassing them costs instructions on every query.
    const FLAGS: c_int = 0;

    // SQLite never passes these a null pointer or a size of zero or less.
    unsafe extern "C" fn malloc(n: c_int) -> *mut c_void {
        // SAFETY: a positive size, as SQLite guarantees.
        unsafe { je::mallocx(n as usize, FLAGS) }
    }
    unsafe extern "C" fn free(p: *mut c_void) {
        // SAFETY: `p` came from `malloc` or `realloc` here.
        unsafe { je::dallocx(p, FLAGS) }
    }
    unsafe extern "C" fn realloc(p: *mut c_void, n: c_int) -> *mut c_void {
        // SAFETY: `p` came from here, and the size is positive.
        unsafe { je::rallocx(p, n as usize, FLAGS) }
    }
    unsafe extern "C" fn size(p: *mut c_void) -> c_int {
        // SAFETY: `p` came from here.
        unsafe { je::sallocx(p, 0) as c_int }
    }
    unsafe extern "C" fn roundup(n: c_int) -> c_int {
        // SAFETY: a positive size, which is all `nallocx` asks.
        unsafe { je::nallocx(n as usize, 0) as c_int }
    }
    unsafe extern "C" fn init(_: *mut c_void) -> c_int {
        ffi::SQLITE_OK
    }
    unsafe extern "C" fn shutdown(_: *mut c_void) {}

    /// Before SQLite's first use, which is when it reads its configuration.
    pub fn allocate_with_jemalloc() {
        let methods = Box::leak(Box::new(ffi::sqlite3_mem_methods {
            xMalloc: Some(malloc),
            xFree: Some(free),
            xRealloc: Some(realloc),
            xSize: Some(size),
            xRoundup: Some(roundup),
            xInit: Some(init),
            xShutdown: Some(shutdown),
            pAppData: std::ptr::null_mut(),
        }));
        // SAFETY: SQLite copies the methods, which outlive it anyway; it is not
        // initialized yet, so the call cannot race a connection.
        let rc = unsafe { ffi::sqlite3_config(ffi::SQLITE_CONFIG_MALLOC, methods as *const _) };
        debug_assert_eq!(rc, ffi::SQLITE_OK);
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn sqlite_allocates_through_jemalloc() {
            allocate_with_jemalloc();
            let mut installed = ffi::sqlite3_mem_methods {
                xMalloc: None,
                xFree: None,
                xRealloc: None,
                xSize: None,
                xRoundup: None,
                xInit: None,
                xShutdown: None,
                pAppData: std::ptr::null_mut(),
            };
            // SAFETY: SQLite writes its current methods into `installed`.
            let rc = unsafe {
                ffi::sqlite3_config(ffi::SQLITE_CONFIG_GETMALLOC, &mut installed as *mut _)
            };
            assert_eq!(rc, ffi::SQLITE_OK);
            assert_eq!(
                installed.xMalloc.map(|f| f as usize),
                Some(malloc as unsafe extern "C" fn(c_int) -> *mut c_void as usize)
            );

            let conn = rusqlite::Connection::open_in_memory().unwrap();
            conn.execute_batch("CREATE TABLE t(x); INSERT INTO t SELECT randomblob(9000) FROM (SELECT 1 UNION SELECT 2);")
                .unwrap();
            let n: i64 = conn
                .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 2);
        }
    }
}
