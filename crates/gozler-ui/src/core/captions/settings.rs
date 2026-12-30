use super::status::{JobCaption, StatusWidest, fix_status};
use super::{CaptionTable, DialogItem, MessageButton, failure_text};
use crate::core::fetch::{Beside, DaemonFailure, Local, ProgramFile};
use crate::core::glyph::{Cell, Glyph, Icon, Tone};
use crate::core::ids::ControlId;
use crate::core::include::{AfterOk, IncludeDrive, indexed_entries};
use crate::core::model::{Job, Model};
use crate::core::results::{Fix, ListButton};
use crate::core::settings::{ADMINISTRATORS, ItemVisibility, SettingsPage};
use crate::core::text::{self, Numbers, Strings};
use gozler_client::NotRunning;
use gozler_core::include::IndexSettings;
use gozler_core::index::CREATED_ENTRY_BYTES;
use gozler_core::proto::{CallerSees, DaemonStatus, Disk, VolumeStatus};
use gozler_core::types::{IndexProgress, VolumePhase};

/// The titles of the Settings pages' groups, which show in semibold.
pub(crate) const SETTINGS_GROUPS: &[ControlId] = &[
    ControlId::GeneralDisplay,
    ControlId::GeneralShow,
    ControlId::GeneralFormats,
    ControlId::GeneralStarting,
    ControlId::GeneralClosing,
    ControlId::SearchBoxGroup,
    ControlId::SearchSelectGroup,
    ControlId::SearchOpenGroup,
    ControlId::FilesCopyGroup,
    ControlId::FilesProgramsGroup,
    ControlId::FilesSelectGroup,
    ControlId::ContextMenuItemGroup,
    ControlId::KeyboardShowGroup,
    ControlId::KeyboardCommandsGroup,
    ControlId::KeyboardKeysLabel,
    ControlId::SsdWearWarnGroup,
    ControlId::SsdWearDisksGroup,
    ControlId::IndexDrivesGroup,
    ControlId::IndexLeaveOutGroup,
    ControlId::IndexAlsoGroup,
    ControlId::ServiceProgramsGroup,
    ControlId::VisibilityGroup,
];

/// The notes of the Settings pages, whose text is muted.
pub(crate) const SETTINGS_NOTES: &[ControlId] = &[
    ControlId::FilesPolicyNote,
    ControlId::KeyboardShortcutHint,
    ControlId::IndexAdminNote,
    ControlId::IndexAnswerNote,
    ControlId::IndexDatesCreatedNote,
    ControlId::ServiceAnswerNote,
    ControlId::VisibilityAdminNote,
    ControlId::VisibilityAnswerNote,
    ControlId::VisibilityNote,
];

/// The icons of a state, on Settings > Index, Service and Visibility.
const GOOD: Icon = (Glyph::Completed, Tone::Good);
const CAUTION: Icon = (Glyph::Warning, Tone::Caution);
const BAD: Icon = (Glyph::Error, Tone::Critical);
const CHANGING: Icon = (Glyph::Sync, Tone::Plain);
const NEUTRAL: Icon = (Glyph::Info, Tone::Muted);
/// Every icon of a state.
pub(crate) const STATE_ICONS: &[Icon] = &[GOOD, CAUTION, BAD, CHANGING, NEUTRAL];

const AS_ADMINISTRATOR: Icon = (Glyph::Shield, Tone::Plain);
/// Every icon of an account's condition.
pub(crate) const CONDITION_ICONS: &[Icon] = &[AS_ADMINISTRATOR];

/// Every icon of a context menu item's visibility.
pub(crate) const VISIBILITY_ICONS: &[Icon] = &[
    visibility_icon(ItemVisibility::Shown),
    visibility_icon(ItemVisibility::WithShift),
    visibility_icon(ItemVisibility::Hidden),
];

const fn visibility_icon(visibility: ItemVisibility) -> Icon {
    match visibility {
        ItemVisibility::Shown => (Glyph::View, Tone::Plain),
        ItemVisibility::WithShift => (Glyph::UpArrowShiftKey, Tone::Plain),
        ItemVisibility::Hidden => (Glyph::Cancel, Tone::Muted),
    }
}

/// How Settings > Context menu's list shows `visibility`, in the words of
/// the option buttons below it.
pub(crate) fn visibility_cell(strings: &Strings, visibility: ItemVisibility) -> Cell {
    let key = match visibility {
        ItemVisibility::Shown => "settings_context_menu.shown",
        ItemVisibility::WithShift => "settings_context_menu.with_shift",
        ItemVisibility::Hidden => "settings_context_menu.hidden",
    };
    let text = text::without_access_key(strings.text(key));
    (Some(visibility_icon(visibility)), text)
}

/// A row of a table on a Settings page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TableRow<const N: usize> {
    pub(crate) cells: [Cell; N],
    /// What its tooltip shows, or empty.
    pub(crate) tip: String,
}

/// The row of an account that sees every file: its `name`, and the condition
/// under which the service counts its `sid`.
pub(crate) fn account_row(strings: &Strings, name: String, sid: &str) -> TableRow<2> {
    let (condition, tip) = if sid.eq_ignore_ascii_case(ADMINISTRATORS) {
        (
            (
                Some(AS_ADMINISTRATOR),
                strings
                    .text("settings_visibility.as_administrator")
                    .to_owned(),
            ),
            strings
                .text("settings_visibility.as_administrator_tip")
                .to_owned(),
        )
    } else {
        ((None, String::new()), String::new())
    };
    TableRow {
        tip,
        cells: [(None, name), condition],
    }
}

/// What Settings > Index, Service and Visibility say first: a large icon, a
/// few words and a note (DESIGN.md: Settings dialog).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Answer {
    pub(crate) icon: Icon,
    pub(crate) title: String,
    pub(crate) note: String,
    /// What the tooltip shows, or empty.
    pub(crate) tip: String,
}

/// What Settings > Service shows (DESIGN.md: The Service page).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ServiceCaptions {
    pub(crate) answer: Answer,
    /// The gozlerd.exe files: Program, State, Version, Modified and Folder.
    pub(crate) programs: Vec<TableRow<5>>,
    pub(crate) use_local: Option<MessageButton>,
    pub(crate) fix: Option<MessageButton>,
}

/// The service as the pages about it see it.
enum State<'a> {
    /// It has not answered yet.
    Checking,
    Running(&'a DaemonStatus),
    Failed(Problem, &'a DaemonFailure),
}

/// How a page names a failure of the service.
struct Problem {
    icon: Icon,
    /// On the Service page, whose heading already names the service, and in
    /// its table.
    title: &'static str,
    /// On the other pages.
    named: &'static str,
    note: &'static str,
}

impl Problem {
    fn of(failure: &DaemonFailure) -> Problem {
        let problem = |icon, title, named, note| Problem {
            icon,
            title,
            named,
            note,
        };
        match failure {
            DaemonFailure::NotRunning(NotRunning::Stopped) => problem(
                BAD,
                "settings_service.stopped",
                "settings_service.service_stopped",
                "settings_service.until_started",
            ),
            DaemonFailure::NotRunning(NotRunning::Disabled) => problem(
                BAD,
                "settings_service.turned_off",
                "settings_service.service_turned_off",
                "settings_service.until_turned_on",
            ),
            DaemonFailure::NotRunning(NotRunning::NotInstalled { .. }) => problem(
                BAD,
                "settings_service.not_installed",
                "settings_service.service_not_installed",
                "settings_service.until_installed",
            ),
            DaemonFailure::NotRunning(NotRunning::Unknown(_)) => problem(
                CAUTION,
                "settings_service.state_unknown",
                "settings_service.service_state_unknown",
                "settings_service.unreadable",
            ),
            DaemonFailure::TooOld => problem(
                CAUTION,
                "settings_service.out_of_date",
                "settings_service.service_out_of_date",
                "settings_service.until_updated",
            ),
            DaemonFailure::NotReady => problem(
                CHANGING,
                "settings_service.starting",
                "settings_service.service_starting",
                "settings_service.until_ready",
            ),
            DaemonFailure::NotGozler => problem(
                BAD,
                "settings_service.wrong_program",
                "settings_service.wrong_program",
                "settings_service.another_answered",
            ),
            DaemonFailure::Lost => problem(
                CAUTION,
                "settings_service.connection_lost",
                "settings_service.connection_lost",
                "settings_service.reconnecting",
            ),
            DaemonFailure::Refused { .. } | DaemonFailure::Unreadable { .. } => problem(
                CAUTION,
                "settings_service.state_unknown",
                "settings_service.service_state_unknown",
                "settings_service.request_refused",
            ),
        }
    }
}

/// What a page other than Service tells the person to do about a failure
/// that the Service page can fix.
struct Advice {
    /// While the service is only stopped.
    start: &'static str,
    /// For any other failure.
    fix: &'static str,
}

/// The latest status of a service that runs, which it also does after it
/// refused a request.
fn running(model: &Model) -> Option<&DaemonStatus> {
    match model.service() {
        (status, None | Some(DaemonFailure::Refused { .. } | DaemonFailure::Unreadable { .. })) => {
            status
        }
        _ => None,
    }
}

/// Writes the pages of Settings that show the service's state: Index,
/// Service and Visibility.
pub(crate) struct ServicePages<'a> {
    pub(crate) model: &'a Model,
    /// The dialog's, which keeps its language until it closes.
    pub(crate) strings: &'a Strings,
    pub(crate) numbers: &'a dyn Numbers,
}

impl ServicePages<'_> {
    fn text(&self, key: &str) -> String {
        self.strings.text(key).to_owned()
    }

    fn state(&self) -> State<'_> {
        match (running(self.model), self.model.service().1) {
            (Some(status), _) => State::Running(status),
            (None, Some(failure)) => State::Failed(Problem::of(failure), failure),
            (None, None) => State::Checking,
        }
    }

    /// Whether the service answers, so it can report on itself and rebuild
    /// the index.
    pub(crate) fn runs(&self) -> bool {
        matches!(self.state(), State::Running(_))
    }

    fn checking(&self) -> Answer {
        Answer {
            icon: CHANGING,
            title: self.text("settings_service.checking"),
            note: String::new(),
            tip: String::new(),
        }
    }

    /// How a page other than Service says that the service failed.
    fn failed(&self, problem: &Problem, failure: &DaemonFailure, advice: Advice) -> Answer {
        let note = match failure {
            DaemonFailure::NotRunning(NotRunning::Stopped) => advice.start,
            _ if Fix::of(failure).is_some() => advice.fix,
            _ => problem.note,
        };
        Answer {
            icon: problem.icon,
            title: self.text(problem.named),
            note: self.text(note),
            tip: failure_text(self.strings, failure),
        }
    }

    pub(crate) fn service(&self) -> ServiceCaptions {
        let state = self.state();
        let button = |fix: Fix| MessageButton::new(self.model, self.strings, &ListButton::Fix(fix));
        let answer = match &state {
            State::Checking => self.checking(),
            State::Running(_) => Answer {
                icon: GOOD,
                title: self.text("settings_service.running"),
                note: self
                    .model
                    .service_working_set()
                    .map_or_else(String::new, |bytes| {
                        self.strings.format(
                            "settings_service.memory",
                            &[&text::bytes(self.strings, self.numbers, bytes)],
                        )
                    }),
                tip: String::new(),
            },
            State::Failed(problem, failure) => Answer {
                icon: problem.icon,
                title: self.text(problem.title),
                note: self.text(problem.note),
                tip: failure_text(self.strings, failure),
            },
        };
        ServiceCaptions {
            answer,
            programs: self.programs(&state),
            use_local: self.model.use_local_fix().map(button),
            fix: match state {
                State::Failed(_, failure) => Fix::of(failure).map(button),
                State::Checking | State::Running(_) => None,
            },
        }
    }

    /// The program that the service runs, and the gozlerd.exe beside the
    /// window when there is one.
    fn programs(&self, state: &State<'_>) -> Vec<TableRow<5>> {
        let programs = self.model.programs();
        let installed = match state {
            State::Checking => None,
            State::Running(_) => Some((GOOD, "settings_service.in_use")),
            State::Failed(
                _,
                DaemonFailure::NotRunning(NotRunning::Unknown(_))
                | DaemonFailure::NotGozler
                | DaemonFailure::Refused { .. }
                | DaemonFailure::Unreadable { .. }
                | DaemonFailure::Lost,
            ) => Some((CAUTION, "settings_service.unknown")),
            State::Failed(problem, _) => Some((problem.icon, problem.title)),
        };
        let mut rows = vec![self.program(
            "settings_service.installed",
            installed,
            programs.service.as_ref(),
        )];
        match &programs.beside {
            Beside::Unknown => {}
            Beside::SameAsService(path) => {
                let same = (NEUTRAL, "settings_service.same_build");
                // It is the service's build, so it has its version and date.
                let file = programs.service.clone().map(|service| ProgramFile {
                    path: path.clone(),
                    ..service
                });
                rows.push(self.program("settings_service.local", Some(same), file.as_ref()));
            }
            Beside::Other(file) => {
                let state = match programs.local {
                    Local::Offered(_) => (GOOD, "settings_service.fits"),
                    Local::NotOffered | Local::Mismatched => {
                        (NEUTRAL, "settings_service.other_build")
                    }
                };
                let mut row = self.program("settings_service.local", Some(state), Some(file));
                if programs.local == Local::Mismatched {
                    row.tip.push_str("\r\n\r\n");
                    row.tip
                        .push_str(self.strings.text("fixing.use_local_not_paired"));
                }
                rows.push(row);
            }
        }
        rows
    }

    fn program(
        &self,
        name: &str,
        state: Option<(Icon, &str)>,
        file: Option<&ProgramFile>,
    ) -> TableRow<5> {
        let state = state.map_or((None, String::new()), |(icon, key)| {
            (Some(icon), self.text(key))
        });
        let [version, modified, folder, path] = file.map_or_else(Default::default, |file| {
            // A local build's version ends in its time, which Modified shows.
            let number = file
                .version
                .as_deref()
                .and_then(|version| version.split_whitespace().next());
            [
                number.map_or_else(|| self.text("settings_service.unknown"), str::to_owned),
                self.numbers.date_time_seconds(file.modified),
                (file.path.parent())
                    .unwrap_or(&file.path)
                    .display()
                    .to_string(),
                file.path.display().to_string(),
            ]
        });
        TableRow {
            cells: [
                (None, self.text(name)),
                state,
                (None, version),
                (None, modified),
                (None, folder),
            ],
            tip: path,
        }
    }

    /// Settings > Index's answer: the entries the index holds now and,
    /// while the settings differ from the applied ones, what it holds
    /// `after` OK.
    pub(crate) fn index_answer(&self, after: AfterOk) -> Answer {
        let status = match self.state() {
            State::Checking => return self.checking(),
            State::Failed(problem, failure) => {
                let advice = Advice {
                    start: "settings_index.start_service",
                    fix: "settings_index.fix_service",
                };
                return self.failed(&problem, failure, advice);
            }
            State::Running(status) => status,
        };
        let mut tip = String::new();
        let note = match after {
            AfterOk::Unchanged => self.strings.count(
                "settings_index.on_drives",
                (status.volumes.iter())
                    .filter(|volume| !matches!(volume.phase, VolumePhase::Failed { .. }))
                    .count() as u64,
                self.numbers,
                &[],
            ),
            AfterOk::Counting => self.text("settings_index.counting"),
            AfterOk::Cancelled => self.text("settings_index.after_ok_cancelled"),
            AfterOk::Counted { entries, adds } => {
                let key = if adds {
                    "settings_index.after_ok_added"
                } else {
                    "settings_index.after_ok"
                };
                self.strings.format(key, &[&self.numbers.integer(entries)])
            }
            AfterOk::NotCounted => self.text("settings_index.after_ok_hidden"),
            AfterOk::Failed(failure) => {
                tip = failure_text(self.strings, &failure);
                self.text("settings_index.after_ok_failed")
            }
        };
        Answer {
            icon: (Glyph::HardDrive, Tone::Plain),
            title: self.strings.count(
                "settings_index.entries",
                indexed_entries(status),
                self.numbers,
                &[],
            ),
            note,
            tip,
        }
    }

    /// Settings > Index's list: each drive with its state and entries as the
    /// service last told them, and what `settings` leave out. A folder that
    /// they index inside a left-out one has its own row below its drive.
    pub(crate) fn folders(
        &self,
        drives: &[IncludeDrive],
        settings: &IndexSettings,
    ) -> Vec<TableRow<4>> {
        let state = self.state();
        let mut rows = Vec::new();
        for drive in drives {
            let volume = match &state {
                State::Running(status) => (status.volumes.iter())
                    .find(|volume| volume.guid.eq_ignore_ascii_case(&drive.volume)),
                State::Checking | State::Failed(..) => None,
            };
            let (shown, entries) = match (&state, volume) {
                (State::Running(_), Some(volume)) => self.volume(volume),
                (State::Running(_), None) => {
                    let key = if drive.connected {
                        "settings_index.left_out"
                    } else {
                        "settings_index.not_connected"
                    };
                    ((Some(NEUTRAL), self.text(key)), String::new())
                }
                (State::Checking | State::Failed(..), _) => (
                    (Some(CAUTION), self.text("settings_service.unknown")),
                    String::new(),
                ),
            };
            let incomplete = volume
                .is_some_and(|volume| volume.phase == VolumePhase::Live && volume.metadata_pending);
            let tip = |path: &str, left_out: &[String]| {
                let mut tip = path.to_owned();
                if incomplete {
                    tip.push_str("\r\n\r\n");
                    tip.push_str(self.strings.text("settings_index.incomplete_tip"));
                }
                if !left_out.is_empty() {
                    tip.push_str("\r\n\r\n");
                    tip.push_str(self.strings.text("settings_index.left_out_column"));
                    for folder in left_out {
                        tip.push_str("\r\n");
                        tip.push_str(&drive.prefix);
                        tip.push_str(folder);
                    }
                }
                tip
            };
            let names = |left_out: &[String]| {
                if left_out.is_empty() {
                    self.text("settings_index.none")
                } else {
                    left_out.join("; ")
                }
            };
            let mut folders = settings.summary(&drive.volume);
            let root = (folders.first().is_some_and(|folder| folder.path.is_empty()))
                .then(|| folders.remove(0).left_out);
            let (left_out, paths) = match &root {
                Some(left_out) => (names(left_out), left_out.as_slice()),
                None if folders.is_empty() => (self.text("settings_index.whole_drive"), &[][..]),
                None => (self.text("settings_index.other_folders"), &[][..]),
            };
            rows.push(TableRow {
                cells: [
                    (None, drive.label(self.strings)),
                    shown.clone(),
                    (None, entries),
                    (None, left_out),
                ],
                tip: tip(&drive.prefix, paths),
            });
            rows.extend(folders.into_iter().map(|folder| {
                let path = format!("{}{}", drive.prefix, folder.path);
                TableRow {
                    tip: tip(&path, &folder.left_out),
                    cells: [
                        (None, path),
                        shown.clone(),
                        (None, String::new()),
                        (None, names(&folder.left_out)),
                    ],
                }
            }));
        }
        rows
    }

    /// The state and the entries of `volume`.
    fn volume(&self, volume: &VolumeStatus) -> (Cell, String) {
        let (icon, key) = match volume.phase {
            VolumePhase::Live if volume.metadata_pending => (CAUTION, "settings_index.incomplete"),
            VolumePhase::Live => (GOOD, "settings_index.live"),
            VolumePhase::Snapshot => (NEUTRAL, "settings_index.snapshot"),
            VolumePhase::Bootstrapping | VolumePhase::Rescanning => {
                (CHANGING, "settings_index.indexing")
            }
            VolumePhase::Offline => (CAUTION, "settings_index.offline"),
            VolumePhase::Failed { .. } => (BAD, "settings_index.failed"),
        };
        let mut state = self.text(key);
        let mut entries = volume.entries;
        if matches!(
            volume.phase,
            VolumePhase::Bootstrapping | VolumePhase::Rescanning
        ) {
            match volume.progress {
                Some(IndexProgress::Scanning {
                    entries: found,
                    percent,
                }) => {
                    entries = found;
                    if let Some(percent) = percent {
                        state = self.strings.format(
                            "status.progress_percent",
                            &[&state, &self.numbers.integer(u64::from(percent))],
                        );
                    }
                }
                Some(IndexProgress::Preparing { entries: found }) => {
                    entries = found;
                    state = self.text("operation.preparing");
                }
                None => {}
            }
        }
        ((Some(icon), state), self.numbers.integer(entries))
    }

    /// The note under Dates created, with the memory it costs once the
    /// service has told its entries.
    pub(crate) fn dates_created_note(&self) -> String {
        let entries = match self.state() {
            State::Running(status) => indexed_entries(status),
            State::Checking | State::Failed(..) => 0,
        };
        if entries == 0 {
            return self.text("settings_index.dates_created_note");
        }
        let bytes = entries.saturating_mul(CREATED_ENTRY_BYTES);
        self.strings.format(
            "settings_index.dates_created_note_size",
            &[&text::bytes(self.strings, self.numbers, bytes)],
        )
    }

    /// Whether to ask the service to count the entries that edited Include
    /// settings keep: not for a filtered user, whom it refuses. Any other
    /// refusal or failure shows as the count's failure.
    pub(crate) fn counts_included(&self) -> bool {
        running(self.model).is_none_or(|status| status.caller_sees != CallerSees::Filtered)
    }

    /// Settings > Visibility's answer: what the person sees in searches, as
    /// the service last said.
    pub(crate) fn visibility_answer(&self) -> Answer {
        let sees = match self.state() {
            State::Checking => return self.checking(),
            State::Failed(problem, failure) => {
                let advice = Advice {
                    start: "settings_visibility.start_service",
                    fix: "settings_visibility.fix_service",
                };
                return self.failed(&problem, failure, advice);
            }
            State::Running(status) => status.caller_sees,
        };
        let seen = (Glyph::View, Tone::Plain);
        let (icon, title, note) = match sees {
            CallerSees::EveryFile => (
                seen,
                "settings_visibility.seen_every_file",
                "settings_visibility.every_file_note",
            ),
            CallerSees::Filtered => (
                seen,
                "settings_visibility.seen_filtered",
                "settings_visibility.filtered_note",
            ),
            CallerSees::Unidentified => (
                BAD,
                "settings_visibility.seen_unidentified",
                "settings_visibility.unidentified_note",
            ),
        };
        let note = self.text(note);
        Answer {
            icon,
            title: self.text(title),
            tip: note.clone(),
            note,
        }
    }
}

/// The text that `gozler --status` prints for the service's latest status,
/// with its times in `tz`, which Report shows; `None` while the service does
/// not run.
pub(crate) fn service_report(model: &Model, tz: &jiff::tz::TimeZone) -> Option<String> {
    let status = running(model)?;
    let mut report = Vec::new();
    gozler_core::output::write_status(status, tz, &mut report)
        .expect("writing to memory cannot fail");
    Some(String::from_utf8_lossy(&report).into_owned())
}

/// The Settings pages, in their order, whose name and captions hold every
/// word of `search` at the start of one of their words, ignoring case, so
/// "upd" finds "Check for updates" and "dates" does not (DESIGN.md:
/// Settings dialog). An empty search keeps every page.
pub(crate) fn settings_pages_matching(strings: &Strings, search: &str) -> Vec<SettingsPage> {
    let terms = words(search);
    SettingsPage::ALL
        .into_iter()
        .filter(|page| {
            let table = CaptionTable::of(page.dialog());
            let page_words: Vec<String> = std::iter::once(page.label())
                .chain(table.keyed.iter().chain(table.plain).map(|(_, key)| *key))
                .flat_map(|key| words(strings.text(key)))
                .collect();
            terms.iter().all(|term| starts_a_word(&page_words, term))
        })
        .collect()
}

/// Each control of `page` with a caption, and whether that caption holds a
/// word of `search` at the start of one of its words, so the dialog shows
/// what the search found in bold (DESIGN.md: Settings dialog).
pub(crate) fn settings_page_hits(
    strings: &Strings,
    page: SettingsPage,
    search: &str,
) -> Vec<(ControlId, bool)> {
    let terms = words(search);
    let table = CaptionTable::of(page.dialog());
    table
        .keyed
        .iter()
        .chain(table.plain)
        .filter_map(|(item, key)| match item {
            DialogItem::Control(control) => {
                let caption = words(strings.text(key));
                let hit = terms.iter().any(|term| starts_a_word(&caption, term));
                Some((*control, hit))
            }
            DialogItem::Ok | DialogItem::Cancel => None,
        })
        .collect()
}

/// Whether one of `words` starts with `term`.
fn starts_a_word(words: &[String], term: &str) -> bool {
    words.iter().any(|word| word.starts_with(term))
}

/// The words of `text` in lower case: its runs of letters and digits. An
/// access key's `&` joins the letters around it, as in "f&iles", and a
/// link's `<a>` and `</a>` are not words.
fn words(text: &str) -> Vec<String> {
    text.replace('&', "")
        .replace("<a>", "")
        .replace("</a>", "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

pub(crate) fn settings_status_view(strings: &Strings, changed: bool) -> &str {
    if changed {
        strings.text("settings.unsaved")
    } else {
        ""
    }
}

pub(crate) fn settings_job(
    model: &Model,
    strings: &Strings,
    numbers: &dyn Numbers,
    follow_fix: bool,
) -> JobCaption {
    if !follow_fix || !model.job_notice_visible(Job::Fix) {
        return JobCaption::default();
    }
    let (text, progress) = fix_status(strings, numbers, model.fix());
    JobCaption {
        text,
        progress,
        cancel: model.job_cancel_shown(Job::Fix),
    }
}

/// Settings > SSD wear's disk list (DESIGN.md: The SSD wear page): one row
/// for each disk that reports its wear or the bytes written to it, such as
/// "Samsung SSD 990 PRO 2TB (C:, D:)", "4%", "34.9 TB" and its usual day,
/// "58 GB". A disk that reports neither has no row, and a value that a disk
/// does not report leaves its cell empty. The usual day of a disk that
/// reports its bytes comes later, so until then the cell says so.
pub(crate) fn disk_rows(
    strings: &Strings,
    numbers: &dyn Numbers,
    disks: &[Disk],
) -> Vec<[String; 4]> {
    let bytes = |bytes| text::bytes(strings, numbers, bytes);
    let reporting = disks
        .iter()
        .filter(|disk| disk.used.is_some() || disk.written.is_some());
    reporting
        .map(|disk| {
            let name = disk.model.clone().unwrap_or_else(|| {
                let number = numbers.integer(u64::from(disk.number));
                strings.format("settings_ssd_wear.disk", &[&number])
            });
            let name = with_mounts(strings, name, &disk.mounts);
            let used = disk.used.map_or_else(String::new, |used| {
                let used = numbers.integer(u64::from(used));
                strings.format("settings_ssd_wear.used", &[&used])
            });
            let written = disk.written.map_or_else(String::new, bytes);
            let usual = match (disk.usual, disk.written) {
                (Some(usual), _) => bytes(usual),
                (None, Some(_)) => strings.text("settings_ssd_wear.usual_unknown").to_owned(),
                (None, None) => String::new(),
            };
            [name, used, written, usual]
        })
        .collect()
}

/// A disk's `name` with the drives on it, as `KXG50ZNV512G (C:, D:)`; a
/// drive's `C:\` shows as `C:`, as File Explorer names a drive.
pub(crate) fn with_mounts(strings: &Strings, name: String, mounts: &[String]) -> String {
    if mounts.is_empty() {
        return name;
    }
    let mounts: Vec<&str> = (mounts.iter())
        .map(|mount| mount.strip_suffix('\\').unwrap_or(mount))
        .collect();
    let mounts = mounts.join(", ");
    strings.format("settings_ssd_wear.disk_mounts", &[&name, &mounts])
}

/// What the disk list says while it has no row: "Waiting…" while the
/// service has not answered (`health` is `None`), that no disk reports its
/// health, that an older service cannot read the request, or the service's
/// failure.
pub(crate) fn disks_empty_text(
    strings: &Strings,
    health: Option<&Result<Vec<Disk>, DaemonFailure>>,
) -> String {
    match health {
        None => crate::core::work::waiting(strings, None),
        Some(Ok(_)) => strings.text("settings_ssd_wear.no_disks").to_owned(),
        // A service that cannot read the request is older than the window.
        Some(Err(DaemonFailure::TooOld | DaemonFailure::Unreadable { .. })) => {
            strings.text("settings_ssd_wear.needs_newer").to_owned()
        }
        Some(Err(failure)) => failure_text(strings, failure),
    }
}

/// Settings' work takes the space after its fixed unsaved-changes part.
pub(crate) fn settings_status_widest(strings: &Strings) -> StatusWidest {
    let view = vec![settings_status_view(strings, true).to_owned()];
    StatusWidest {
        view,
        indexing: String::new(),
        running: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{disk_rows, settings_page_hits, settings_pages_matching};
    use crate::core::captions::{DialogCaptions, DialogItem};
    use crate::core::ids::{ControlId, DialogId};
    use crate::core::settings::SettingsPage;
    use crate::core::text::tests::{English, english};
    use crate::core::text::{LANGUAGES, Strings};
    use gozler_core::proto::Disk;

    /// The owner's rule for the SSD wear page: a disk that reports neither
    /// value has no row, and a disk that reports one value shows it with
    /// the other cell empty. A row names its drives as File Explorer does.
    #[test]
    fn the_disk_list_shows_only_disks_that_report_a_value() {
        let disk = |number, used, written| Disk {
            number,
            model: Some("SSD".into()),
            mounts: vec![r"C:\".into(), r"D:\".into()],
            bus: Some(17),
            used,
            written,
            usual: None,
            unread: None,
        };
        let disks = [disk(0, Some(4), None), disk(1, None, None)];
        let rows = disk_rows(&english(), &English, &disks);
        let expected = ["SSD (C:, D:)", "4%", "", ""].map(String::from);
        assert_eq!(rows, [expected]);
    }

    /// A search that matched inside a word would keep pages the person did
    /// not mean, and one that needed the words in order would drop pages
    /// they did.
    #[test]
    fn a_settings_search_matches_the_start_of_words() {
        let strings = Strings::load(&LANGUAGES[0]);
        let pages = |search| settings_pages_matching(&strings, search);
        assert_eq!(pages("UPD"), [SettingsPage::General]);
        assert!(pages("pdates").is_empty());
        assert_eq!(pages("cont shi"), [SettingsPage::ContextMenu]);
        assert_eq!(pages(" "), SettingsPage::ALL);
        let bold: Vec<ControlId> = settings_page_hits(&strings, SettingsPage::General, "upd start")
            .into_iter()
            .filter_map(|(control, hit)| hit.then_some(control))
            .collect();
        assert_eq!(
            bold,
            [
                ControlId::GeneralSignIn,
                ControlId::GeneralUpdates,
                ControlId::GeneralStarting
            ]
        );
    }

    /// A push button whose caption has no key in `BUTTON_GLYPHS` shows no
    /// icon beside others that do. On a Settings page it would also be cut
    /// off when the page first shows, because the buttons' one width comes
    /// from the captions that `SettingsDialog::later_captions` finds by their
    /// icon. The fix buttons' captions come from `Fix::label_groups`, and
    /// Rebuild's is listed with its shield. Multi-Rename's field buttons
    /// follow Total Commander's.
    #[test]
    fn every_dialog_button_has_an_icon() {
        let script = include_str!("../../../resources/gozler-ui.rc");
        let header = include_str!("../../../resources/ids.h");
        let number = |name: &str| match name {
            "IDOK" => Some(DialogItem::Ok.id()),
            "IDCANCEL" => Some(DialogItem::Cancel.id()),
            _ => header.lines().find_map(|line| {
                let mut words = line.split_whitespace();
                (words.next() == Some("#define") && words.next() == Some(name))
                    .then(|| words.next()?.parse::<u16>().ok())
                    .flatten()
            }),
        };
        let strings = english();
        let exceptions = [
            ControlId::ServiceUseLocal,
            ControlId::ServiceFix,
            ControlId::IndexRebuild,
            ControlId::MultiRenameInsertName,
            ControlId::MultiRenamePlus,
            ControlId::MultiRenameInsertDate,
            ControlId::MultiRenameNameRange,
            ControlId::MultiRenameRanges,
            ControlId::MultiRenameInsertTime,
            ControlId::MultiRenameNameCounter,
            ControlId::MultiRenameInsertExtension,
            ControlId::MultiRenameExtensionRange,
            ControlId::MultiRenameExtensionCounter,
            ControlId::MultiRenameRegexHelp,
            ControlId::MultiRenameNames,
            ControlId::MultiRenameNextStep,
        ]
        .map(ControlId::id);
        // Each part but the first starts with a template and ends with the
        // name of the next.
        let parts: Vec<&str> = script.split("DIALOGEX").collect();
        for dialog in DialogId::ALL {
            let template = (parts.windows(2))
                .find(|pair| {
                    let name = pair[0].split_whitespace().last().unwrap_or_default();
                    number(name) == Some(dialog.id())
                })
                .map(|pair| pair[1].split("\nEND").next().unwrap_or_default())
                .unwrap_or_else(|| panic!("gozler-ui.rc has the template of {dialog:?}"));
            let glyphs = DialogCaptions::new(dialog, &strings).glyphs;
            for line in template.lines() {
                let line = line.trim();
                let line = line.strip_prefix("DEF").unwrap_or(line);
                let Some(rest) = line.strip_prefix("PUSHBUTTON") else {
                    continue;
                };
                let name = rest.split(',').nth(1).unwrap_or_default().trim();
                let id = number(name).unwrap_or_else(|| panic!("ids.h defines {name}"));
                assert!(
                    exceptions.contains(&id) || glyphs.iter().any(|(item, _)| *item == id),
                    "{name} in {dialog:?} has no caption key in BUTTON_GLYPHS"
                );
            }
        }
    }
}
