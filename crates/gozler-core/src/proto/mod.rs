//! Wire protocol: request/response types + sans-io frame codec.
//!
//! Shared verbatim by the tokio daemon and the blocking CLI. Nothing here
//! does I/O. The wire format is a 4-byte LE length prefix followed by a
//! payload. Client→server payloads are JSON ([`Request`]). Server→client
//! payloads are `[tag: u8][body]`: JSON for control [`Response`]s, and the
//! compact binary encodings of [`binary`] for results pages and of [`tree`]
//! for the folders of a tree.
//!
//! - [`types`]: serde payload types and protocol constants.
//! - [`frame`]: [`encode_frame`] / [`FrameDecoder`], the request encoder and
//!   the tagged response frames.
//! - [`decode`]: [`decode_request`], which reads what it can of a newer
//!   client's request.

pub mod binary;
pub mod decode;
pub mod frame;
pub mod tree;
pub mod types;

pub use binary::{
    PageEnd, PageItem, RESP_TAG_JSON, RESP_TAG_RESULTS, RESP_TAG_TREE, ResultsPage, SentFolders,
    decode_results_payload, encode_page, encode_snapshot_page,
};
pub use decode::{DecodeError, Decoded, decode_request, typed_parts};
pub use frame::{
    FrameDecoder, FrameError, RespFrameError, decode_response_frame, encode_frame, encode_request,
    encode_response_frame,
};
pub use tree::{TreeEntry, TreeFolder, TreePage, decode_tree_payload};
pub use types::{
    Alarm, Alarmed, CallerSees, ClassTotals, CompareEntry, CompareRequest, Compared, DaemonStatus,
    Destination, Disk, FileIdentity, Holders, HoldersRequest, IndexPages, ItemWrites,
    LeftOutVolume, MAX_CLIENT_FRAME, MAX_SERVER_FRAME, MemPair, OLDEST_PROTO_VERSION, OpenIn,
    PAGE_ROWS, PIPE_NAME, PROTO_VERSION, ProtoError, QueryResults, QueryTotals, RepeatingFolder,
    RepeatsAfter, Request, Response, ResultItem, ResultSnapshotId, Returns, Rows, SERVICE_NAME,
    SearchRequest, SnapshotRowsRequest, SortSnapshotRequest, Standing, TreeRequest, Unread,
    UsedFile, VolumeMemory, VolumeStatus, Want, WearLimits, WearReply, WearRequest, Writer,
    Writers, WritesStatus,
};
