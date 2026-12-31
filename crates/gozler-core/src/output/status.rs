//! The `gozler --status` report.

use super::columns::write_columns;
use super::table::grouped;
use crate::escompat::{LINE_WIDTH, Writer};
use crate::output::filetime::filetime_to_unix_ms;
use crate::proto::{DaemonStatus, VolumeStatus};
use crate::types::{IndexProgress, VolumePhase};
use jiff::tz::TimeZone;
use std::io::{self, Write};

/// Writes the `--status` report: how many volumes are ready, one row for each
/// volume with its times in `tz`, the notes on the volumes that have any, and
/// the service's memory. `--json` holds the figures this leaves out.
///
/// # Errors
///
/// The error of writing to `out`.
pub fn write_status(s: &DaemonStatus, tz: &TimeZone, out: &mut impl Write) -> io::Result<()> {
    let ready = s.volumes.iter().filter(|v| v.phase.is_complete()).count();
    writeln!(
        out,
        "Service   {ready} of {} ready",
        plural(s.volumes.len() as u64, "volume", "volumes"),
    )?;
    if !s.volumes.is_empty() {
        writeln!(out)?;
        write_volumes(&s.volumes, tz, out)?;
    }
    for v in &s.volumes {
        let notes = notes(v);
        if !notes.is_empty() {
            writeln!(out, "\n{}", v.mounted().display_prefix())?;
        }
        for (label, text) in notes {
            let label = format!("  {label:<14}");
            let column = label.len();
            let mut line = Writer {
                text: label,
                color: false,
                line_width: LINE_WIDTH,
            };
            line.wrap(column, &text, column);
            out.write_all(line.text.as_bytes())?;
        }
    }
    if s.process_private_bytes > 0 {
        writeln!(out)?;
        write_memory(s, out)?;
    }
    Ok(())
}

fn write_volumes(volumes: &[VolumeStatus], tz: &TimeZone, out: &mut impl Write) -> io::Result<()> {
    let header = [
        "Volume",
        "State",
        "Entries",
        "Index memory",
        "Journal",
        "Writes counted since",
    ]
    .map(str::to_owned);
    let rows: Vec<[String; 6]> = std::iter::once(header)
        .chain(volumes.iter().map(|v| volume_row(v, tz)))
        .collect();
    write_columns(&rows, [false, false, true, true, true, false], out)
}

fn volume_row(v: &VolumeStatus, tz: &TimeZone) -> [String; 6] {
    let percent = match v.progress {
        Some(IndexProgress::Scanning {
            percent: Some(percent),
            ..
        }) => format!(" {percent}%"),
        _ => String::new(),
    };
    let state = match (&v.phase, v.progress) {
        (VolumePhase::Bootstrapping, Some(IndexProgress::Preparing { .. })) => "preparing".into(),
        (VolumePhase::Bootstrapping, _) => format!("indexing{percent}"),
        (VolumePhase::Rescanning, _) => format!("rescanning{percent}"),
        (VolumePhase::Live, _) => "live".into(),
        (VolumePhase::Snapshot, _) => "snapshot".into(),
        (VolumePhase::Offline, _) => "offline".into(),
        (VolumePhase::Failed { .. }, _) => "failed".into(),
    };
    let none = || "-".to_owned();
    // During the first build the published index is an empty stand-in, so its
    // entries and memory say nothing about the volume.
    let (entries, memory) = match (&v.phase, v.progress) {
        (
            VolumePhase::Bootstrapping,
            Some(IndexProgress::Scanning { entries, .. } | IndexProgress::Preparing { entries }),
        ) => (grouped(entries), none()),
        (VolumePhase::Bootstrapping, None) => (none(), none()),
        _ => (grouped(v.entries), column_bytes(v.memory.total().alloc)),
    };
    [
        v.mounted().display_prefix().to_owned(),
        state,
        entries,
        memory,
        // When the changes made during a build, or while the service cannot
        // read them, outgrow the journal, the volume is built again.
        (v.journal_max_bytes).map_or_else(none, column_bytes),
        (v.writes).map_or_else(none, |writes| minute(writes.counted_since, tz)),
    ]
}

/// What a volume's row cannot show, each under a label: why the volume is in
/// its state, and what may be missing or stale.
fn notes(v: &VolumeStatus) -> Vec<(&'static str, String)> {
    let mut notes = Vec::new();
    match &v.phase {
        VolumePhase::Failed { reason } => notes.push(("Failed", reason.clone())),
        VolumePhase::Snapshot => {
            notes.push(("Snapshot", "no journal; cannot track changes".to_owned()));
        }
        _ => {}
    }
    if v.metadata_pending {
        notes.push((
            "Partly read",
            "some names, sizes and dates are missing; Rebuild all in Settings > Index reads \
             the volume again"
                .to_owned(),
        ));
    }
    if let Some(writes) = &v.writes {
        let mut low = Vec::new();
        if writes.low_writes > 0 {
            low.push(plural(writes.low_writes, "write", "writes"));
        }
        if writes.low_bytes > 0 {
            low.push(bytes(writes.low_bytes));
        }
        if !low.is_empty() {
            notes.push((
                "Writes",
                format!("values may be up to {} low", low.join(" and ")),
            ));
        }
    }
    if let Some(unread) = v.unread_links.filter(|&n| n > 0) {
        notes.push(("Hard links", format!(
            "{} whose names could not be read yet; the service reads them again, and until then some names may be stale",
            plural(unread, "file", "files")
        )));
    }
    if v.link_reconciles_dropped > 0 {
        notes.push((
            "Hard links",
            format!(
                "{} whose names could not be read; their names may be stale until the next rescan",
                plural(v.link_reconciles_dropped, "file", "files")
            ),
        ));
    }
    if v.unread_folders > 0 {
        notes.push(("Permissions", format!(
            "{} whose permissions are not read yet or could not be read; such a folder's contents stay hidden from users who do not see every file until the service reads its permissions",
            plural(v.unread_folders, "folder", "folders")
        )));
    }
    if let Some(orphans) = v.orphans.filter(|&n| n > 0) {
        notes.push(("Paths", format!(
            "{} with no full path, below a folder the index does not hold or in a loop of folders; searches leave such entries out",
            plural(orphans, "entry", "entries")
        )));
    }
    // The drift counters are the only outward sign that the index and the
    // volume have diverged, so each shows whenever it is not zero. Not
    // `placeholders_created`: a build makes and fills most of them.
    let width = grouped(v.stale_slots.max(v.delete_of_unknown)).len();
    let mut label = "Drift";
    for (n, one, many) in [
        (v.stale_slots, "stale slot", "stale slots"),
        (v.delete_of_unknown, "unknown delete", "unknown deletes"),
    ] {
        if n > 0 {
            let noun = if n == 1 { one } else { many };
            notes.push((label, format!("{:>width$} {noun}", grouped(n))));
            label = "";
        }
    }
    notes
}

/// Writes the service's private bytes and where they go: the indexes take
/// pages of their own, locked in RAM; the result snapshots live in the
/// allocator, which also holds other data and freed memory it has not returned
/// yet; the rest are outside both. A daemon that reports no index pages keeps
/// its indexes in the allocator. The index pages show also without the
/// allocator's figure, which only the rest of the split needs.
fn write_memory(s: &DaemonStatus, out: &mut impl Write) -> io::Result<()> {
    let mut line = |label: &str, n: u64, note: &str| {
        let line = format!("{label:<21}{:>10}   {note}", column_bytes(n));
        writeln!(out, "{}", line.trim_end())
    };
    line("Memory", s.process_private_bytes, "")?;
    let (indexes, locked, in_allocator) = match s.index_pages {
        Some(pages) => {
            let locked = if pages.locked == pages.held {
                "all locked in RAM".to_owned()
            } else {
                format!("{} of them locked in RAM", bytes(pages.locked))
            };
            (pages.held, locked, 0)
        }
        None => {
            let indexes: u64 = (s.volumes.iter()).map(|v| v.memory.total().alloc).sum();
            (indexes, String::new(), indexes)
        }
    };
    if s.index_pages.is_some() || s.allocator_committed > 0 {
        line("  Indexes", indexes, &locked)?;
    }
    if s.allocator_committed > 0 {
        let known = in_allocator.saturating_add(s.result_snapshots_bytes);
        line("  Result snapshots", s.result_snapshots_bytes, "")?;
        line(
            "  Other allocator",
            s.allocator_committed.saturating_sub(known),
            "",
        )?;
        line(
            "  Outside allocator",
            (s.process_private_bytes)
                .saturating_sub(s.allocator_committed)
                .saturating_sub(indexes - in_allocator),
            "",
        )?;
    }
    Ok(())
}

/// A FILETIME to the minute in `tz`: `2026-11-22 10:42`.
fn minute(filetime: i64, tz: &TimeZone) -> String {
    jiff::Timestamp::from_millisecond(filetime_to_unix_ms(filetime))
        .map(|ts| {
            ts.to_zoned(tz.clone())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| "an unknown time".into())
}

/// `n` and its noun, with thousands grouped: `1 entry`, `2,004,613 entries`.
fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", grouped(n), if n == 1 { one } else { many })
}

/// [`bytes`] for a right-aligned column: `B` takes the width of the other
/// units, so the digits of every row end at the same place.
fn column_bytes(n: u64) -> String {
    let text = bytes(n);
    if text.ends_with(" B") {
        text + " "
    } else {
        text
    }
}

/// A byte count in the smallest 1,024-based unit that prints it below
/// 1,000: `950 B`, `4.2 KB`, `192.0 MB`, `1.3 GB`. A count beyond that is
/// in TB.
pub fn bytes(n: u64) -> String {
    if n < 1_000 {
        return format!("{n} B");
    }
    let mut value = n as f64 / 1024.0;
    let mut unit = "KB";
    for larger in ["MB", "GB", "TB"] {
        // One decimal would print 999.95 as 1000.0.
        if value < 999.95 {
            break;
        }
        value /= 1024.0;
        unit = larger;
    }
    format!("{value:.1} {unit}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::filetime::unix_ms_to_filetime;
    use crate::proto::{CallerSees, IndexPages, MemPair, VolumeMemory, WritesStatus};

    fn volume(mount: &str, phase: VolumePhase, entries: u64) -> VolumeStatus {
        VolumeStatus {
            guid: String::new(),
            mounts: vec![mount.to_owned()],
            phase,
            progress: None,
            entries,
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
            memory: VolumeMemory::default(),
            writes: None,
        }
    }

    /// A volume in its first build shows how far the build is, not the two
    /// entries of its stand-in index, and a failed one still says why.
    #[test]
    fn each_volume_shows_its_own_progress_and_failure() {
        let status = DaemonStatus {
            volumes: vec![
                VolumeStatus {
                    progress: Some(IndexProgress::Scanning {
                        entries: 1_346_173,
                        percent: Some(54),
                    }),
                    ..volume(r"C:\", VolumePhase::Bootstrapping, 2)
                },
                VolumeStatus {
                    journal_max_bytes: Some(64 << 20),
                    orphans: Some(3),
                    stale_slots: 166,
                    delete_of_unknown: 1_229,
                    memory: VolumeMemory {
                        entries: MemPair {
                            used: 34_600_000,
                            alloc: 39_200_000,
                        },
                        ..VolumeMemory::default()
                    },
                    writes: Some(WritesStatus {
                        counted_since: unix_ms_to_filetime(1_797_634_260_000),
                        rows: 13,
                        size: 20_972,
                        low_writes: 0,
                        low_bytes: 0,
                    }),
                    ..volume(r"V:\", VolumePhase::Live, 335_561)
                },
                volume(
                    r"X:\",
                    VolumePhase::Failed {
                        reason: "the device is not ready".into(),
                    },
                    0,
                ),
            ],
            volumes_incomplete: true,
            process_working_set: 206_100_000,
            process_private_bytes: 212_400_000,
            allocator_committed: 33_600_000,
            result_snapshots_bytes: 0,
            index_pages: Some(IndexPages {
                held: 175_900_000,
                locked: 175_900_000,
            }),
            include: Default::default(),
            left_out: Vec::new(),
            caller_sees: CallerSees::EveryFile,
            links: None,
            ntfs_memory: None,
        };
        let mut report = Vec::new();
        write_status(&status, &TimeZone::UTC, &mut report).unwrap();
        assert_eq!(
            String::from_utf8(report).unwrap(),
            r"Service   1 of 3 volumes ready

Volume  State           Entries  Index memory  Journal  Writes counted since
C:\     indexing 54%  1,346,173             -        -  -
V:\     live            335,561       37.4 MB  64.0 MB  2026-12-18 22:51
X:\     failed                0          0 B         -  -

V:\
  Paths         3 entries with no full path, below a folder the index does not
                hold or in a loop of folders; searches leave such entries out
  Drift           166 stale slots
                1,229 unknown deletes

X:\
  Failed        the device is not ready

Memory                 202.6 MB
  Indexes              167.8 MB   all locked in RAM
  Result snapshots         0 B
  Other allocator       32.0 MB
  Outside allocator      2.8 MB
"
        );
    }
}
