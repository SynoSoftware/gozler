//! `FSCTL_QUERY_FILE_LAYOUT` output-buffer parsing (pure bytes).
//!
//! The bootstrap's source: one bulk ioctl pass over a volume yields, per
//! file, its attributes, size, last-write time, and every hard-link name. The
//! MFT enumeration (`usn`) pass carries attributes and one name and parent per
//! record, but neither size nor last-write time, so the bootstrap runs it only
//! to name the files a stopped FILE_LAYOUT pass did not reach.
//! [`walk_layout_buffer`] turns one raw output buffer into structured
//! [`LayoutFile`] entries; the daemon pages the ioctl and feeds each buffer in
//! turn.
//!
//! ReFS has no MFT and no file layout, so its bootstrap walks the folders
//! instead, and [`walk_listing_buffer`] turns one folder listing into the
//! same [`LayoutFile`] entries, one name each.
//!
//! The journal does not say which names a file has after a hard link came or
//! went, so the daemon asks the file, and [`walk_links_buffer`] reads the
//! answer.
//!
//! `gozler-fileops` lists folders on any file system, FAT included, and
//! [`walk_full_listing_buffer`] turns its listings into [`FolderEntry`]s,
//! and its ring reads `BackupRead`'s stream headers with
//! [`parse_backup_header`]. The window's panels follow their folders with
//! `ReadDirectoryChangesW`, whose changes [`walk_notify_buffer`] reads.
//!
//! All parsing is little-endian [`zerocopy`] views over `&[u8]` with no
//! `unsafe`; the Win32 layer only ever hands this module raw bytes.

mod backup;
mod links;
mod listing;
mod notify;
mod parse;

pub use backup::{
    BACKUP_HEADER_LEN, BackupHeaderError, BackupStream, BackupStreamHeader, parse_backup_header,
};
pub use links::walk_links_buffer;
pub use listing::{FolderEntry, walk_full_listing_buffer, walk_listing_buffer};
pub use notify::{Notified, NotifyAction, walk_notify_buffer};

pub use parse::{
    FILE_LAYOUT_NAME_ENTRY_DOS, FILE_LAYOUT_NAME_ENTRY_PRIMARY,
    QUERY_FILE_LAYOUT_INCLUDE_EXTRA_INFO, QUERY_FILE_LAYOUT_INCLUDE_NAMES,
    QUERY_FILE_LAYOUT_INCLUDE_STREAMS,
    QUERY_FILE_LAYOUT_INCLUDE_STREAMS_WITH_NO_CLUSTERS_ALLOCATED, QUERY_FILE_LAYOUT_RESTART,
    QUERY_FILE_LAYOUT_SINGLE_INSTANCED, RECOMMENDED_LAYOUT_FLAGS,
};
pub use parse::{LayoutFile, LayoutName, LayoutSecurity, LayoutWalkError, walk_layout_buffer};

#[cfg(test)]
pub mod fixtures;
