//! The drives of Settings > Index and the rows of its Indexed folders dialog,
//! from the service's status and the Include settings (DESIGN.md: The Index
//! page). `gozler_core::include` owns the rules; this module only names the
//! drives and folders as the person sees them.

use super::captions::with_mounts;
use super::fetch::DaemonFailure;
use super::text::{Numbers, Strings};
use gozler_core::include::{DriveChoice, IndexSettings};
use gozler_core::proto::DaemonStatus;

/// A drive that the Include settings can name: one the service indexes or
/// leaves out, or one a saved choice names that is not connected.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct IncludeDrive {
    /// Its GUID path, which the settings key it by.
    pub(crate) volume: String,
    /// What the paths of its folders start with, such as `C:\`.
    pub(crate) prefix: String,
    /// The label that Windows gives its volume, such as `Windows`; empty when
    /// it has none.
    label: String,
    /// Whether it is connected, so that its folders can be listed.
    pub(crate) connected: bool,
}

impl IncludeDrive {
    /// The drive of a saved choice, which is not connected. Its prefix and
    /// its label come from the name that [`IncludeDrive::name`] wrote.
    fn saved(choice: &DriveChoice) -> IncludeDrive {
        let name = choice.name.as_str();
        let (prefix, label) = if name.ends_with('\\') {
            (name, "")
        } else if let Some(end) = name.rfind("\\ ") {
            // A label holds no `\`, so the last `\ ` ends the prefix, also in
            // `C:\Mount\Data\ Data`.
            (&name[..=end], &name[end + 2..])
        } else {
            (choice.volume.as_str(), name)
        };
        IncludeDrive {
            volume: choice.volume.clone(),
            prefix: prefix.to_owned(),
            label: label.to_owned(),
            connected: false,
        }
    }

    /// Its name as the tree shows it and the settings save it: the prefix,
    /// then the label after a space, such as `C:\ Windows`.
    pub(crate) fn name(&self) -> String {
        if self.label.is_empty() {
            self.prefix.clone()
        } else {
            format!("{} {}", self.prefix, self.label)
        }
    }

    /// Its name as File Explorer shows it, such as `Windows (C:)`; its prefix
    /// when it has no label.
    pub(crate) fn label(&self, strings: &Strings) -> String {
        match self.label.trim() {
            "" => self.prefix.clone(),
            label => with_mounts(
                strings,
                label.to_owned(),
                std::slice::from_ref(&self.prefix),
            ),
        }
    }
}

/// The connected drives of `status` in its order, then the drives that
/// `settings` names and that are not connected, which keep their rows so a
/// choice for a docking drive is not lost. `label` gives the volume label of
/// a mount prefix, which only Windows knows: empty for a volume without one,
/// and `None` until Windows answered, when the saved name's label stays.
pub(crate) fn include_drives(
    status: &DaemonStatus,
    settings: &IndexSettings,
    label: &dyn Fn(&str) -> Option<String>,
) -> Vec<IncludeDrive> {
    let saved_label = |guid: &str| {
        (settings.drives.iter())
            .find(|choice| choice.volume.eq_ignore_ascii_case(guid))
            .map(|choice| IncludeDrive::saved(choice).label)
    };
    let mut drives: Vec<IncludeDrive> = mounted_drives(status)
        .map(|(guid, prefix)| IncludeDrive {
            volume: guid.to_owned(),
            prefix: prefix.to_owned(),
            label: label(prefix)
                .or_else(|| saved_label(guid))
                .unwrap_or_default(),
            connected: true,
        })
        .collect();
    for saved in &settings.drives {
        if !drives
            .iter()
            .any(|d| d.volume.eq_ignore_ascii_case(&saved.volume))
        {
            drives.push(IncludeDrive::saved(saved));
        }
    }
    drives
}

/// The GUID path and the mount prefix of each drive that `status` lists,
/// indexed or left out.
pub(crate) fn mounted_drives(status: &DaemonStatus) -> impl Iterator<Item = (&str, &str)> {
    status
        .volumes
        .iter()
        .map(|v| (v.guid.as_str(), v.mounted().display_prefix()))
        .chain(
            status
                .left_out
                .iter()
                .map(|v| (v.guid.as_str(), v.mounted().display_prefix())),
        )
}

/// The entries that the service's index holds.
pub(crate) fn indexed_entries(status: &DaemonStatus) -> u64 {
    status
        .volumes
        .iter()
        .map(|volume| volume.entries)
        .fold(0, u64::saturating_add)
}

/// The GUID paths of the drives that `status` lists, indexed or left out:
/// the connected drives of [`include_drives`], read without their labels.
pub(crate) fn connected_volumes(status: &DaemonStatus) -> Vec<String> {
    mounted_drives(status)
        .map(|(guid, _)| guid.to_owned())
        .collect()
}

/// One row of the summary of the indexed folders.
pub(crate) struct SummaryRow {
    /// The index of its drive in the drive list.
    pub(crate) drive: usize,
    /// The folder below the drive's root; empty for the root.
    pub(crate) path: String,
    /// Folder; Left out, the count of the folders left out inside it; and
    /// Folders, those folders below the drive's root.
    pub(crate) cells: [String; 3],
    /// The full paths of the folders left out inside it, which the row's
    /// tooltip shows.
    pub(crate) left_out: Vec<String>,
}

impl SummaryRow {
    /// The row's tooltip: each folder left out inside it, by its full path,
    /// one to a line; `None` when it has none.
    pub(crate) fn tip(&self) -> Option<String> {
        (!self.left_out.is_empty()).then(|| self.left_out.join("\r\n"))
    }
}

/// Windows' "Index these locations": each indexed folder of each drive,
/// with the folders left out inside it.
pub(crate) fn summary_rows(
    drives: &[IncludeDrive],
    settings: &IndexSettings,
    strings: &Strings,
    numbers: &dyn Numbers,
) -> Vec<SummaryRow> {
    let mut rows = Vec::new();
    for (index, drive) in drives.iter().enumerate() {
        let full = |path: &str| format!("{}{path}", drive.prefix);
        for folder in settings.summary(&drive.volume) {
            let count = match folder.left_out.len() {
                0 => strings.text("settings_index.none").to_owned(),
                count => strings.count(
                    "indexed_folders.left_out_folders",
                    count as u64,
                    numbers,
                    &[],
                ),
            };
            rows.push(SummaryRow {
                drive: index,
                cells: [full(&folder.path), count, folder.left_out.join("; ")],
                left_out: folder.left_out.iter().map(|p| full(p)).collect(),
                path: folder.path,
            });
        }
    }
    rows
}

/// The pairs of GUID path and name that `IndexSettings::with_drives`
/// takes, for the connected drives.
pub(crate) fn connected_drives(drives: &[IncludeDrive]) -> Vec<(String, String)> {
    drives
        .iter()
        .filter(|d| d.connected)
        .map(|d| (d.volume.clone(), d.name()))
        .collect()
}

/// What Settings > Index's answer says of the entries kept after OK.
pub(crate) enum AfterOk {
    /// OK changes nothing.
    Unchanged,
    /// The service is counting them.
    Counting,
    /// The person stopped the count.
    Cancelled,
    /// About how many the service counted. `adds` is whether the edited
    /// settings index again what the index does not hold, which the count
    /// cannot include.
    Counted {
        entries: u64,
        adds: bool,
    },
    /// The service counts them only for a user who sees every file,
    /// because the Include settings could spell the names hidden from others.
    NotCounted,
    Failed(DaemonFailure),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A saved name cut at the wrong place shows a drive that is not
    /// connected under another name, and its folders below a wrong path.
    #[test]
    fn a_saved_drive_keeps_its_name_and_its_prefix() {
        for (name, prefix) in [
            // The prefix holds `\ ` too, so only the last one ends it.
            (r"C:\ Mount\Data\ My Data", r"C:\ Mount\Data\"),
            (r"D:\", r"D:\"),
        ] {
            let drive = IncludeDrive::saved(&DriveChoice {
                volume: r"\\?\Volume{d}\".into(),
                name: name.into(),
                indexed: true,
                folders: Vec::new(),
            });
            assert_eq!(drive.name(), name);
            assert_eq!(drive.prefix, prefix);
        }
    }
}
