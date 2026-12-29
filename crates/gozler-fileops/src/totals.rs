//! What gozlerd's index says of the selected folders: prepare's totals,
//! because the person never waits for a walk that counts (D5), how the
//! files compare with the destination's, and what a synchronization need not
//! list on the disk. For a total gozlerd answers for a folder only where its
//! index holds everything the disk holds below it: on a live volume, with
//! every size known, and with Include settings that keep every entry there.
//! Anywhere else the operation has no total.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use gozler_core::proto::{
    CompareRequest, Compared, DaemonStatus, QueryResults, Returns, Rows, SearchRequest, TreeFolder,
    TreeRequest, VolumeStatus, Want,
};
use gozler_core::query::{Clause, Kind, ParsedQuery, Term, Test};
use gozler_core::types::SortSpec;

use crate::identity::Identity;
use crate::operation::Total;

/// Where prepare reads the totals of the selected folders.
pub(crate) trait Index: Send + Sync {
    /// The items and bytes below each of `folders`, in their order, without
    /// what its links lead to. `None` for a folder for which gozlerd cannot
    /// answer exactly, and for the root of a volume. Stops waiting for
    /// gozlerd once `cancel` is set, and at `until`.
    fn below(
        &self,
        folders: &[&Identity],
        cancel: &Arc<AtomicBool>,
        until: Option<Instant>,
    ) -> Vec<Option<Total>>;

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
    /// `cancel` is set, and at `until`. An index that is not gozlerd compares
    /// nothing.
    fn compare(
        &self,
        _request: CompareRequest,
        _cancel: &Arc<AtomicBool>,
        _until: Option<Instant>,
    ) -> Option<Vec<Option<Compared>>> {
        None
    }

    /// Hands `folder` each folder in the tree of `request` that gozlerd
    /// vouches for, as it comes. The caller lists every other folder of the
    /// tree itself. Returns whether gozlerd gave all of them. Stops waiting for
    /// it once `cancel` is set, and at `until` when no folder came by then. An
    /// index that is not gozlerd vouches for none.
    fn tree(
        &self,
        _request: TreeRequest,
        _cancel: &Arc<AtomicBool>,
        _until: Option<Instant>,
        _folder: &mut dyn FnMut(TreeFolder),
    ) -> bool {
        false
    }
}

/// How long an operation does nothing but wait for gozlerd, which answers in
/// milliseconds unless the PC is busy. The work starts without a later answer.
pub(crate) const PATIENCE: Duration = Duration::from_millis(50);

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

/// The most folders that [`subfolders`] names. gozlerd tests every folder in
/// the parent against each name, and refuses a query with too many terms.
const NAMED: usize = 32;

/// Asks for the folders directly in `parent`, each with the sums that the
/// index keeps for it, so that the answer holds at least `folders`, given by
/// their full paths. A few are named, because the parent can hold many more. A
/// totals search would also count the folders that the links below it lead to,
/// and a copy makes a link a link.
fn subfolders(parent: String, folders: &[&str]) -> SearchRequest {
    let term = |test| Term {
        negated: false,
        test,
    };
    // gozlerd reads only the children of a `parent:` that is alone in its
    // clause.
    let mut clauses = vec![
        Clause {
            terms: vec![term(Test::Parent(parent.clone()))],
        },
        Clause {
            terms: vec![term(Test::Kind(Kind::Folder))],
        },
    ];
    if folders.len() <= NAMED {
        let names = folders.iter().filter_map(|path| path.rsplit('\\').next());
        clauses.push(Clause {
            terms: names
                .map(|name| term(Test::NameWildcard(name.to_owned())))
                .collect(),
        });
    }
    SearchRequest {
        query: ParsedQuery {
            clauses,
            match_case: false,
        },
        scope: Some(parent),
        more_scopes: Vec::new(),
        returns: Returns::Rows(Rows {
            sort: SortSpec::default(),
            offset: 0,
            limit: None,
            wants: vec![Want::Size, Want::Counts],
        }),
        my_permissions: false,
    }
}

/// The path of each folder in a `page` of the answer to [`subfolders`], and
/// what is below it. None while the index does not hold everything.
fn sums(page: QueryResults) -> impl Iterator<Item = (String, Total)> {
    let exact = !page.volumes_incomplete && !page.metadata_pending;
    (page.items.into_iter())
        .filter(move |_| exact)
        .filter_map(|folder| {
            let counts = folder.counts?;
            let total = Total {
                items: u64::from(counts.files) + u64::from(counts.folders),
                bytes: folder.size?,
            };
            Some((folder.path, total))
        })
}

#[cfg(windows)]
pub(crate) use gozlerd::{Counting, Gozlerd, entered, totals};

#[cfg(windows)]
mod gozlerd {
    use std::collections::{BTreeMap, HashMap};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    use gozler_client::{CancelToken, Client, ClientError};
    use gozler_core::proto::{
        CompareRequest, Compared, PIPE_NAME, Returns, Rows, SearchRequest, TreeFolder, TreeRequest,
    };
    use gozler_core::query::{Clause, Kind, ParsedQuery, SizeRange, Term, Test};
    use gozler_core::types::{SortDir, SortKey, SortSpec};

    use super::{Index, LARGEST, Largest, scope, subfolders, sums};
    use crate::identity::Identity;
    use crate::listing::{BACKSLASH, is_folder};
    use crate::names::fold;
    use crate::operation::Total;
    use crate::receive::Selected;

    /// The installed gozlerd.
    pub(crate) struct Gozlerd;

    impl Index for Gozlerd {
        fn below(
            &self,
            folders: &[&Identity],
            cancel: &Arc<AtomicBool>,
            until: Option<Instant>,
        ) -> Vec<Option<Total>> {
            let mut totals = vec![None; folders.len()];
            // Prepare waits for the answer, which takes gozlerd longer than a
            // share takes to open a folder.
            if !folders.iter().any(|folder| folder.is_local()) {
                return totals;
            }
            let cancel = token(cancel, until);
            let Ok(mut client) = Client::connect(PIPE_NAME, true, cancel) else {
                return totals;
            };
            let Ok(status) = client.status(None) else {
                return totals;
            };
            // Most selections are in one folder, and one request answers for
            // all folders in it.
            let mut parents: BTreeMap<String, HashMap<String, usize>> = BTreeMap::new();
            for (at, folder) in folders.iter().enumerate() {
                if let Some(parent) = folder.parent()
                    && let Some(parent) = scope(&status, &parent)
                    && let Some(path) = scope(&status, folder)
                {
                    parents.entry(parent).or_default().insert(path, at);
                }
            }
            for (parent, places) in parents {
                let selected: Vec<&str> = places.keys().map(String::as_str).collect();
                // A request that fails leaves its folders without a total,
                // and the others still get theirs.
                let _ = client.query(subfolders(parent, &selected), |page| {
                    for (path, total) in sums(page) {
                        if let Some(&at) = places.get(&path) {
                            totals[at] = Some(total);
                        }
                    }
                    Ok::<(), ClientError>(())
                });
            }
            totals
        }

        fn largest(&self, folders: &[&Identity], from: u64, cancel: &Arc<AtomicBool>) -> Largest {
            if !folders.iter().any(|folder| folder.is_local()) {
                return Largest::none(folders.len(), false);
            }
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
            until: Option<Instant>,
        ) -> Option<Vec<Option<Compared>>> {
            let cancel = token(cancel, until);
            let mut client = Client::connect(PIPE_NAME, true, cancel).ok()?;
            client.compare(request).ok()
        }

        fn tree(
            &self,
            request: TreeRequest,
            cancel: &Arc<AtomicBool>,
            until: Option<Instant>,
            folder: &mut dyn FnMut(TreeFolder),
        ) -> bool {
            // A failure ends the answer early, as the end of the reading does,
            // and the disk has the other folders.
            Client::connect(PIPE_NAME, true, token(cancel, until))
                .is_ok_and(|mut client| client.tree(request, folder).is_ok())
        }
    }

    fn token(cancel: &Arc<AtomicBool>, until: Option<Instant>) -> CancelToken {
        let token = CancelToken::from(Arc::clone(cancel));
        match until {
            Some(until) => token.until(until),
            None => token,
        }
    }

    /// Whether the walks enter the entry, so gozlerd counts what is below it.
    pub(crate) fn entered(entry: &Selected) -> bool {
        is_folder(entry.tag.attributes, entry.tag.reparse_tag)
    }

    /// Each entry's total: the entry, and everything below a folder that
    /// the walks enter. `None` for such a folder when `index` cannot answer
    /// for it before `until`.
    pub(crate) fn totals(
        entries: &[&Selected],
        index: &dyn Index,
        cancel: &Arc<AtomicBool>,
        until: Instant,
    ) -> Vec<Option<Total>> {
        let folders: Vec<&Identity> = (entries.iter())
            .filter(|entry| entered(entry))
            .map(|entry| &entry.identity)
            .collect();
        let mut below = index.below(&folders, cancel, Some(until)).into_iter();
        (entries.iter())
            .map(|&entry| {
                if entered(entry) {
                    let below = below.next().expect("one answer for each folder")?;
                    Some(Total {
                        items: 1 + below.items,
                        bytes: below.bytes,
                    })
                } else {
                    let bytes = own_bytes(entry);
                    Some(Total { items: 1, bytes })
                }
            })
            .collect()
    }

    /// The bytes of an entry that the walks do not enter. A link is copied or
    /// deleted as a link, without its target's bytes.
    fn own_bytes(entry: &Selected) -> u64 {
        if entry.folder() { 0 } else { entry.stat.size }
    }

    /// The total of an operation, which gozlerd gives while the operation
    /// already runs, because a total that is only shown never delays the work.
    pub(crate) struct Counting {
        folders: Vec<Identity>,
        /// The selected entries, and the bytes of those that are not entered.
        selected: Total,
        /// Not for a delete, whose progress counts entries.
        counts_bytes: bool,
    }

    impl Counting {
        /// Of a delete of `entries`. The run counts each of the `missing`,
        /// selected entries that no longer exist, as deleted.
        pub(crate) fn of_delete(entries: &[Selected], missing: u64) -> Counting {
            Counting {
                counts_bytes: false,
                ..Counting::of_transfer(entries.iter(), missing)
            }
        }

        /// Of a copy or a move that copies `entries`, and renames, or finds
        /// gone, `others`.
        pub(crate) fn of_transfer<'a>(
            entries: impl Iterator<Item = &'a Selected>,
            others: u64,
        ) -> Counting {
            let mut counting = Counting {
                folders: Vec::new(),
                selected: Total {
                    items: others,
                    bytes: 0,
                },
                counts_bytes: true,
            };
            for entry in entries {
                counting.selected.items += 1;
                if entered(entry) {
                    counting.folders.push(entry.identity.clone());
                } else {
                    counting.selected.bytes += own_bytes(entry);
                }
            }
            counting
        }

        pub(crate) fn total(&self, index: &dyn Index, cancel: &Arc<AtomicBool>) -> Option<Total> {
            let folders: Vec<&Identity> = self.folders.iter().collect();
            let below = index.below(&folders, cancel, None);
            let below = below.into_iter().sum::<Option<Total>>()?;
            let bytes = self.selected.bytes + below.bytes;
            Some(Total {
                items: self.selected.items + below.items,
                bytes: if self.counts_bytes { bytes } else { 0 },
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use gozler_core::include::IndexSettings;
    use gozler_core::index::{NTFS_ROOT_FRN, VolumeIndex};
    use gozler_core::links::{FolderLink, Links};
    use gozler_core::proto::{
        CallerSees, DaemonStatus, Response, Returns, SentFolders, VolumeStatus,
        decode_response_frame, encode_page,
    };
    use gozler_core::query::{
        CompiledQuery, HeldVolume, IndexedVolume, ResultNames, ResultRows, Viewer,
    };
    use gozler_core::scope::VolumeMounts;
    use gozler_core::types::{Frn, VolumePhase};
    use gozler_core::usn::ParsedUsnRecord;
    use gozler_core::usn::record::{FILE_ATTRIBUTE_DIRECTORY, USN_REASON_FILE_CREATE};

    use super::{scope, subfolders, sums};
    use crate::identity::Identity;
    use crate::operation::Total;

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

    /// An index of `C:` that holds everything.
    struct Whole<'v>(&'v VolumeIndex, &'v [String]);

    impl IndexedVolume for Whole<'_> {
        type Index<'a>
            = &'a VolumeIndex
        where
            Self: 'a;

        fn read(&self) -> HeldVolume<&VolumeIndex> {
            HeldVolume {
                index: self.0,
                complete: true,
                metadata_pending: false,
            }
        }

        fn mounts(&self) -> VolumeMounts<'_> {
            VolumeMounts {
                mounts: self.1,
                guid: "",
            }
        }
    }

    /// A copy makes a link a link. When the total counts what the link leads
    /// to, the progress bar never reaches its end, and a copy that fits is
    /// refused. A folder beside the selected one stays out of the answer, which
    /// would otherwise hold every folder there.
    #[test]
    fn a_total_counts_a_folder_link_and_not_what_it_leads_to() {
        let frn = |n: u64| Frn::ntfs(n, 1);
        let mut index = VolumeIndex::new(NTFS_ROOT_FRN);
        for (n, parent, name, size) in [
            (100, NTFS_ROOT_FRN, "work", None),
            (101, frn(100), "tree", None),
            (102, frn(101), "link", None),
            (103, NTFS_ROOT_FRN, "far", None),
            (104, frn(100), "beside", None),
            (200, frn(101), "a.txt", Some(5)),
            (201, frn(103), "b.txt", Some(1000)),
        ] {
            index.insert_enum(&ParsedUsnRecord {
                frn: frn(n),
                parent_frn: parent,
                reason: USN_REASON_FILE_CREATE,
                attributes: size.map_or(FILE_ATTRIBUTE_DIRECTORY, |_| 0),
                name: name.as_bytes().to_vec(),
                time: 0,
            });
            if let Some(size) = size {
                index.set_stat(frn(n), size, 0);
            }
        }
        index.compute_folder_sizes();
        let links = Links::new(vec![FolderLink {
            link: r"C:\work\tree\link".to_owned(),
            target: r"C:\far".to_owned(),
        }]);

        let folder = r"C:\work";
        let request = subfolders(folder.to_owned(), &[r"C:\work\tree"]);
        let Returns::Rows(wanted) = &request.returns else {
            panic!("rows")
        };
        let query = CompiledQuery::with_links(&request.query, &links, &[folder], &[]);
        let query = query.expect("compiles");
        let mounts = [r"C:\".to_owned()];
        let mut rows = ResultRows::search(
            vec![Whole(&index, &mounts)],
            &query,
            &[folder],
            wanted.spec(),
            Viewer::Everything,
            &AtomicBool::new(false),
        )
        .expect("the folder is on the volume");
        let (frame, more) = encode_page(
            &mut rows,
            &wanted.wants,
            &mut SentFolders::default(),
            Vec::new(),
        );
        assert!(!more);
        // The payload follows its length.
        let page = decode_response_frame(&frame[4..], &mut ResultNames::default());
        let Ok(Response::Results(page)) = page else {
            panic!("results")
        };
        let found: Vec<(String, Total)> = sums(page).collect();
        let total = Total { items: 2, bytes: 5 };
        assert_eq!(found, [(r"C:\work\tree".to_owned(), total)]);
    }

    /// gozlerd refuses a query with a name for each of 300 selected folders,
    /// and every one of them would lose its total.
    #[test]
    fn a_large_selection_still_makes_a_query_that_gozlerd_accepts() {
        let folders = vec![r"C:\work\tree"; 300];
        let request = subfolders(r"C:\work".to_owned(), &folders);
        assert!(CompiledQuery::new(&request.query).is_ok());
    }
}
