//! Daemon orchestration shared by console (`gozlerd run`) and service
//! (`gozlerd run --service`) modes: start indexing every volume, then serve
//! queries over the pipe until stopped, while the volumes index.

use anyhow::{Context, Result};
use tokio::sync::watch;

use gozler_core::index::Pages;

use crate::supervisor::Supervisor;
use crate::{bootstrap, server};

/// Starts indexing every fixed NTFS and ReFS volume and returns before any is indexed.
///
/// The pipe opens right after this, so a client asking during the first
/// bootstrap gets results flagged incomplete, not "the daemon is not running".
/// Each volume is `Bootstrapping` until its tail has built its index.
pub(crate) fn start_engine() -> Result<Supervisor> {
    lock_program();
    let enumerated = bootstrap::enumerate_all()?;
    Supervisor::spawn(
        enumerated,
        crate::include::read_saved(),
        crate::include::read_rebuild(),
    )
    .context("starting the volume supervisor")
}

/// Hands the small blocks the calling thread freed back to mimalloc, and
/// returns to Windows the free memory mimalloc has held for longer than its
/// purge delay; large blocks go back when they are freed (see `alloc`).
/// mimalloc 3 collects only the calling thread's blocks, so a request's
/// encoder calls it after its last page, the server again just past that
/// delay after each request, and the supervisor on every scan for what the
/// tails free.
///
/// mimalloc keeps freed memory for its default delay of 1 s before it
/// returns it, and only an allocation or a collect after that returns it, so
/// an idle gozlerd would keep the buffers of its last search. Purging at once
/// instead (`purge_delay` 0) measured 16 to 28 % more CPU for broad searches
/// repeated over 2 million entries (`query_2M_broad_none`), because each
/// search commits again what the last one gave back; with the delay, the
/// searches a person types in quick succession reuse it.
pub(crate) fn return_freed_memory() {
    // SAFETY: mi_collect takes no pointers and is documented safe to call
    // from any thread at any time.
    unsafe { libmimalloc_sys::mi_collect(false) };
}

/// The bytes the allocator holds from Windows now, which `--status` reports:
/// mimalloc's, in use or freed and not yet returned, and the large blocks'
/// pages; 0 when mimalloc does not say, because without its part the split
/// `--status` shows would be wrong.
pub(crate) fn allocator_committed() -> u64 {
    match mimalloc_committed() {
        0 => 0,
        mimalloc => mimalloc + crate::alloc::paged_bytes(),
    }
}

/// The bytes mimalloc holds from Windows now, in use or freed and not yet
/// returned; 0 when mimalloc does not say. mimalloc counts it in every
/// build, unlike its other statistics.
fn mimalloc_committed() -> u64 {
    // SAFETY: with no buffer, mimalloc allocates the text with its own
    // allocator and returns it NUL-terminated, or null.
    let text = unsafe { libmimalloc_sys::mi_stats_get_json(0, std::ptr::null_mut()) };
    if text.is_null() {
        return 0;
    }
    // SAFETY: `text` is the NUL-terminated buffer mimalloc just returned,
    // read before it is freed below.
    let json = unsafe { std::ffi::CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned();
    // SAFETY: `text` came from mimalloc's allocator and is freed once.
    unsafe { libmimalloc_sys::mi_free(text.cast()) };
    serde_json::from_str::<serde_json::Value>(&json)
        .ok()
        .and_then(|stats| stats["committed"]["current"].as_u64())
        .unwrap_or(0)
}

/// Returns to Windows, at once, the memory the calling thread freed and
/// every free page the allocator holds: a tail calls it after each build,
/// whose enumeration buffers and slack it frees, and the supervisor once no
/// volume is `Bootstrapping`. mimalloc 3 gives back only the calling
/// thread's freed pages, so each thread that does large work calls it.
pub(crate) fn return_bootstrap_memory() {
    // SAFETY: mi_collect takes no pointers and is documented safe to call
    // from any thread at any time.
    unsafe { libmimalloc_sys::mi_collect(true) };
}

/// Where every index of gozlerd takes its memory: pages locked in RAM, so a
/// search never waits for the pagefile while it holds an index's read lock,
/// which would make the journal tail and every other request wait behind it,
/// and so no file name in an index reaches the pagefile. Nothing else of
/// gozlerd is locked but its program ([`lock_program`]).
pub(crate) const INDEX_PAGES: Pages = Pages::growing_in_place(&gozler_winfs::LockedPages);

/// Locks gozlerd's program in RAM, so a request after a long idle time does
/// not wait for its code to be read back, and logs the outcome. When
/// Windows refuses, the working-set minimum keeps room for the program
/// instead (`gozler_winfs::lock_program`).
fn lock_program() {
    match gozler_winfs::lock_program() {
        Ok(bytes) => tracing::info!(program_mb = bytes >> 20, "keeping the program in RAM"),
        Err(e) => tracing::warn!(
            error = %e,
            "Windows does not keep the program in RAM; a request after a long idle time may wait for the disk"
        ),
    }
}

/// Writes the log to stderr, from `level` up unless `RUST_LOG` says
/// otherwise.
pub(crate) fn log_to_stderr(level: &str) {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level)),
        )
        .with_writer(std::io::stderr)
        .init();
}

/// Console entry: start indexing, serve on the pipe, and stop on Ctrl+C.
pub(crate) fn run_console() -> Result<()> {
    log_to_stderr("info");

    if !gozler_winfs::is_elevated() {
        tracing::warn!("gozlerd is not elevated; raw volume access will likely fail");
    }

    let supervisor = start_engine()?;
    tracing::info!(
        volumes = supervisor.volumes().current().len(),
        "serving queries while the volumes index (Ctrl+C to stop)"
    );

    // A never-triggered channel: console stop comes from Ctrl+C inside the
    // server. `_stop_tx` is held so the receiver never sees a closed channel.
    let (_stop_tx, stop_rx) = watch::channel(false);
    let result = server::run(supervisor.volumes(), supervisor.include(), stop_rx);

    supervisor.shutdown();
    result
}

#[cfg(test)]
mod tests {
    /// `--status` splits the daemon's memory by what the allocator holds:
    /// mimalloc's figure, which it reads by name from mimalloc's statistics,
    /// and the large blocks' pages. A mimalloc update that renames or drops
    /// the figure would silently remove that line, and an uncounted large
    /// block would show the indexes as memory outside the allocator.
    #[test]
    fn the_allocator_reports_what_it_holds() {
        let small_bytes = crate::alloc::LARGE / 4;
        let _small: Vec<Vec<u8>> = (0..(1 << 20) / small_bytes)
            .map(|_| vec![0u8; small_bytes])
            .collect();
        assert!(super::mimalloc_committed() >= 1 << 20);
        let _large = vec![0u8; 1 << 20];
        assert!(crate::alloc::paged_bytes() >= 1 << 20);
    }
}
