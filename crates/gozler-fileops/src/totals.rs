//! What gozlerd's index says of the selected folders: prepare's totals,
//! because the person never waits for a walk that counts (D5), and how the
//! files compare with the destination's. For a total
//! gozlerd answers for a folder only where its index holds everything the
//! disk holds below it: on a live volume, with every size known, and with
//! Include settings that keep every entry there. Anywhere else the operation
//! has no total.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gozler_core::proto::{CompareRequest, Compared, DaemonStatus, VolumeStatus};

use crate::identity::Identity;
use crate::operation::Total;

/// Where prepare reads the totals of the selected folders.
pub(crate) trait Index: Send + Sync {
    /// The items and bytes below each of `folders`, in their order, or
    /// `None` when gozlerd cannot answer exactly for one of them. Stops
    /// waiting for gozlerd once `cancel` is set.
    fn below(&self, folders: &[&Identity], cancel: &Arc<AtomicBool>) -> Option<Vec<Total>>;

    /// Where the largest files are: for each of `folders`, in their order,
    /// the paths of its files of at least `from` bytes, at most [`LARGEST`],
    /// the biggest first, each relative to its folder. A folder that gozlerd
    /// does not index has none. The copy reads them as a hint of which
    /// folders to list first, so a path that is out of date costs only
    /// order. Stops waiting for gozlerd once `cancel` is set. An index that
    /// is not gozlerd names no file.
    fn largest(&self, folders: &[&Identity], _from: u64, _cancel: &Arc<AtomicBool>) -> Largest {
        Largest::none(folders.len(), false)
    }

    /// How the entries of `request` compare with the folder they would go
    /// into, in their order, or `None` when gozlerd gives no answer, as one
    /// older than the request does not. Stops waiting for gozlerd once
    /// `cancel` is set. An index that is not gozlerd compares nothing.
    fn compare(
        &self,
        _request: CompareRequest,
        _cancel: &Arc<AtomicBool>,
    ) -> Option<Vec<Option<Compared>>> {
        None
    }
}

/// The most files that [`Index::largest`] names for a folder.
pub(crate) const LARGEST: u32 = 256;

/// What [`Index::largest`] found.
pub(crate) struct Largest {
    /// The paths for each folder.
    pub(crate) paths: Vec<Vec<Vec<u16>>>,
    /// Whether gozlerd gave no answer for some folder, which then has no
    /// path.
    pub(crate) failed: bool,
}

impl Largest {
    /// No path for any of `folders` folders.
    fn none(folders: usize, failed: bool) -> Largest {
        Largest {
            paths: vec![Vec::new(); folders],
            failed,
        }
    }
}

/// The search scope that names `folder` to gozlerd, or `None` when the
/// index may hold less than the disk below it: gozlerd does not index its
/// volume, or the Include settings leave entries out there.
fn scope(status: &DaemonStatus, folder: &Identity) -> Option<String> {
    let guid = String::from_utf16(folder.volume()).ok()?;
    let same_volume = |volume: &&VolumeStatus| {
        let path = volume.guid.trim_end_matches('\\');
        path.eq_ignore_ascii_case(&guid)
    };
    let volume = status.volumes.iter().find(same_volume)?;
    // A daemon before Include settings indexes every entry.
    if (status.include.as_ref())
        .is_some_and(|include| !include.rules_for(&volume.guid).keeps_everything())
    {
        return None;
    }
    let below = String::from_utf16(folder.below_volume()).ok()?;
    Some(format!("{}{below}", volume.mounted().display_prefix()))
}

#[cfg(windows)]
pub(crate) use gozlerd::{Counting, Gozlerd, entered, totals};

#[cfg(windows)]
mod gozlerd {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use gozler_client::{CancelToken, Client, ClientError};
    use gozler_core::proto::{CompareRequest, Compared, PIPE_NAME, Returns, Rows, SearchRequest};
    use gozler_core::query::{Clause, Kind, ParsedQuery, SizeRange, Term, Test};
    use gozler_core::types::{SortDir, SortKey, SortSpec};

    use super::{Index, LARGEST, Largest, scope};
    use crate::identity::Identity;
    use crate::listing::{BACKSLASH, is_folder};
    use crate::names::fold;
    use crate::operation::Total;
    use crate::receive::Selected;

    /// The installed gozlerd.
    pub(crate) struct Gozlerd;

    impl Index for Gozlerd {
        fn below(&self, folders: &[&Identity], cancel: &Arc<AtomicBool>) -> Option<Vec<Total>> {
            if folders.is_empty() {
                return Some(Vec::new());
            }
            let cancel = CancelToken::from(Arc::clone(cancel));
            let mut client = Client::connect(PIPE_NAME, true, cancel).ok()?;
            let status = client.status(None).ok()?;
            (folders.iter())
                .map(|folder| {
                    let request = SearchRequest {
                        query: ParsedQuery {
                            clauses: Vec::new(),
                            match_case: false,
                        },
                        scope: Some(scope(&status, folder)?),
                        more_scopes: Vec::new(),
                        returns: Returns::Totals,
                        my_permissions: false,
                    };
                    // A query with no clauses has no part to skip.
                    let (totals, _) = client.totals(request).ok()?;
                    let exact = !totals.volumes_incomplete && !totals.metadata_pending;
                    exact.then_some(Total {
                        items: totals.count,
                        bytes: totals.size,
                    })
                })
                .collect()
        }

        fn largest(&self, folders: &[&Identity], from: u64, cancel: &Arc<AtomicBool>) -> Largest {
            let cancel = CancelToken::from(Arc::clone(cancel));
            let mut client = match Client::connect(PIPE_NAME, true, cancel) {
                Ok(client) => client,
                // No service, or one that has no index yet, is a state that
                // the window reports elsewhere; it names no file, and the
                // copy has nothing to report about its lookup.
                Err(ClientError::NotRunning(_) | ClientError::NotReady) => {
                    return Largest::none(folders.len(), false);
                }
                Err(_) => return Largest::none(folders.len(), true),
            };
            let Ok(status) = client.status(None) else {
                return Largest::none(folders.len(), true);
            };
            let test = |test| Clause {
                terms: vec![Term {
                    negated: false,
                    test,
                }],
            };
            let query = ParsedQuery {
                clauses: vec![
                    test(Test::Kind(Kind::File)),
                    test(Test::Size(SizeRange {
                        min: from,
                        max: u64::MAX,
                    })),
                ],
                match_case: false,
            };
            let rows = Rows {
                sort: SortSpec {
                    key: SortKey::Size,
                    dir: SortDir::Desc,
                },
                offset: 0,
                limit: Some(LARGEST),
                wants: Vec::new(),
            };
            let mut failed = false;
            let paths = (folders.iter())
                .map(|folder| {
                    let Some(scope) = scope(&status, folder) else {
                        return Vec::new();
                    };
                    // Every path of the answer starts with the scope as gozlerd
                    // spells it, compared as Windows compares names.
                    let prefix = fold(&scope.encode_utf16().collect::<Vec<u16>>());
                    let request = SearchRequest {
                        query: query.clone(),
                        scope: Some(scope),
                        more_scopes: Vec::new(),
                        returns: Returns::Rows(rows.clone()),
                        my_permissions: false,
                    };
                    let mut found = Vec::new();
                    let paged = client.query(request, |page| {
                        for item in page.items {
                            let path = item
                                .path_u16
                                .unwrap_or_else(|| item.path.encode_utf16().collect());
                            if let Some(below) = path.get(prefix.len()..)
                                && fold(&path[..prefix.len()]) == prefix
                                && (prefix.last() == Some(&BACKSLASH)
                                    || below.first() == Some(&BACKSLASH))
                            {
                                let below = below.strip_prefix(&[BACKSLASH]).unwrap_or(below);
                                found.push(below.to_vec());
                            }
                        }
                        Ok::<(), ClientError>(())
                    });
                    // A folder whose search failed names no file, and the others
                    // still do.
                    if paged.is_err() {
                        failed = true;
                        return Vec::new();
                    }
                    found
                })
                .collect();
            Largest { paths, failed }
        }

        fn compare(
            &self,
            request: CompareRequest,
            cancel: &Arc<AtomicBool>,
        ) -> Option<Vec<Option<Compared>>> {
            let cancel = CancelToken::from(Arc::clone(cancel));
            let mut client = Client::connect(PIPE_NAME, true, cancel).ok()?;
            client.compare(request).ok()
        }
    }

    /// Whether the walks enter the entry, so gozlerd counts what is below it.
    pub(crate) fn entered(entry: &Selected) -> bool {
        is_folder(entry.tag.attributes, entry.tag.reparse_tag)
    }

    /// Each entry's total: the entry, and everything below a folder that
    /// the walks enter. `None` for each such folder when `index` cannot
    /// answer for all of them.
    pub(crate) fn totals(
        entries: &[&Selected],
        index: &dyn Index,
        cancel: &Arc<AtomicBool>,
    ) -> Vec<Option<Total>> {
        let folders: Vec<&Identity> = (entries.iter())
            .filter(|entry| entered(entry))
            .map(|entry| &entry.identity)
            .collect();
        let mut below = index.below(&folders, cancel).map(Vec::into_iter);
        (entries.iter())
            .map(|&entry| {
                if entered(entry) {
                    let below = below.as_mut()?.next().expect("one total for each folder");
                    Some(Total {
                        items: 1 + below.items,
                        bytes: below.bytes,
                    })
                } else {
                    // A link is copied or deleted as a link, without its
                    // target's bytes.
                    let bytes = if entry.folder() { 0 } else { entry.stat.size };
                    Some(Total { items: 1, bytes })
                }
            })
            .collect()
    }

    /// A delete's total, which gozlerd gives while the delete already runs,
    /// because a total that is only shown never delays the work.
    pub(crate) struct Counting {
        folders: Vec<Identity>,
        /// Each selected entry, and each one that no longer exists, which
        /// the run counts as deleted.
        selected: u64,
    }

    impl Counting {
        pub(crate) fn of(entries: &[Selected], missing: u64) -> Counting {
            Counting {
                folders: (entries.iter())
                    .filter(|entry| entered(entry))
                    .map(|entry| entry.identity.clone())
                    .collect(),
                selected: entries.len() as u64 + missing,
            }
        }

        /// The entries the delete covers. A delete copies no bytes, so its
        /// progress counts entries.
        pub(crate) fn total(&self, index: &dyn Index, cancel: &Arc<AtomicBool>) -> Option<Total> {
            let folders: Vec<&Identity> = self.folders.iter().collect();
            let below = index.below(&folders, cancel)?;
            Some(Total {
                items: self.selected + below.iter().map(|total| total.items).sum::<u64>(),
                bytes: 0,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use gozler_core::include::IndexSettings;
    use gozler_core::proto::{CallerSees, DaemonStatus, VolumeStatus};
    use gozler_core::types::VolumePhase;

    use super::scope;
    use crate::identity::Identity;

    fn identity(path: &str) -> Identity {
        Identity::new(path.encode_utf16().collect())
    }

    fn volume(guid: &str, mounts: &[&str]) -> VolumeStatus {
        VolumeStatus {
            guid: guid.to_string(),
            mounts: mounts.iter().map(ToString::to_string).collect(),
            phase: VolumePhase::Live,
            progress: None,
            entries: 0,
            generation: 0,
            metadata_pending: false,
            journal_max_bytes: None,
            placeholders_created: 0,
            orphans: None,
            delete_of_unknown: 0,
            stale_slots: 0,
            link_reconciles_dropped: 0,
            unread_links: None,
            unread_folders: 0,
            memory: None,
            writes: None,
        }
    }

    fn status(include: Option<IndexSettings>) -> DaemonStatus {
        DaemonStatus {
            volumes: vec![
                volume(r"\\?\Volume{c}\", &[r"C:\"]),
                volume(r"\\?\Volume{d}\", &[]),
            ],
            volumes_incomplete: false,
            process_working_set: 0,
            process_private_bytes: 0,
            allocator_committed: 0,
            result_snapshots_bytes: 0,
            index_pages: None,
            include,
            left_out: Vec::new(),
            caller_sees: CallerSees::EveryFile,
            links: None,
            ntfs_memory: None,
        }
    }

    /// The scope names a folder by its volume's mount, or by the GUID path
    /// of a volume without one, because gozlerd routes a scope by those
    /// prefixes; a wrong prefix finds no folder, and the total reads 0.
    #[test]
    fn a_folder_is_named_by_its_volume_mount() {
        let status = status(None);
        let scope = |path| scope(&status, &identity(path)).unwrap_or_default();
        assert_eq!(scope(r"\\?\Volume{c}\Users\ana"), r"C:\Users\ana");
        assert_eq!(scope(r"\\?\Volume{c}\"), r"C:\");
        assert_eq!(scope(r"\\?\Volume{d}\x"), r"\\?\Volume{d}\x");
        assert_eq!(scope(r"\\?\Volume{e}\x"), "");
    }

    /// Include settings that leave any entry out of a volume give no total
    /// there, because the index would count less than the folder holds.
    #[test]
    fn include_settings_that_leave_entries_out_give_no_total() {
        let users = identity(r"\\?\Volume{c}\Users");
        let hidden_left_out = IndexSettings {
            exclude_hidden: true,
            ..IndexSettings::default()
        };
        assert_eq!(scope(&status(Some(hidden_left_out)), &users), None);
        let every_entry = status(Some(IndexSettings::default()));
        assert_eq!(scope(&every_entry, &users).as_deref(), Some(r"C:\Users"));
    }
}
