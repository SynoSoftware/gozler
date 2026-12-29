//! gozler-winfs: the thin unsafe Win32 layer.
//!
//! Contract: this crate produces and consumes raw byte buffers, plain typed
//! structs, and opaque handles only. It never parses ioctl record payloads
//! (USN records, MFT enum output, file-layout entries): all interpretation
//! lives in `gozler-core`, where it is testable from fixtures on any OS. This
//! crate deliberately does NOT depend on `gozler-core` (enforced in CI), which
//! keeps the boundary honest in both directions.
//!
//! On non-Windows targets the crate compiles to nothing, so `cargo test
//! --workspace` stays green everywhere.

#[cfg(windows)]
mod error;
#[cfg(windows)]
mod ioctl;
#[cfg(windows)]
mod util;

#[cfg(windows)]
mod administrator;
#[cfg(windows)]
mod cache;
#[cfg(windows)]
mod caller;
#[cfg(windows)]
mod cancel_io;
#[cfg(windows)]
mod client_pipe;
#[cfg(windows)]
mod clock;
#[cfg(windows)]
mod console;
#[cfg(windows)]
mod copy;
#[cfg(windows)]
mod device_notify;
#[cfg(windows)]
mod elevation;
#[cfg(windows)]
mod entry;
#[cfg(windows)]
mod file_id;
#[cfg(windows)]
mod file_layout;
#[cfg(windows)]
mod file_stat;
#[cfg(windows)]
mod holders;
#[cfg(windows)]
mod journal;
#[cfg(windows)]
mod links;
#[cfg(windows)]
mod locale;
#[cfg(windows)]
mod locked;
#[cfg(windows)]
mod mapped;
#[cfg(windows)]
mod pages;
#[cfg(windows)]
mod pipe_client;
#[cfg(windows)]
mod pipe_sd;
#[cfg(windows)]
mod pipe_trust;
#[cfg(windows)]
mod pool;
#[cfg(windows)]
mod processes;
#[cfg(windows)]
mod programs;
#[cfg(windows)]
mod registry;
#[cfg(windows)]
mod ring;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod storage;
#[cfg(windows)]
pub mod threads;
#[cfg(windows)]
mod time_zone;
#[cfg(windows)]
mod volume;
#[cfg(windows)]
mod watch;
#[cfg(windows)]
mod working_set;

#[cfg(windows)]
pub use error::WinError;

#[cfg(windows)]
pub use administrator::{
    HeldFolder, has_ended, own_new_files, refuse_new_links, serves_this_program,
};
#[cfg(windows)]
pub use cache::empty_standby_list;
#[cfg(windows)]
pub use caller::{ClientToken, Sid, account_name, account_sid, pipe_client_token};
#[cfg(windows)]
pub use cancel_io::{ThreadIoHandle, cancel_synchronous_io, current_thread_io_handle};
#[cfg(windows)]
pub use client_pipe::{ClientPipe, Listener, wait_for_pipe};
#[cfg(windows)]
pub use clock::{
    ProcessorTime, awake_time, own_process_cycles, process_cycles, processor_time, program_linked,
    system_time, thread_cycles,
};
#[cfg(windows)]
pub use console::{console_width, enable_console_color};
#[cfg(windows)]
pub use device_notify::{DeviceEvent, DeviceNotification};
#[cfg(windows)]
pub use locale::first_day_of_week;
#[cfg(windows)]
pub use locked::{Held, LockedPages, lock_program};
#[cfg(windows)]
pub use mapped::mapped_share;
#[cfg(windows)]
pub use pages::{PAGE_BYTES, PAGES_ALIGN, decommit_tail, map_pages, unmap_pages};
#[cfg(windows)]
pub use time_zone::local_time_zone;
#[cfg(windows)]
pub use working_set::{SelfMemory, pin_working_set, self_memory};

#[cfg(windows)]
pub use elevation::{
    enable_debug_privilege, enable_desktop_privileges, enable_volume_privileges, is_elevated,
};

#[cfg(windows)]
pub use volume::{
    ERROR_ACCESS_DENIED, VolumeHandle, VolumeInfo, enumerate_volumes, mft_records, open_volume,
    volume_total_bytes,
};

#[cfg(windows)]
pub use journal::{
    ERROR_JOURNAL_DELETE_IN_PROGRESS, ERROR_JOURNAL_ENTRY_DELETED, ERROR_JOURNAL_NOT_ACTIVE,
    JournalInfo, JournalQuery, JournalRecords, create_usn_journal, enum_usn_data,
    query_usn_journal, read_usn_journal,
};

#[cfg(windows)]
pub use copy::{
    CopyAction, CopyOptions, CopySource, CopyState, Existing, allocated_size, copy_file,
    create_folder, create_symlink, free_space, path_attributes, rename, set_path_attributes,
};

#[cfg(windows)]
pub use ring::{
    AlignedBuffer, BackupReader, BackupWriter, BasicInfo, Completion, IoRing, RingOpen, RingWaker,
    cluster_size, create_ring_destination, open_ring_destination, open_ring_source,
};

#[cfg(windows)]
pub use storage::{
    DiskPerformance, StorageDevice, VolumeStorage, disk_descriptor, disk_performance,
    disk_seek_penalty, host_volume, nvme_health_log, volume_storage, windows_build,
};

#[cfg(windows)]
pub use entry::{
    Access, AttributeTag, Entry, EntryStat, FileIdentity, Reparse, hold_entry, open_entry,
};

#[cfg(windows)]
pub use file_id::{
    Folder, RawFolderSecurity, open_folder, read_descriptor_at, read_folder_descriptor,
    read_folder_security, read_reparse_point, root_folder_id,
};

#[cfg(windows)]
pub use watch::{FolderWatch, Signal, WatchEvent, WatchRelease, watch_folder};

#[cfg(windows)]
pub use file_layout::query_file_layout;

#[cfg(windows)]
pub use links::{Links, file_links};

#[cfg(windows)]
pub use file_stat::{FileStat, stat_file};

#[cfg(windows)]
pub use pipe_client::{pipe_client_user, random_u128};

#[cfg(windows)]
pub use pipe_sd::{PipeSecurity, build_pipe_security};

#[cfg(windows)]
pub use pipe_trust::pipe_server_is_trusted;

#[cfg(windows)]
pub use pool::pool_tags;

#[cfg(windows)]
pub use holders::{
    Also, Asked, MappedFile, OpenHandle, OpenHandles, Wanted, close_handle, fold_path, handles_to,
    mapped_files, open_handles, program_path, still_open,
};

#[cfg(windows)]
pub use processes::{ProcessWrites, own_process_calls, process_writes};

#[cfg(windows)]
pub use programs::{ProgramFacts, end_program, program_facts};

#[cfg(windows)]
pub use registry::{machine_string, machine_strings, set_machine_strings};

#[cfg(windows)]
pub use service::{
    RunningService, ServiceState, may_stop_service, running_services, service_program,
    service_state, stop_service,
};
