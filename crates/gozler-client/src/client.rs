//! The connection: JSON requests and tagged responses over the pipe, whose
//! results pages carry a binary body.

use std::os::windows::io::AsHandle;
use std::time::{Duration, Instant};

use gozler_core::include::IndexSettings;
use gozler_core::proto::{
    CompareEntry, CompareRequest, Compared, DaemonStatus, Disk, FrameDecoder, Holders,
    HoldersRequest, MAX_SERVER_FRAME, PROTO_VERSION, ProtoError, QueryResults, QueryTotals,
    Request, Response, ResultSnapshotId, SERVICE_NAME, SearchRequest, TreeFolder, TreeRequest,
    WearReply, WearRequest, decode_response_frame, encode_request,
};
use gozler_core::query::{FoldersLeftOut, ResultNames};
use gozler_winfs::{ClientPipe, ServiceState};

use crate::{CancelToken, ClientError, NotRunning};

/// How long the daemon may stay silent while a reply is due before the client
/// gives up, so a wedged-but-alive daemon cannot hang it forever. It measures
/// silence, not the whole reply, because a large export streams for longer.
const READ_DEADLINE: Duration = Duration::from_secs(30);

/// How often a wait for a reply checks the cancel token. The reply itself
/// wakes the wait at once.
const CANCEL_CHECK: Duration = Duration::from_millis(5);

/// How often the wait for a held request checks the cancel token. Nobody
/// waits for a cancelled held request, so its wait only has to end, and the
/// longer interval lets the thread that holds it sleep while the window idles.
const HELD_CANCEL_CHECK: Duration = Duration::from_secs(1);

/// How long the client waits for a free pipe instance while every instance is
/// busy, before it reports that it cannot open the pipe.
const BUSY_PATIENCE: Duration = Duration::from_millis(500);

/// The most bytes of JSON that the entries of one [`Request::Compare`] take,
/// so the request fits in what the pipe holds unread ([`Client::send`]).
const COMPARE_BYTES: usize = 60 * 1024;

/// The most one read of the pipe returns: larger than one 64 KiB pipe read,
/// because a broad query streams hundreds of MB, and fewer, bigger reads cut
/// syscall overhead.
const READ_BUFFER: usize = 256 * 1024;

/// The failure for a pipe that does not exist, from the state of the gozler
/// service: a service that is running or changing state may open the pipe
/// soon, so only a service that is not running means gozlerd is not running.
fn missing_pipe() -> ClientError {
    let why = match gozler_winfs::service_state(SERVICE_NAME) {
        Ok(ServiceState::Running | ServiceState::Changing) => return ClientError::NotReady,
        Ok(ServiceState::Stopped) => NotRunning::Stopped,
        Ok(ServiceState::Disabled) => NotRunning::Disabled,
        Ok(ServiceState::NotInstalled) => match std::env::current_exe() {
            Ok(exe) => NotRunning::NotInstalled {
                gozlerd_beside: exe.with_file_name("gozlerd.exe").is_file(),
                folder: exe
                    .parent()
                    .expect("the path of an executable names its folder")
                    .to_path_buf(),
            },
            Err(error) => {
                NotRunning::Unknown(format!("cannot find the folder of this program: {error}"))
            }
        },
        Err(error) => NotRunning::Unknown(error.to_string()),
    };
    ClientError::NotRunning(why)
}

/// What the daemon left out of a search, which it says before the answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LeftOut {
    /// The parts of the request that it could not read
    /// ([`Response::Skipped`]).
    pub skipped: Vec<String>,
    /// The scope folders that it left out ([`Response::FoldersLeftOut`]).
    pub folders: FoldersLeftOut,
}

/// One connection to the daemon, which serves its requests one at a time.
pub struct Client {
    pipe: ClientPipe,
    /// Bytes read past the last whole response.
    decoder: FrameDecoder,
    /// The folders that the current reply's results pages have sent.
    names: ResultNames,
    cancel: CancelToken,
    /// The daemon's name and version, from its reply to the hello.
    server: String,
}

impl Client {
    /// Connects to the daemon's pipe `pipe_name`, checks that the elevated
    /// daemon owns it when `check_owner` is set, and agrees on
    /// [`PROTO_VERSION`] with the daemon before returning. Every wait of
    /// this connection, its connect included, ends with
    /// [`ClientError::Cancelled`] once `cancel` is set.
    ///
    /// The pipe opens at the identification level ([`ClientPipe::open`]), so
    /// gozlerd can tell which user is searching, and so which entries it may
    /// show; it refuses the searches of a client that opens it anonymously.
    ///
    /// Fails with [`ClientError::NotRunning`] or [`ClientError::NotReady`],
    /// from the state of the gozler service, if no pipe exists,
    /// [`ClientError::Untrusted`] if a server is present but not owned by
    /// the elevated daemon, [`ClientError::TooOld`] for a daemon older than
    /// this client, and [`ClientError::Communication`] for other open errors.
    pub fn connect(
        pipe_name: &str,
        check_owner: bool,
        cancel: CancelToken,
    ) -> Result<Self, ClientError> {
        // Win32 error codes (gozler-client intentionally has no windows-sys
        // dep).
        const ERROR_FILE_NOT_FOUND: u32 = 2;
        const ERROR_PATH_NOT_FOUND: u32 = 3;
        const ERROR_PIPE_BUSY: u32 = 231;

        // The daemon keeps a single listening instance and recreates it only
        // after accepting a client, so a burst of concurrent clients can
        // momentarily find no free instance (ERROR_PIPE_BUSY). That is transient
        // and retryable: the daemon IS running, so it must not be reported as
        // "unreachable".
        let busy_until = Instant::now() + BUSY_PATIENCE;
        let pipe = loop {
            match ClientPipe::open(pipe_name, READ_BUFFER) {
                Ok(pipe) => break pipe,
                Err(e) => match e.code {
                    ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => {
                        return Err(missing_pipe());
                    }
                    // All instances momentarily busy: wait for the next one,
                    // which opens the moment the daemon makes it.
                    ERROR_PIPE_BUSY if Instant::now() < busy_until => {
                        if cancel.is_cancelled() {
                            return Err(ClientError::Cancelled);
                        }
                        gozler_winfs::wait_for_pipe(pipe_name, CANCEL_CHECK);
                    }
                    // Busy past the patience, ERROR_ACCESS_DENIED, or anything
                    // unexpected: the pipe is present but we could not open it,
                    // so surface the real OS error rather than "not running".
                    code => {
                        let error = std::io::Error::from_raw_os_error(code as i32);
                        return Err(ClientError::Communication(format!(
                            "cannot open {pipe_name}: {error}"
                        )));
                    }
                },
            }
        };

        // Authenticate the server BEFORE sending any request, because a
        // non-elevated user can squat the pipe name (the `pipe_trust` module
        // of gozler-winfs describes the threat). Fail closed on error.
        if check_owner {
            match gozler_winfs::pipe_server_is_trusted(pipe.as_handle()) {
                Ok(true) => {}
                Ok(false) | Err(_) => return Err(ClientError::Untrusted),
            }
        }

        let mut client = Self {
            pipe,
            decoder: FrameDecoder::new(MAX_SERVER_FRAME),
            names: ResultNames::default(),
            cancel,
            server: String::new(),
        };
        client.server = client.hello()?;
        Ok(client)
    }

    /// Asks the daemon for this client's protocol version alone, and
    /// returns the daemon's name and version. A daemon older than the client
    /// refuses it; without the question, an old daemon would refuse each
    /// request as malformed, which reads as invalid input.
    fn hello(&mut self) -> Result<String, ClientError> {
        self.send(&Request::Hello {
            proto_min: PROTO_VERSION,
            proto_max: PROTO_VERSION,
            client: concat!("gozler ", env!("CARGO_PKG_VERSION")).to_string(),
        })?;
        match self.next_response()? {
            Response::Hello { server, .. } => Ok(server),
            Response::Error {
                code: ProtoError::Unsupported,
                ..
            } => Err(ClientError::TooOld),
            _ => Err(ClientError::Communication(
                "unexpected reply to hello".into(),
            )),
        }
    }

    /// The daemon's name and version, such as `gozlerd 0.4.0 (2026-10-22
    /// 07:09)`.
    pub fn server(&self) -> &str {
        &self.server
    }

    /// Asks for the daemon's state, with the folder links when they differ
    /// from the ones whose fingerprint is `links_held` ([`Request::Status`]).
    pub fn status(&mut self, links_held: Option<u64>) -> Result<DaemonStatus, ClientError> {
        self.send(&Request::Status { links_held })?;
        match self.next_response()? {
            Response::Status(status) => Ok(status),
            _ => Err(ClientError::Communication(
                "unexpected reply to status".into(),
            )),
        }
    }

    /// Runs a query and hands each results page to `page` as it arrives, so
    /// the caller shows the first rows while the daemon still sends the
    /// rest. Stops at the first error `page` returns. Returns what the
    /// daemon left out of the search.
    ///
    /// Fails with [`ClientError::Refused`] when the daemon refuses the query.
    pub fn query<E: From<ClientError>>(
        &mut self,
        request: SearchRequest,
        mut page: impl FnMut(QueryResults) -> Result<(), E>,
    ) -> Result<LeftOut, E> {
        self.rows(Request::Search(request), |_| {}, |results, _| page(results))
    }

    /// Sends `request`, whose reply is results pages, and hands them to
    /// `page` as [`Self::query`] does, each with the parts of the request
    /// that the daemon skipped, which arrive before the first page. A search
    /// for a result snapshot is answered first with its id, which goes to
    /// `made`. Returns what the daemon left out of the search.
    ///
    /// Fails with [`ClientError::Refused`] when the daemon refuses the
    /// request, with [`ProtoError::ResultSnapshotGone`] for a result snapshot
    /// it no longer keeps.
    ///
    /// [`ProtoError::ResultSnapshotGone`]: gozler_core::proto::ProtoError::ResultSnapshotGone
    pub fn rows<E: From<ClientError>>(
        &mut self,
        request: Request,
        mut made: impl FnMut(ResultSnapshotId),
        mut page: impl FnMut(QueryResults, &[String]) -> Result<(), E>,
    ) -> Result<LeftOut, E> {
        self.send(&request)?;
        let mut left_out = LeftOut::default();
        loop {
            match self.next_response()? {
                Response::Skipped { parts } => left_out.skipped = parts,
                Response::FoldersLeftOut(folders) => left_out.folders = folders,
                Response::ResultSnapshot { id, .. } => made(id),
                Response::Results(results) => {
                    let more = results.more;
                    page(results, &left_out.skipped)?;
                    if !more {
                        return Ok(left_out);
                    }
                }
                Response::Error { code, message } => {
                    return Err(ClientError::Refused { code, message }.into());
                }
                _ => {
                    return Err(ClientError::Communication(
                        "unexpected reply from the service".into(),
                    )
                    .into());
                }
            }
        }
    }

    /// Runs a search that asks for [`Returns::Totals`], with the failures of
    /// [`Self::query`], and returns the totals with what the daemon left out
    /// of the search.
    ///
    /// [`Returns::Totals`]: gozler_core::proto::Returns::Totals
    pub fn totals(
        &mut self,
        request: SearchRequest,
    ) -> Result<(QueryTotals, LeftOut), ClientError> {
        self.send(&Request::Search(request))?;
        let mut left_out = LeftOut::default();
        loop {
            match self.next_response()? {
                Response::Skipped { parts } => left_out.skipped = parts,
                Response::FoldersLeftOut(folders) => left_out.folders = folders,
                Response::Totals(totals) => return Ok((totals, left_out)),
                Response::Error { code, message } => {
                    return Err(ClientError::Refused { code, message });
                }
                _ => {
                    return Err(ClientError::Communication(
                        "unexpected reply from the service".into(),
                    ));
                }
            }
        }
    }

    /// Tells the daemon that an administrator saved the Include settings, so
    /// it reads and applies them.
    pub fn settings_saved(&mut self) -> Result<(), ClientError> {
        self.send(&Request::SettingsSaved)?;
        match self.next_response()? {
            Response::SettingsApplied => Ok(()),
            Response::Error { code, message } => Err(ClientError::Refused { code, message }),
            _ => Err(ClientError::Communication(
                "unexpected reply to settings saved".into(),
            )),
        }
    }

    /// How many entries the index would keep under `settings`.
    pub fn count_included(&mut self, settings: IndexSettings) -> Result<u64, ClientError> {
        self.send(&Request::CountIncluded(settings))?;
        match self.next_response()? {
            Response::IncludedCount { entries } => Ok(entries),
            Response::Error { code, message } => Err(ClientError::Refused { code, message }),
            _ => Err(ClientError::Communication(
                "unexpected reply to count included".into(),
            )),
        }
    }

    /// The lifetime health of each disk under a fixed volume
    /// ([`Request::DiskHealth`]).
    ///
    /// Fails with [`ClientError::Refused`] when the service cannot list the
    /// volumes, and with [`ProtoError::UnknownRequest`] in it from a service
    /// older than this request.
    pub fn disk_health(&mut self) -> Result<Vec<Disk>, ClientError> {
        self.send(&Request::DiskHealth)?;
        match self.next_response()? {
            Response::DiskHealth { disks } => Ok(disks),
            Response::Error { code, message } => Err(ClientError::Refused { code, message }),
            _ => Err(ClientError::Communication(
                "unexpected reply to disk health".into(),
            )),
        }
    }

    /// Which programs use the files and folders at the NT `paths` and what
    /// lies below them ([`Request::Holders`]). The caller keeps the request
    /// below 64 KiB, at up to 6 bytes for each UTF-16 unit.
    ///
    /// Fails with [`ClientError::Refused`] when the service cannot read who
    /// uses files, and with [`ProtoError::UnknownRequest`] in it from a
    /// service older than this request.
    pub fn holders(&mut self, paths: Vec<Vec<u16>>) -> Result<Holders, ClientError> {
        self.send(&Request::Holders(HoldersRequest { paths }))?;
        match self.next_response()? {
            Response::Holders(holders) => Ok(holders),
            Response::Error { code, message } => Err(ClientError::Refused { code, message }),
            _ => Err(ClientError::Communication(
                "unexpected reply to holders".into(),
            )),
        }
    }

    /// How the files of selected entries compare with the ones in the folder
    /// they would be copied into ([`Request::Compare`]): one answer for each
    /// entry of `request`, in its order, `None` for one that is not in the
    /// index or that the user may not see.
    ///
    /// Entries that do not fit in one request go in several, and the time
    /// limit covers them together: an entry it leaves no time for gets the
    /// default [`Compared`], which is unknown and not complete.
    ///
    /// Fails with [`ClientError::Refused`] when the service cannot read the
    /// request, and with [`ProtoError::UnknownRequest`] in it from a service
    /// older than this request.
    pub fn compare(
        &mut self,
        request: CompareRequest,
    ) -> Result<Vec<Option<Compared>>, ClientError> {
        let CompareRequest {
            volume,
            entries,
            into,
            limit_ms,
        } = request;
        let started = Instant::now();
        let mut compared = Vec::with_capacity(entries.len());
        for part in compare_parts(&entries) {
            let spent = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
            let left = limit_ms.saturating_sub(spent);
            if left == 0 && !compared.is_empty() {
                compared.resize(entries.len(), Some(Compared::default()));
                break;
            }
            self.send(&Request::Compare(CompareRequest {
                volume: volume.clone(),
                entries: part.to_vec(),
                into: into.clone(),
                limit_ms: left,
            }))?;
            match self.next_response()? {
                Response::Compared { entries } if entries.len() == part.len() => {
                    compared.extend(entries);
                }
                Response::Error { code, message } => {
                    return Err(ClientError::Refused { code, message });
                }
                _ => {
                    return Err(ClientError::Communication(
                        "unexpected reply to compare".into(),
                    ));
                }
            }
        }
        Ok(compared)
    }

    /// Hands each folder that the index vouches for in the tree of `request`
    /// to `folder` as it arrives ([`Request::Tree`]). A folder of the tree
    /// that never comes is one to list on the disk. A deadline of the cancel
    /// token holds only until the first folders arrive.
    ///
    /// Fails with [`ClientError::Refused`] when the service cannot tell who
    /// asks, and with [`ProtoError::UnknownRequest`] in it from a service
    /// older than this request. The folders that came before a failure hold.
    pub fn tree(
        &mut self,
        request: TreeRequest,
        mut folder: impl FnMut(TreeFolder),
    ) -> Result<(), ClientError> {
        self.send(&Request::Tree(request))?;
        loop {
            match self.next_response()? {
                Response::Tree(page) => {
                    self.cancel.until = None;
                    page.folders.into_iter().for_each(&mut folder);
                    if !page.more {
                        return Ok(());
                    }
                }
                Response::Error { code, message } => {
                    return Err(ClientError::Refused { code, message });
                }
                _ => {
                    return Err(ClientError::Communication(
                        "unexpected reply to tree".into(),
                    ));
                }
            }
        }
    }

    /// Sends a [`Request::Wear`] and waits for its reply. The service holds
    /// the request until it has something to warn about, so the wait has no
    /// deadline, and it checks the cancel token only every
    /// `HELD_CANCEL_CHECK`. A caller never waits for a cancelled call: it
    /// sends its next request on a new connection.
    ///
    /// Fails with [`ClientError::Cancelled`] when cancelled,
    /// [`ClientError::Lost`] when the service stops, and
    /// [`ClientError::Refused`] when it cannot read the request. After a
    /// failure the connection may still hold the request unanswered, so the
    /// caller drops it and sends the next request on a new one.
    pub fn wear(&mut self, request: WearRequest) -> Result<WearReply, ClientError> {
        self.send(&Request::Wear(request))?;
        match self.held_response()? {
            Response::Wear(reply) => Ok(reply),
            Response::Error { code, message } => Err(ClientError::Refused { code, message }),
            _ => Err(ClientError::Communication(
                "unexpected reply to wear".into(),
            )),
        }
    }

    /// Writes one request. It never waits for the daemon: a request is a few
    /// hundred bytes, or below 64 KiB for [`Request::Holders`] and
    /// [`Request::Compare`], and the pipe holds 64 KiB that the daemon has
    /// not read.
    fn send(&mut self, request: &Request) -> Result<(), ClientError> {
        // Every reply names only the folders it sent itself.
        self.names = ResultNames::default();
        let mut out = Vec::new();
        encode_request(request, &mut out);
        self.pipe
            .write_all(&out)
            .map_err(|e| ClientError::Communication(e.to_string()))
    }

    /// Reads the next framed response, which a wedged-but-alive daemon
    /// cannot delay past [`READ_DEADLINE`] of silence.
    fn next_response(&mut self) -> Result<Response, ClientError> {
        self.response(CANCEL_CHECK, Some(READ_DEADLINE))
    }

    /// Reads the next framed response of a request that the daemon holds,
    /// which has no deadline.
    fn held_response(&mut self) -> Result<Response, ClientError> {
        self.response(HELD_CANCEL_CHECK, None)
    }

    /// Reads the next framed response. The wait wakes the moment the
    /// daemon's bytes arrive ([`ClientPipe::read`]), checks the cancel token
    /// every `check`, and fails once the daemon has been silent for
    /// `silence`. A service that stops or disconnects the pipe is
    /// [`ClientError::Lost`].
    fn response(
        &mut self,
        check: Duration,
        silence: Option<Duration>,
    ) -> Result<Response, ClientError> {
        let mut deadline = silence.map(|silence| Instant::now() + silence);
        loop {
            if self.cancel.is_cancelled() {
                return Err(ClientError::Cancelled);
            }
            match self.decoder.next_frame() {
                Ok(Some(frame)) => {
                    return decode_response_frame(&frame, &mut self.names)
                        .map_err(|e| ClientError::Communication(e.to_string()));
                }
                Ok(None) => {}
                Err(e) => return Err(ClientError::Communication(e.to_string())),
            }
            match self.pipe.read(check) {
                Ok(Some([])) => return Err(ClientError::Lost),
                Ok(Some(bytes)) => {
                    self.decoder.feed(bytes);
                    deadline = silence.map(|silence| Instant::now() + silence);
                }
                Ok(None) => {
                    if deadline.is_some_and(|deadline| Instant::now() > deadline) {
                        return Err(ClientError::Communication(
                            "the service did not reply in time".into(),
                        ));
                    }
                }
                Err(e) => return Err(ClientError::Communication(e.to_string())),
            }
        }
    }
}

/// `entries` in parts of at most [`COMPARE_BYTES`].
fn compare_parts(entries: &[CompareEntry]) -> impl Iterator<Item = &[CompareEntry]> {
    // An entry's field names and file ID take 57 bytes with its comma, and a
    // UTF-16 unit at most 6.
    let bytes = |entry: &CompareEntry| 64 + 6 * entry.name.len();
    let mut rest = entries;
    std::iter::from_fn(move || {
        let mut taken = 0;
        let fits = rest.iter().take_while(|entry| {
            taken += bytes(entry);
            taken <= COMPARE_BYTES
        });
        // A name too long for any part goes alone; no file has one.
        let count = fits.count().max(1).min(rest.len());
        let (part, later) = rest.split_at(count);
        rest = later;
        (!part.is_empty()).then_some(part)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gozler_core::proto::{PageEnd, ResultsPage};
    use tokio::net::windows::named_pipe::ServerOptions;

    /// A pipe name that no other test or program uses.
    fn pipe_name(test: &str) -> String {
        format!(r"\\.\pipe\gozler-client-test-{test}-{}", std::process::id())
    }

    /// Connects to `pipe_name` with a token that is already cancelled, and
    /// returns the error, if any. The outcome shows whether the wait checked
    /// the token, because a wait that ignores it ends in another error.
    fn connect_cancelled(pipe_name: &str) -> Option<ClientError> {
        let cancel = CancelToken::default();
        cancel.cancel();
        Client::connect(pipe_name, false, cancel).err()
    }

    /// Every entry of a large selection is asked about once, in order, and
    /// no request outgrows the pipe's buffer. An entry lost between two parts
    /// would shift every later answer to another file.
    #[test]
    fn a_large_selection_is_asked_in_parts_that_fit_the_pipe() {
        use gozler_core::proto::Destination;
        use gozler_core::types::Frn;
        let entries: Vec<CompareEntry> = (0..5_000)
            .map(|number| CompareEntry {
                file_id: Frn(u128::MAX - number),
                name: vec![u16::MAX; 1 + number as usize % 255],
            })
            .collect();
        let parts: Vec<&[CompareEntry]> = compare_parts(&entries).collect();
        assert_eq!(parts.concat(), entries);
        for part in parts {
            let mut frame = Vec::new();
            let request = Request::Compare(CompareRequest {
                volume: r"\\?\Volume{00000000-0000-0000-0000-000000000000}\".into(),
                entries: part.to_vec(),
                into: Destination::New,
                limit_ms: u32::MAX,
            });
            encode_request(&request, &mut frame);
            assert!(frame.len() < 64 * 1024, "{} bytes", frame.len());
        }
        assert_eq!(compare_parts(&[]).count(), 0);
    }

    fn reactor() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
            .expect("a tokio runtime")
    }

    /// A daemon that accepts the connection and never answers the hello:
    /// without the token check, the client waits for [`READ_DEADLINE`].
    #[test]
    fn a_cancelled_request_stops_waiting_for_the_reply() {
        let runtime = reactor();
        let _reactor = runtime.enter();
        let name = pipe_name("silent");
        let _server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&name)
            .expect("the test pipe is created");
        let error = connect_cancelled(&name);
        assert!(matches!(error, Some(ClientError::Cancelled)), "{error:?}");
    }

    /// A pipe whose only instance another client holds answers every open
    /// with ERROR_PIPE_BUSY: without the token check, the client retries for
    /// about 500 ms and then fails with `Communication`.
    #[test]
    fn a_cancelled_connect_stops_retrying_a_busy_pipe() {
        let runtime = reactor();
        let _reactor = runtime.enter();
        let name = pipe_name("busy");
        let _server = ServerOptions::new()
            .first_pipe_instance(true)
            .max_instances(1)
            .create(&name)
            .expect("the test pipe is created");
        let _first = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&name)
            .expect("the first client takes the only instance");
        let error = connect_cancelled(&name);
        assert!(matches!(error, Some(ClientError::Cancelled)), "{error:?}");
    }

    /// A daemon whose results pages have all arrived before the caller
    /// cancels: without the token check ahead of the decoder, the client
    /// hands the caller every page already received, so a cancelled export
    /// keeps writing rows.
    #[test]
    fn a_cancelled_query_stops_at_pages_already_received() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_io()
            .build()
            .expect("a tokio runtime");
        let name = pipe_name("buffered");
        let mut server = {
            let _reactor = runtime.enter();
            ServerOptions::new()
                .first_pipe_instance(true)
                .create(&name)
                .expect("the test pipe is created")
        };
        runtime.spawn(async move {
            use tokio::io::AsyncWriteExt;
            server.connect().await.expect("the client connects");
            let mut replies = Vec::new();
            let hello = Response::Hello {
                proto: PROTO_VERSION,
                server: "test".into(),
                ready: true,
            };
            gozler_core::proto::encode_response_frame(&hello, &mut replies);
            for _ in 0..50 {
                replies.extend(ResultsPage::new(0, false, 0).finish(PageEnd {
                    total: 50,
                    more: true,
                    volumes_incomplete: false,
                }));
            }
            server
                .write_all(&replies)
                .await
                .expect("the replies are sent");
            std::future::pending::<()>().await;
        });

        let cancel = CancelToken::default();
        let mut client = Client::connect(&name, false, cancel.clone()).expect("connected");
        let request = SearchRequest {
            query: gozler_core::query::parse_query("x").expect("a valid query"),
            scope: None,
            more_scopes: Vec::new(),
            returns: gozler_core::proto::Returns::Totals,
            my_permissions: false,
        };
        let mut pages = 0;
        let result = client.query(request, |_| {
            pages += 1;
            cancel.cancel();
            Ok::<(), ClientError>(())
        });
        assert!(matches!(result, Err(ClientError::Cancelled)), "{result:?}");
        assert_eq!(pages, 1);
    }

    /// The service holds a wear request until it has something to warn
    /// about, so only the cancel token ends the wait. A wait that ignores it,
    /// or ends as another failure, would keep a thread and a connection of
    /// the service for each change of the limits, until a reply that may
    /// never come.
    #[test]
    fn a_held_wear_request_ends_when_cancelled() {
        use gozler_core::proto::RepeatsAfter;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_io()
            .build()
            .expect("a tokio runtime");
        let name = pipe_name("held");
        let mut server = {
            let _reactor = runtime.enter();
            ServerOptions::new()
                .first_pipe_instance(true)
                .create(&name)
                .expect("the test pipe is created")
        };
        let (read, wear_read) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            server.connect().await.expect("the client connects");
            let mut hello = Vec::new();
            let reply = Response::Hello {
                proto: PROTO_VERSION,
                server: "test".into(),
                ready: true,
            };
            gozler_core::proto::encode_response_frame(&reply, &mut hello);
            server.write_all(&hello).await.expect("the hello is sent");
            // The client's Hello, then its wear request.
            let mut frames = FrameDecoder::new(gozler_core::proto::MAX_CLIENT_FRAME);
            let mut buffer = [0; 4096];
            let mut count = 0;
            while count < 2 {
                let n = server.read(&mut buffer).await.expect("the client writes");
                if n == 0 {
                    // The client closed the pipe; the test reports its error.
                    return;
                }
                frames.feed(&buffer[..n]);
                while frames.next_frame().expect("a valid frame").is_some() {
                    count += 1;
                }
            }
            read.send(()).expect("the test waits for the wear request");
            // Holds every request, as the service holds a wear request.
            std::future::pending::<()>().await;
        });

        let cancel = CancelToken::default();
        let token = cancel.clone();
        let waiter = std::thread::spawn(move || {
            let mut client = Client::connect(&name, false, token)?;
            client.wear(WearRequest {
                after: RepeatsAfter { run: 0, number: 0 },
                copies: 4,
                limits: Default::default(),
            })
        });
        // A cancel during the connect would end it as `Cancelled` too, so
        // the cancel waits until the service has read the request, and the
        // thread waits only for the held reply. A thread that fails before
        // ends the wait too, so the assert shows its error.
        while wear_read.try_recv().is_err() && !waiter.is_finished() {
            std::thread::yield_now();
        }
        cancel.cancel();
        // Bounded, so a wait that ignores the token fails the test instead
        // of holding the run.
        let cancelled = Instant::now();
        while !waiter.is_finished() && cancelled.elapsed() < 10 * HELD_CANCEL_CHECK {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(waiter.is_finished(), "the held wait ignored its token");
        let result = waiter.join().expect("the waiting thread does not panic");
        assert!(matches!(result, Err(ClientError::Cancelled)), "{result:?}");
    }
}
