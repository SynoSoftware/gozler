use super::{
    Awaited, Cell, Choices, DaemonFailure, DialogId, Elevated, Hwnd, Id, IncludeDrive,
    IndexSettings, Instant, JobCaption, MainWindow, NotSaved, PreparedShortcuts, RefCell,
    SettingsDialog, SettingsPage, SettingsValues, ShellTarget, Side, StatusWidest, Strings,
    SummaryRow, Surface, Waiting, captions, connected_drives, connected_volumes, include_drives,
    io, label_of, summary_rows, win,
};
use crate::app::work::RegistryRead;
use crate::core::captions::{ServicePages, TableRow};
use gozler_core::proto::Disk;

#[derive(Clone, Copy)]
pub(super) struct OpenSettings {
    pub(super) dialog: Hwnd,
    pub(super) follow_fix: bool,
    /// Whether a posted reply waits for the dialog, which then reads
    /// everything that changed, so one is enough. It belongs to this dialog,
    /// because a reply that a closed dialog never read must not stop the
    /// next one's.
    pub(super) reply_posted: bool,
}

/// The job that runs as administrator, which Settings starts one at a time.
pub(super) enum ElevatedJob {
    Idle,
    /// Runs; once it ran, the window sends `SettingsSaved` when
    /// `tells_service`, and shows its lists again when
    /// `changes_visibility`.
    Running {
        tells_service: bool,
        changes_visibility: bool,
    },
    Answered(Result<(), NotSaved>),
}

pub(in crate::app) struct SettingsBridge {
    pub(super) open: Cell<Option<OpenSettings>>,
    pub(super) total_commander: RefCell<Option<Result<Option<String>, DaemonFailure>>>,
    pub(super) elevated_job: RefCell<ElevatedJob>,
    pub(super) sign_in_saved: RefCell<Option<(Id, io::Result<()>)>>,
    pub(super) labels: RefCell<Vec<(String, Option<String>)>>,
    /// The account names of the SID strings that Settings > Visibility
    /// asked for, `None` for a SID without one, kept for the window's
    /// lifetime, because accounts are rarely renamed.
    account_names: RefCell<Vec<(String, Option<String>)>>,
    /// Whether the names changed since the Visibility page last showed them.
    account_names_dirty: Cell<bool>,
    /// Each disk's health as the service answered the SSD wear page's read,
    /// or why it did not; `None` while the read waits.
    disks: RefCell<Option<Result<Vec<Disk>, DaemonFailure>>>,
    /// Whether the answer arrived since the SSD wear page last showed it.
    disks_dirty: Cell<bool>,
    /// What Settings' status bar showed of the fix, which it keeps while a
    /// new fix waits, as the main window's entry does.
    kept_fix: RefCell<crate::core::status_bar::Kept>,
}

impl SettingsBridge {
    pub(in crate::app) fn new() -> Self {
        Self {
            open: Cell::new(None),
            total_commander: RefCell::new(None),
            elevated_job: RefCell::new(ElevatedJob::Idle),
            sign_in_saved: RefCell::new(None),
            labels: RefCell::new(Vec::new()),
            account_names: RefCell::new(Vec::new()),
            account_names_dirty: Cell::new(false),
            disks: RefCell::new(None),
            disks_dirty: Cell::new(false),
            kept_fix: RefCell::default(),
        }
    }
    /// A running service fix follows the modal dialog, where its controls
    /// stay reachable; an earlier fix's result does not enter a new dialog.
    pub(in crate::app) fn settings_opened(&self, window: &MainWindow, dialog: Hwnd) {
        let follow_fix = window.model.borrow().fix().running();
        self.kept_fix.take();
        self.open.set(Some(OpenSettings {
            dialog,
            follow_fix,
            reply_posted: false,
        }));
        window.update_status();
    }

    pub(in crate::app) fn settings_job(
        &self,
        window: &MainWindow,
        strings: &Strings,
    ) -> JobCaption {
        let follows = self.open.get().is_some_and(|open| open.follow_fix);
        let mut job = {
            let model = window.model.borrow();
            let own = captions::settings_job(&model, strings, &*window.numbers.borrow(), follows);
            let waits = follows && model.job_notice_waits(crate::core::model::Job::Fix);
            (self.kept_fix.borrow_mut())
                .shown(Some(own), waits)
                .unwrap_or_default()
        };
        if follows && window.fix_waiting(Instant::now()) == Some(Waiting::Slow) {
            job.text = crate::core::work::waiting(strings, None);
        }
        if let Some(awaited) = self.settings_auxiliary(window) {
            job.text = crate::core::work::waiting(strings, None);
            job.progress = captions::JobProgress::Unmeasured;
            job.cancel = awaited.can_cancel();
        }
        job
    }

    pub(in crate::app) fn settings_auxiliary(&self, window: &MainWindow) -> Option<Awaited> {
        if window.model.borrow().fix().running() || window.fix_waiting(Instant::now()).is_some() {
            return None;
        }
        window.slow_global(Surface::Settings)
    }

    pub(in crate::app) fn settings_waiting(&self, window: &MainWindow, now: Instant) -> bool {
        window
            .created()
            .work
            .borrow()
            .global_waiting(Surface::Settings, now)
            .is_some()
    }

    pub(in crate::app) fn cancel_settings_waiting(&self, window: &MainWindow) -> bool {
        let Some(awaited) = self.settings_auxiliary(window) else {
            return false;
        };
        if awaited.can_cancel() {
            window.created().work.borrow_mut().cancel_awaited(awaited);
        }
        true
    }

    /// Tells the open Settings dialog that something it shows may have
    /// changed: a reply it waits for, the service's state, or a fix's step.
    pub(in crate::app) fn post_settings_reply(&self) {
        if let Some(open) = self.open.get()
            && !open.reply_posted
        {
            let reply_posted = open.dialog.post(win::dialog::REPLY);
            self.open.set(Some(OpenSettings {
                reply_posted,
                ..open
            }));
        }
    }

    /// The posted reply reached the dialog, which calls this before it reads
    /// anything: what changes after that posts another.
    pub(in crate::app) fn reply_arrived(&self) {
        if let Some(open) = self.open.get() {
            self.open.set(Some(OpenSettings {
                reply_posted: false,
                ..open
            }));
        }
    }

    /// The Settings dialog's status bar's widest texts and Cancel's
    /// caption, which it measures in its own font.
    pub(in crate::app) fn settings_status_texts(
        &self,
        window: &MainWindow,
    ) -> (StatusWidest, String) {
        let model = window.model.borrow();
        let strings = model.strings();
        (
            captions::settings_status_widest(strings),
            strings.text("button.cancel").to_owned(),
        )
    }

    /// File > Settings…: the dialog edits a copy of the settings, which OK
    /// and Apply give back through [`Self::apply_choices`] (DESIGN.md:
    /// Settings dialog).
    pub(in crate::app) fn open_settings(&self, window: &MainWindow, _hwnd: Hwnd) {
        if self.open.get().is_some() {
            return;
        }
        window.created().work.borrow_mut().settings.read_registry();
    }

    pub(in crate::app) fn show_settings(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        read: RegistryRead,
    ) {
        self.refresh_volume_labels(window);
        let (choices, strings) = {
            let model = window.model.borrow();
            (model.choices().clone(), model.strings().clone())
        };
        let values = SettingsValues {
            choices,
            start_at_sign_in: read.start_at_sign_in,
            include: self.applied_include(window),
            see_every_file: read.see_every_file,
        };
        let dialog = SettingsDialog::new(window, hwnd, strings, values);
        window.open_dialog(hwnd, DialogId::Settings, &dialog);
        self.open.set(None);
        window.update_status();
        self.total_commander.replace(None);
        let accepted = window.model.borrow_mut().forget_total_commander();
        window.apply(hwnd, accepted);
        self.forget_included_count(window, hwnd);
        self.show_settings_page(window, hwnd, None);
        if dialog.resets() {
            window.reset_all(hwnd);
        }
    }

    /// The Include settings that the service applies, with an entry for each
    /// connected drive; `None` until it gave its status.
    pub(in crate::app) fn applied_include(&self, window: &MainWindow) -> Option<IndexSettings> {
        let applied = {
            let model = window.model.borrow();
            model.service().0.and_then(|status| status.include.clone())
        }?;
        let drives = self.include_drives(window, &applied);
        Some(applied.with_drives(&connected_drives(&drives)))
    }

    pub(in crate::app) fn open_link(&self, window: &MainWindow, target: ShellTarget) {
        window
            .created()
            .work
            .borrow_mut()
            .shell
            .open(target, window.work_surface());
        self.post_settings_reply();
    }

    /// Applies the captured choices after their shortcut preparation succeeds;
    /// registry and Include changes are acknowledged separately.
    pub(in crate::app) fn apply_choices(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        edited: &Choices,
        last: &Choices,
        registration: Option<PreparedShortcuts>,
    ) {
        if let Some(registration) = registration {
            window.shortcuts.commit(registration);
            window.shortcuts.update_windows_shortcut(window);
        }
        let accepted = window.model.borrow_mut().set_choices(edited.clone());
        window.apply(hwnd, accepted);
        if edited.language != last.language {
            window.set_language(hwnd, edited.language.clone());
        }
        if edited.show_icons != last.show_icons {
            win::gdi::show_icons(edited.show_icons);
            window.apply_glyphs(hwnd.dpi());
            window.viewers.apply_glyphs();
            window.compare_windows.apply_glyphs();
            // The menus, the button widths and the Kind list follow.
            window.refresh_text(hwnd);
        }
        if edited.warn_repeats != last.warn_repeats || edited.wear_alarm != last.wear_alarm {
            window.follow_wear(hwnd);
        }
        if edited.show_memory != last.show_memory {
            // The group first shows the app's figure, read now, and the
            // service's from the latest status; the reply to this request
            // brings both current ones.
            if edited.show_memory {
                let accepted = window.read_app_memory();
                window.apply(hwnd, accepted);
                window.ask_status();
            }
            window.refresh_text(hwnd);
        }
        if edited.size_format != last.size_format || edited.date_format != last.date_format {
            window.dates.borrow_mut().format = edited.date_format;
            window.follow_dates(hwnd);
            if edited.size_format != last.size_format {
                window.controls().search.fill(window);
            }
            window.controls().panels.fill_panel_columns(window);
            window.controls().search.list.redraw_visible();
            for side in Side::BOTH {
                window.panel(side).list.redraw_visible();
            }
        }
        window.save_settings(true);
    }

    pub(in crate::app) fn settings_closed(&self, dialog: Hwnd) {
        if self.open.get().is_some_and(|open| open.dialog == dialog) {
            self.open.set(None);
        }
    }

    pub(in crate::app) fn set_sign_in(&self, window: &MainWindow, on: bool) -> Id {
        window
            .created()
            .work
            .borrow_mut()
            .settings
            .set_sign_in(on, window.settings_file.with_file_name("ui-error.log"))
    }

    pub(in crate::app) fn take_sign_in_saved(&self, id: Id) -> Option<io::Result<()>> {
        let mut answer = self.sign_in_saved.borrow_mut();
        if answer.as_ref().is_some_and(|(attempt, _)| *attempt == id) {
            answer.take().map(|(_, result)| result)
        } else {
            None
        }
    }

    pub(in crate::app) fn sign_in_is_current(&self, window: &MainWindow, id: Id) -> bool {
        window
            .created()
            .work
            .borrow()
            .settings
            .registry_is_current(id)
    }

    pub(in crate::app) fn show_settings_page(
        &self,
        window: &MainWindow,
        hwnd: Hwnd,
        page: Option<SettingsPage>,
    ) {
        window.model.borrow_mut().show_settings_page(page);
        window.update_poll(hwnd);
        if page.is_some_and(SettingsPage::shows_service) {
            window.ask_status();
        }
    }

    /// What `write` makes of the service's latest state, in the person's
    /// numbers and in the language of the dialog, which keeps its own until
    /// it closes.
    pub(in crate::app) fn service_pages<T>(
        &self,
        window: &MainWindow,
        strings: &Strings,
        write: impl FnOnce(&ServicePages<'_>) -> T,
    ) -> T {
        let model = window.model.borrow();
        let numbers = window.numbers.borrow();
        write(&ServicePages {
            model: &model,
            strings,
            numbers: &*numbers,
        })
    }

    /// The last observed labels, including mounted folders, without reading a
    /// volume while Settings opens or refreshes.
    pub(in crate::app) fn volume_labels(
        &self,
        window: &MainWindow,
    ) -> Vec<(String, Option<String>)> {
        let prefixes: Vec<String> = {
            let model = window.model.borrow();
            let (status, _) = model.service();
            status
                .map(|status| {
                    let indexed = status.volumes.iter().map(|v| v.mounted());
                    let left_out = status.left_out.iter().map(|v| v.mounted());
                    indexed
                        .chain(left_out)
                        .map(|mounted| mounted.display_prefix().to_owned())
                        .collect()
                })
                .unwrap_or_default()
        };
        self.labels
            .borrow_mut()
            .retain(|(prefix, _)| prefixes.contains(prefix));
        window.created().work.borrow_mut().settings.labels(prefixes);
        self.labels.borrow().clone()
    }

    pub(in crate::app) fn accept_labels(
        &self,
        window: &MainWindow,
        labels: Vec<(String, Option<String>)>,
    ) {
        let prefixes = {
            let model = window.model.borrow();
            let (status, _) = model.service();
            status.map_or_else(Vec::new, |status| {
                status
                    .volumes
                    .iter()
                    .map(|volume| volume.mounted())
                    .chain(status.left_out.iter().map(|volume| volume.mounted()))
                    .map(|mounted| mounted.display_prefix().to_owned())
                    .collect::<Vec<_>>()
            })
        };
        let labels = labels
            .into_iter()
            .filter(|(prefix, _)| prefixes.contains(prefix))
            .collect::<Vec<_>>();
        if *self.labels.borrow() != labels {
            self.labels.replace(labels);
            self.post_settings_reply();
        }
    }

    pub(in crate::app) fn refresh_volume_labels(&self, window: &MainWindow) {
        self.volume_labels(window);
        window.created().work.borrow_mut().settings.refresh_labels();
    }

    /// The drives Settings > Index shows: the service's, and those
    /// `settings` names that are not connected.
    pub(in crate::app) fn include_drives(
        &self,
        window: &MainWindow,
        settings: &IndexSettings,
    ) -> Vec<IncludeDrive> {
        let labels = self.volume_labels(window);
        let label = |prefix: &str| label_of(&labels, prefix);
        let model = window.model.borrow();
        model
            .service()
            .0
            .map_or_else(Vec::new, |status| include_drives(status, settings, &label))
    }

    /// The GUID paths of the drives the service lists, which Settings > Index
    /// reads on every edit without asking Windows for a label.
    pub(in crate::app) fn connected_volumes(&self, window: &MainWindow) -> Vec<String> {
        let model = window.model.borrow();
        model.service().0.map_or_else(Vec::new, connected_volumes)
    }

    /// The rows of Indexed folders' summary, in the person's numbers and the
    /// dialog's language.
    pub(in crate::app) fn include_summary(
        &self,
        window: &MainWindow,
        strings: &Strings,
        drives: &[IncludeDrive],
        settings: &IndexSettings,
    ) -> Vec<SummaryRow> {
        summary_rows(drives, settings, strings, &*window.numbers.borrow())
    }

    /// Counts the entries the index keeps under `settings`, for Settings >
    /// Index, whose answer goes to the Settings dialog.
    pub(in crate::app) fn count_included(&self, window: &MainWindow, settings: IndexSettings) {
        let fetch = window.model.borrow_mut().count_included(settings);
        window.start(fetch);
    }

    /// The count of the Include settings the dialog shows, once it arrived.
    pub(in crate::app) fn included_count(
        &self,
        window: &MainWindow,
    ) -> Option<Result<u64, DaemonFailure>> {
        window.model.borrow().included_count().cloned()
    }

    /// The Include settings changed, or Settings closed: the count in
    /// flight ends and the one that arrived is forgotten. `hwnd` is the
    /// main window.
    pub(in crate::app) fn forget_included_count(&self, window: &MainWindow, hwnd: Hwnd) {
        let accepted = window.model.borrow_mut().forget_included_count();
        window.apply(hwnd, accepted);
    }

    /// Starts saving the service's settings, or asking for a rebuild of the
    /// index, as administrator, after Windows asks the person for
    /// permission (DESIGN.md: The Index page, The Visibility page). The
    /// Settings dialog starts no second job while one runs.
    pub(in crate::app) fn run_as_administrator(
        &self,
        window: &MainWindow,
        _hwnd: Hwnd,
        job: Elevated,
    ) {
        let tells_service = job.tells_service();
        let changes_visibility = job.changes_visibility();
        let mut work = window.created().work.borrow_mut();
        if work.elevated.start(job) {
            self.elevated_job.replace(ElevatedJob::Running {
                tells_service,
                changes_visibility,
            });
        }
        let retired = work.elevated.take_retired();
        work.retire(retired);
    }

    /// Takes the job's answer once it arrived: tells the service, which
    /// applies saved settings and rebuilds when asked, the main window,
    /// whose lists show what the person may see, and the Settings dialog.
    pub(in crate::app) fn finish_elevated_job(&self, window: &MainWindow, hwnd: Hwnd) {
        let answer = window.created().work.borrow_mut().elevated.take();
        let Some(answer) = answer else {
            return;
        };
        let (tells_service, changes_visibility) = match *self.elevated_job.borrow() {
            ElevatedJob::Running {
                tells_service,
                changes_visibility,
            } => (tells_service, changes_visibility),
            ElevatedJob::Idle | ElevatedJob::Answered(_) => (false, false),
        };
        if answer.is_ok() && tells_service {
            let fetch = window.model.borrow_mut().settings_saved();
            window.start(fetch);
        }
        if answer.is_ok() && changes_visibility {
            window.show_again(hwnd);
        }
        self.elevated_job.replace(ElevatedJob::Answered(answer));
        self.post_settings_reply();
    }

    /// The answer of the job that runs as administrator, once it arrived.
    pub(in crate::app) fn take_elevated_answer(&self) -> Option<Result<(), NotSaved>> {
        let mut job = self.elevated_job.borrow_mut();
        match std::mem::replace(&mut *job, ElevatedJob::Idle) {
            ElevatedJob::Answered(answer) => Some(answer),
            current => {
                *job = current;
                None
            }
        }
    }

    /// The Visibility list's rows for `sids`, in the language of `strings`,
    /// each with the account's name; for a SID that Windows knows no account
    /// for, the SID marked as unknown, as Windows' permission editor shows it;
    /// and the line itself while Windows has not answered, or when a hand edit
    /// stored a line that is not a SID, which the service ignores. Asks
    /// Windows, off the window's thread, for the SIDs never asked about; the
    /// answer tells the open Settings dialog.
    pub(in crate::app) fn account_rows(
        &self,
        window: &MainWindow,
        strings: &Strings,
        sids: &[String],
    ) -> Vec<TableRow<2>> {
        let known = self.account_names.borrow();
        let name = |sid: &String| known.iter().find(|(each, _)| each == sid);
        let unasked: Vec<String> = (sids.iter())
            .filter(|sid| name(sid).is_none())
            .cloned()
            .collect();
        let rows = (sids.iter())
            .map(|sid| {
                let name = match name(sid) {
                    None => sid.clone(),
                    Some((_, Some(name))) => name.clone(),
                    Some((_, None)) if sid.parse::<gozler_winfs::Sid>().is_ok() => {
                        strings.format("settings_visibility.unknown_account", &[sid])
                    }
                    Some((_, None)) => sid.clone(),
                };
                captions::account_row(strings, name, sid)
            })
            .collect();
        drop(known);
        if !unasked.is_empty() {
            window
                .created()
                .work
                .borrow_mut()
                .settings
                .account_names(unasked);
        }
        rows
    }

    /// Keeps the names that a lookup answered.
    pub(in crate::app) fn accept_account_names(&self, names: Vec<(String, Option<String>)>) {
        let mut known = self.account_names.borrow_mut();
        for (sid, name) in names {
            if !known.iter().any(|(each, _)| *each == sid) {
                known.push((sid, name));
            }
        }
        drop(known);
        self.account_names_dirty.set(true);
        self.post_settings_reply();
    }

    pub(in crate::app) fn take_account_names_changed(&self) -> bool {
        self.account_names_dirty.replace(false)
    }

    /// Asks the service, off the window's thread, for each disk's health,
    /// which the SSD wear page shows once it answers; a page made again
    /// asks again.
    pub(in crate::app) fn read_disks(&self, window: &MainWindow) {
        self.disks.take();
        self.disks_dirty.set(false);
        window.created().work.borrow_mut().settings.read_disks();
    }

    /// Keeps the service's answer to the disks' read and tells the open
    /// Settings dialog.
    pub(in crate::app) fn accept_disks(&self, disks: Result<Vec<Disk>, Box<DaemonFailure>>) {
        self.disks.replace(Some(disks.map_err(|failure| *failure)));
        self.disks_dirty.set(true);
        self.post_settings_reply();
    }

    pub(in crate::app) fn take_disks_changed(&self) -> bool {
        self.disks_dirty.replace(false)
    }

    /// The SSD wear page's disk list, in the person's numbers.
    pub(in crate::app) fn disk_rows(
        &self,
        window: &MainWindow,
        strings: &Strings,
    ) -> Vec<[String; 4]> {
        match &*self.disks.borrow() {
            Some(Ok(disks)) => captions::disk_rows(strings, &*window.numbers.borrow(), disks),
            Some(Err(_)) | None => Vec::new(),
        }
    }

    /// What the disk list says while it has no row.
    pub(in crate::app) fn disks_empty_text(&self, strings: &Strings) -> String {
        captions::disks_empty_text(strings, self.disks.borrow().as_ref())
    }

    /// The Use Total Commander link: searches the index for Total
    /// Commander, whose answer goes to the Settings dialog (DESIGN.md: The
    /// Search page).
    pub(in crate::app) fn find_total_commander(&self, window: &MainWindow) {
        let fetch = window.model.borrow_mut().find_total_commander();
        window.start(fetch);
    }

    /// The Use Total Commander link's answer, once it arrived.
    pub(in crate::app) fn take_total_commander(
        &self,
    ) -> Option<Result<Option<String>, DaemonFailure>> {
        self.total_commander.take()
    }
}
