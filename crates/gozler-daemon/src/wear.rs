//! The service's side of the wear watch ([`Request::Wear`]): the run id, the
//! sequence counter that numbers every event of every volume, the wear
//! alarm's limits that windows watch, and the wait of a held request.
//!
//! The service checks every value of each limit that a held request names
//! ([`watched`]): a subject crosses again at each higher value it reaches,
//! so each request gets the crossings that reach its own limits, whatever
//! limits other windows watch.
//!
//! A window holds one wear request, and the service answers it when it has
//! something newer than the request's `after`, so neither side runs a timer
//! while nothing happens. A held request waits as an async task on the pipe
//! server, not on the blocking pool, where it would park a pool thread for
//! each window. It registers for [`wake`] before it reads the lists, so an
//! event made between its read and its wait still wakes it.
//!
//! [`Request::Wear`]: gozler_core::proto::Request::Wear

use std::os::windows::io::AsHandle;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::Context;
use gozler_core::alarm::{Warning, Watched, day_allowance, week_allowance};
use gozler_core::index::alarms::Crossed;
use gozler_core::proto::{
    Alarm, Alarmed, MAX_SERVER_FRAME, RepeatsAfter, Response, WearLimits, WearReply, WearRequest,
    encode_response_frame,
};
use gozler_core::query::Viewer;
use gozler_winfs::WinError;
use parking_lot::Mutex;
use tokio::io::AsyncReadExt;
use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio::sync::Notify;

use crate::access::{self, Access, Visibility};
use crate::server::MAX_CONNECTIONS;
use crate::volume_state::{VolumeRegistry, VolumeSet};

/// The most path bytes one reply holds. It is half of [`MAX_SERVER_FRAME`],
/// which leaves room for the escaped backslashes and the other fields, so a
/// reply stays a frame the client reads.
const REPLY_PATH_BYTES: usize = MAX_SERVER_FRAME as usize / 2;

/// The service's sequence counter, at 0 when the service starts: each event
/// that a volume's list makes or updates takes the next number, so one
/// number orders the events of every volume.
pub(crate) static NUMBERS: AtomicU64 = AtomicU64::new(0);

/// Wakes the held wear requests.
static WAKE: Notify = Notify::const_new();

/// The id of this run of the service ([`run_id`]).
static RUN: OnceLock<u64> = OnceLock::new();

/// How long a request's limits stay watched after it was answered: the
/// window asks again at once, on a new connection, and a write in between
/// must still be checked.
const KEPT: Duration = Duration::from_secs(60);

/// The limits of each held request, and of each answered in the last
/// [`KEPT`], at most [`MAX_CONNECTIONS`] of either: the tail of each volume
/// reads them all for every batch, and a client can end requests as fast as
/// the pipe answers.
static WATCHES: Mutex<Vec<Watch>> = Mutex::new(Vec::new());

/// Gives each [`Watch`] its id.
static WATCH_IDS: AtomicU64 = AtomicU64::new(0);

struct Watch {
    id: u64,
    limits: WearLimits,
    /// When its request ended; `None` while it is held.
    ended: Option<Instant>,
}

/// The wear alarm's limits that the windows watch.
pub(crate) fn watched() -> Watched {
    let mut watches = WATCHES.lock();
    watches.retain(|watch| watch.ended.is_none_or(|ended| ended.elapsed() < KEPT));
    let mut watched = Watched::default();
    for watch in watches.iter() {
        watched.add(&watch.limits);
    }
    watched
}

/// A held request's limits, watched from its start until [`KEPT`] after it
/// ends, also when it ends with an error.
struct Watching(u64);

impl Watching {
    fn start(limits: WearLimits) -> Option<Watching> {
        if limits.is_off() {
            return None;
        }
        let id = WATCH_IDS.fetch_add(1, Ordering::Relaxed);
        let mut watches = WATCHES.lock();
        let ended = (watches.iter().enumerate())
            .filter_map(|(index, watch)| watch.ended.map(|ended| (ended, index)));
        if ended.clone().count() >= MAX_CONNECTIONS
            && let Some((_, first)) = ended.min()
        {
            watches.swap_remove(first);
        }
        watches.push(Watch {
            id,
            limits,
            ended: None,
        });
        Some(Watching(id))
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        if let Some(watch) = (WATCHES.lock().iter_mut()).find(|watch| watch.id == self.0) {
            watch.ended = Some(Instant::now());
        }
    }
}

/// Wakes every held wear request, so each reads the lists again. The tail
/// calls it after a batch that made or updated an event, from its own
/// thread.
pub(crate) fn wake() {
    WAKE.notify_waiters();
}

/// The id of this run of the service: 64 random bits that are not 0, made
/// at the first wear request. The events and the counter are not saved, so
/// the id is what tells a client that the numbers started again.
///
/// # Errors
///
/// The random bits could not be read; nothing is kept, so a later request
/// tries again.
fn run_id() -> Result<u64, WinError> {
    if let Some(&run) = RUN.get() {
        return Ok(run);
    }
    let run = loop {
        let bits = gozler_winfs::random_u128()? as u64;
        if bits != 0 {
            break bits;
        }
    };
    // Two first requests at once keep the same id: the one set first.
    Ok(*RUN.get_or_init(|| run))
}

/// Which events a reply to a request holds, from the request's `after`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wanted {
    /// None, answered at once: the client's first request, which learns the
    /// run id and the highest number and warns about nothing older.
    Nothing,
    /// The events numbered above this; the request waits while there is
    /// none.
    Above(u64),
    /// Every event, answered at once: the service started
    /// again after the client's last reply, so each is newer than what the
    /// client has seen.
    Every,
}

fn wanted(after: RepeatsAfter, run: u64) -> Wanted {
    match after.run {
        0 => Wanted::Nothing,
        seen if seen == run => Wanted::Above(after.number),
        _ => Wanted::Every,
    }
}

/// The reply to `request` from `volumes` as `viewer` sees them, in this run
/// `run`; `None` while the request waits.
fn answer(
    volumes: &VolumeSet,
    request: WearRequest,
    viewer: Viewer<'_>,
    run: u64,
) -> Option<WearReply> {
    // Read before any list: an event takes its number inside its volume's
    // write hold, so every event up to this number is in a list by the time
    // a read hold reads it.
    let mut highest = NUMBERS.load(Ordering::Acquire);
    let wanted = wanted(request.after, run);
    let above = match wanted {
        Wanted::Nothing => None,
        Wanted::Above(number) => Some(number),
        Wanted::Every => Some(0),
    };
    let may_list = match viewer {
        Viewer::Everything => None,
        Viewer::Filtered(may_list) => Some(may_list),
    };
    let new = |number: u64| above.is_some_and(|above| number > above) && number <= highest;
    // A first request learns `highest` and warns about nothing older, but a
    // state that still lasts is not older news (see `alarms::reported`).
    let current = |number: u64| wanted == Wanted::Nothing && number <= highest;
    let limits = request.limits;
    let mut events = Vec::new();
    let mut alarms = Vec::new();
    let mut dropped = 0;
    for volume in volumes.iter() {
        let read = volume.read();
        let index = read.index();
        let list = index.repeats();
        dropped += list.dropped();
        let reaches = |event: &gozler_core::index::repeats::RepeatEvent| {
            new(event.number) && event.copies >= request.copies
        };
        events.extend(list.reported(index, volume.mount_prefix(), reaches, may_list));
        let files = index.alarms();
        dropped += files.dropped();
        let reaches = |w: &Warning<Crossed>| new(w.number) && reaches_file(&limits, w);
        alarms.extend(files.reported(index, volume.mount_prefix(), reaches, may_list));
    }
    let (others, others_dropped) =
        crate::alarms::reported(&limits, new, current, may_list.is_none());
    alarms.extend(others);
    dropped += others_dropped;
    // A crossing is read against the highest watched limit it reached,
    // which may be another window's; each window is told its own.
    for alarm in &mut alarms {
        if let Some(limit) = own_limit(&limits, &alarm.what) {
            alarm.limit = limit;
        }
    }
    if matches!(wanted, Wanted::Above(_)) && events.is_empty() && alarms.is_empty() {
        return None;
    }
    // A reply over the byte budget ends at the last event or alarm that
    // fits, in the order of their numbers, and `highest` names it, so the
    // client's next request asks for the rest.
    let mut sizes: Vec<(u64, usize)> = (events.iter())
        .map(|event| {
            let deepest = event.deepest.as_deref().map_or(0, str::len);
            (event.number, event.top.len() + deepest)
        })
        .chain(alarms.iter().map(|alarm| (alarm.number, path_bytes(alarm))))
        .collect();
    sizes.sort_unstable();
    let mut bytes = 0;
    let fits = (sizes.iter())
        .take_while(|&&(_, size)| {
            bytes += size;
            bytes <= REPLY_PATH_BYTES
        })
        .count();
    if let Some(&(cut, _)) = sizes.get(fits) {
        events.retain(|event| event.number < cut);
        alarms.retain(|alarm| alarm.number < cut);
        highest = sizes[..fits].last().map_or(highest, |&(number, _)| number);
    }
    events.sort_unstable_by_key(|event| event.number);
    alarms.sort_unstable_by_key(|alarm| alarm.number);
    Some(WearReply {
        run,
        highest,
        events,
        dropped,
        alarms,
    })
}

/// Whether a file's or a folder's crossing reaches `limits`, the request's
/// own: the limit is on and the value crossed it.
fn reaches_file(limits: &WearLimits, warning: &Warning<Crossed>) -> bool {
    let limit = match warning.subject {
        Crossed::FileWrites { .. } => limits.file_writes.map(u64::from),
        Crossed::FileWritten { .. } => limits.file_written,
        Crossed::FolderWritten(_) => limits.folder_written,
    };
    limit.is_some_and(|limit| warning.reading.value >= limit)
}

/// The limit of `limits` that a crossing of `what` is read against, in the
/// unit of its value; `None` while that limit is off.
fn own_limit(limits: &WearLimits, what: &Alarmed) -> Option<u64> {
    match what {
        Alarmed::FileWrites { .. } => limits.file_writes.map(u64::from),
        Alarmed::FileWritten { .. } => limits.file_written,
        Alarmed::FolderWritten { .. } => limits.folder_written,
        Alarmed::ProgramWritten { .. } => limits.program_written,
        Alarmed::DiskDay { usual, .. } => {
            (limits.disk_day).map(|factor| day_allowance(factor, *usual))
        }
        Alarmed::DiskWeek { .. } => limits.disk_week.map(week_allowance),
        // The level reached stays: the request names none.
        Alarmed::NtfsMemory => None,
    }
}

/// The bytes of the paths and names that `alarm` holds.
fn path_bytes(alarm: &Alarm) -> usize {
    match &alarm.what {
        Alarmed::FileWrites { path }
        | Alarmed::FileWritten { path }
        | Alarmed::FolderWritten { path } => path.as_deref().map_or(0, str::len),
        Alarmed::ProgramWritten { path, .. } => path.len(),
        Alarmed::DiskDay {
            model,
            mounts,
            writers,
            ..
        } => {
            let programs = writers.programs.iter().map(|writer| writer.path.len());
            disk_bytes(model.as_deref(), mounts) + programs.sum::<usize>()
        }
        Alarmed::DiskWeek { model, mounts, .. } => disk_bytes(model.as_deref(), mounts),
        Alarmed::NtfsMemory => 0,
    }
}

fn disk_bytes(model: Option<&str>, mounts: &[String]) -> usize {
    model.map_or(0, str::len) + mounts.iter().map(String::len).sum::<usize>()
}

/// How a held wear request ended.
#[derive(Debug)]
pub(crate) enum Held {
    /// The reply is sent.
    Answered,
    /// The client closed the pipe, or wrote to it while it waited, which the
    /// protocol does not allow, so the connection closes.
    Left,
}

/// Signals each time a held request starts to wait, after it registered for
/// [`wake`] and read the lists, so a test acts only on a waiting request.
#[cfg(test)]
static WAITING: Notify = Notify::const_new();

/// Answers `request` on `server`, or holds it until there is something for
/// it, as `visibility` lets the client see. Each time the request wakes, it
/// asks again what the client may see, so a change to the stored list
/// applies to a held request at its next reply. While it waits, it reads the
/// pipe, so a window that closes frees its pipe instance and its connection
/// at once. It has no idle timeout: a window holds its request for as long
/// as it runs. The request's limits, bounded ([`WearLimits::bounded`]), are
/// [`watched`] while it is held.
///
/// # Errors
///
/// The reply could not be written, or the task that reads the lists
/// panicked.
pub(crate) async fn hold(
    server: &mut NamedPipeServer,
    volumes: &VolumeRegistry,
    visibility: Visibility,
    request: WearRequest,
) -> anyhow::Result<Held> {
    let request = WearRequest {
        limits: request.limits.bounded(),
        ..request
    };
    let _watching = Watching::start(request.limits);
    let mut read_buf = [0u8; 1];
    let mut access = Access::Sees(visibility);
    let mut woke = false;
    loop {
        let woken = WAKE.notified();
        tokio::pin!(woken);
        woken.as_mut().enable();
        let set = volumes.current();
        let pipe = if woke {
            Some(
                server
                    .as_handle()
                    .try_clone_to_owned()
                    .context("duplicating the pipe handle")?,
            )
        } else {
            None
        };
        let (reply, back) = tokio::task::spawn_blocking(move || {
            let access = match pipe {
                Some(pipe) => access::of_pipe_client(pipe.as_handle(), false),
                None => access,
            };
            let response = match (&access, run_id()) {
                (_, Err(e)) => Some(crate::server::unsupported(&format!(
                    "no id for this run of the service: {e}"
                ))),
                (Access::Refused(refusal), _) => {
                    Some(crate::server::unsupported(refusal.message()))
                }
                (Access::Sees(visibility), Ok(run)) => {
                    answer(&set, request, visibility.viewer(), run).map(Response::Wear)
                }
            };
            // Encoded here: a reply can be megabytes.
            let reply = response.map(|response| {
                let mut out = Vec::new();
                encode_response_frame(&response, &mut out);
                out
            });
            (reply, access)
        })
        .await
        .context("wear task panicked")?;
        access = back;
        woke = true;
        if let Some(reply) = reply {
            crate::server::write_reply(server, &reply).await?;
            return Ok(Held::Answered);
        }
        #[cfg(test)]
        WAITING.notify_one();
        tokio::select! {
            () = woken.as_mut() => {}
            // A close, an error or a byte: each ends the hold.
            _ = server.read(&mut read_buf) => return Ok(Held::Left),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Held, NUMBERS, WAITING, WATCHES, Watching, answer, hold, run_id, wake};
    use crate::access::Visibility;
    use crate::volume_state::{Indexed, VolumeRegistry, VolumeSet, VolumeState};
    use gozler_core::index::settle::Batch;
    use gozler_core::index::{NTFS_ROOT_FRN, VolumeIndex};
    use gozler_core::proto::{
        FrameDecoder, MAX_SERVER_FRAME, RepeatsAfter, Response, WearLimits, WearReply, WearRequest,
        decode_response_frame,
    };
    use gozler_core::query::{ResultNames, Viewer};
    use gozler_core::types::{Frn, VolumePhase};
    use gozler_core::usn::record::{
        FILE_ATTRIBUTE_DIRECTORY, ParsedUsnRecord, USN_REASON_CLOSE, USN_REASON_FILE_CREATE,
    };
    use parking_lot::Mutex;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::{
        ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
    };

    /// One test that holds a request at a time, so each one's `WAITING`
    /// signal comes from its own hold.
    static HOLDS: Mutex<()> = Mutex::new(());

    /// Self-relative `O:WDG:WDD:NO_ACCESS_CONTROL`: a null DACL lets the
    /// pipe client's refreshed token list the fixture's folders, whether
    /// or not its account is on the installed service's visibility list.
    const FOLDER_DESCRIPTOR: &[u8] = &[
        1, 0, 4, 128, 20, 0, 0, 0, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 1, 0,
        0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0,
    ];

    /// An empty volume at `C:\`, installed as `Building::finish` installs
    /// one, so its creates take numbers from the service's counter.
    fn volume() -> Arc<VolumeState> {
        let mut index = VolumeIndex::new(NTFS_ROOT_FRN);
        index.repeats_mut().number_from(&NUMBERS);
        index.set_folder_descriptor(NTFS_ROOT_FRN, FOLDER_DESCRIPTOR);
        let indexed = Indexed {
            index,
            metadata_pending: false,
            journal_max_bytes: None,
            built: true,
        };
        Arc::new(VolumeState::in_state(r"C:\", indexed, VolumePhase::Live))
    }

    /// Creates the folder `a` at `depth` below the root, inside the one at
    /// `depth - 1`, as the tail applies a journal batch.
    fn create(volume: &VolumeState, depth: u128) {
        let parent = if depth == 0 {
            NTFS_ROOT_FRN
        } else {
            Frn(100 + depth - 1)
        };
        let record = ParsedUsnRecord {
            frn: Frn(100 + depth),
            parent_frn: parent,
            reason: USN_REASON_FILE_CREATE | USN_REASON_CLOSE,
            attributes: FILE_ATTRIBUTE_DIRECTORY,
            name: b"a".to_vec(),
            time: 0,
        };
        let mut index = volume.index_mut();
        index.apply_batch(&Batch::of(&[record]));
        index.set_folder_descriptor(Frn(100 + depth), FOLDER_DESCRIPTOR);
    }

    fn request(run: u64, number: u64, copies: u32) -> WearRequest {
        WearRequest {
            after: RepeatsAfter { run, number },
            copies,
            limits: WearLimits::default(),
        }
    }

    /// A client that keeps its last run id across a restart of the service
    /// must get every event of the new run; a client that waited for number
    /// 12 would otherwise miss the new run's events 1 to 12. A first request
    /// warns about nothing older, and an event below the client's copies
    /// does not answer it.
    #[test]
    fn a_reply_holds_the_events_the_client_has_not_seen_in_this_run() {
        let volume = volume();
        for depth in 0..4 {
            create(&volume, depth);
        }
        let volumes: VolumeSet = Arc::new(vec![volume]);
        let run = 77;
        let reply = |seen, number, copies| {
            answer(
                &volumes,
                request(seen, number, copies),
                Viewer::Everything,
                run,
            )
        };
        let first = reply(0, 0, 4).expect("a first request answers at once");
        assert!(first.events.is_empty());
        let every = reply(76, first.highest, 4).expect("another run answers at once");
        assert_eq!(every.events.len(), 1);
        assert_eq!(every.events[0].top, r"C:\a");
        let number = every.events[0].number;
        let newer = reply(run, number - 1, 4).expect("an event the client has not seen");
        assert_eq!(newer.events, every.events);
        assert_eq!(reply(run, number, 4), None);
        assert_eq!(reply(run, number - 1, 5), None);
    }

    /// A program that asks without end must not lengthen the list that each
    /// volume's tail reads for every batch, and the newest limits stay, so a
    /// window that asks again keeps its own.
    #[test]
    fn a_flood_of_ended_requests_keeps_only_the_newest_limits() {
        let _one = HOLDS.lock();
        for writes in 1..=1_000 {
            drop(Watching::start(WearLimits {
                file_writes: Some(writes),
                ..WearLimits::default()
            }));
        }
        let watches = WATCHES.lock();
        assert_eq!(watches.len(), 64);
        assert!((watches.iter()).any(|watch| watch.limits.file_writes == Some(1_000)));
    }

    /// Reads one reply from the client's end of the pipe. A minute without
    /// one fails the test instead of holding the run.
    async fn reply_on(pipe: &mut NamedPipeClient) -> WearReply {
        let mut decoder = FrameDecoder::new(MAX_SERVER_FRAME);
        let mut buf = [0u8; 4096];
        loop {
            if let Some(frame) = decoder.next_frame().expect("a whole frame") {
                let response = decode_response_frame(&frame, &mut ResultNames::default())
                    .expect("a reply decodes");
                let Response::Wear(reply) = response else {
                    panic!("a wear reply, not {response:?}");
                };
                return reply;
            }
            let read = tokio::time::timeout(Duration::from_secs(60), pipe.read(&mut buf));
            let n = (read.await)
                .expect("a reply within a minute")
                .expect("the pipe reads");
            assert_ne!(n, 0, "the service closed the pipe");
            decoder.feed(&buf[..n]);
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a tokio runtime")
    }

    /// Both ends of a new pipe of this test process, with a client message
    /// read so that the server can refresh the client's token after a wake.
    async fn connected(test: &str) -> (NamedPipeServer, NamedPipeClient) {
        let name = format!(r"\\.\pipe\gozlerd-wear-{test}-{}", std::process::id());
        let mut server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&name)
            .expect("the test pipe is created");
        let mut client = ClientOptions::new().open(&name).expect("the client opens");
        server.connect().await.expect("the client connects");
        client.write_all(&[0]).await.expect("the client writes");
        server.read_exact(&mut [0]).await.expect("the server reads");
        (server, client)
    }

    /// Returns once the held request waits, after it read the lists.
    async fn waiting() {
        tokio::time::timeout(Duration::from_secs(60), WAITING.notified())
            .await
            .expect("the request waits within a minute");
    }

    /// A held request must answer when a create gives a tree its copies,
    /// and not at an earlier create below them, or the window warns too
    /// early or never; an event made between two requests must answer the
    /// second at once, or the window misses it until the next event.
    #[test]
    fn a_held_request_answers_when_a_create_reaches_its_copies() {
        let _one = HOLDS.lock();
        let volume = volume();
        for depth in 0..3 {
            create(&volume, depth);
        }
        let registry = Arc::new(VolumeRegistry::default());
        registry.add(volume.clone());
        runtime().block_on(async move {
            let (mut server, mut client) = connected("answers").await;
            let run = run_id().expect("a run id");
            let seen = NUMBERS.load(Ordering::Acquire);
            let held = {
                let registry = registry.clone();
                tokio::spawn(async move {
                    let everything = Visibility::Everything;
                    let held =
                        hold(&mut server, &registry, everything, request(run, seen, 5)).await;
                    (held.expect("the reply is written"), server)
                })
            };
            waiting().await;
            // 4 copies, below the request's 5: it reads again and waits on.
            create(&volume, 3);
            wake();
            waiting().await;
            create(&volume, 4);
            wake();
            let first = reply_on(&mut client).await;
            assert_eq!(first.events.len(), 1);
            assert_eq!(first.events[0].copies, 5);
            let (held, mut server) = held.await.expect("the held task does not panic");
            assert!(matches!(held, Held::Answered));

            create(&volume, 5);
            let next = request(run, first.highest, 5);
            let again = hold(&mut server, &registry, Visibility::Everything, next).await;
            assert!(matches!(again, Ok(Held::Answered)));
            let second = reply_on(&mut client).await;
            assert_eq!(second.events.len(), 1);
            assert_eq!(second.events[0].copies, 6);
        });
    }

    /// A client that writes while its request is held, then closes, must
    /// free its connection. A hold that stopped reading the pipe would keep
    /// the pipe instance and one of the service's connections until the
    /// service restarts, and 64 such clients would lock everyone out.
    #[test]
    fn a_client_that_writes_during_a_hold_frees_its_connection() {
        let _one = HOLDS.lock();
        let registry = Arc::new(VolumeRegistry::default());
        registry.add(volume());
        runtime().block_on(async move {
            let (mut server, mut client) = connected("writes").await;
            let run = run_id().expect("a run id");
            let seen = NUMBERS.load(Ordering::Acquire);
            let held = tokio::spawn(async move {
                let never = request(run, seen, u32::MAX);
                hold(&mut server, &registry, Visibility::Everything, never).await
            });
            waiting().await;
            client.write_all(&[0]).await.expect("the client writes");
            drop(client);
            let held = tokio::time::timeout(Duration::from_secs(60), held)
                .await
                .expect("the hold ends within a minute")
                .expect("the held task does not panic");
            assert!(matches!(held, Ok(Held::Left)));
        });
    }
}
