//! The `gozler --status` report.

use super::table::grouped;
use crate::output::filetime::filetime_to_unix_ms;
use crate::proto::{DaemonStatus, MemPair, WritesStatus};
use jiff::tz::TimeZone;
use std::io::{self, Write};

/// Writes the `--status` report: whether every volume is ready first, then
/// each volume with its details under labels, its times in `tz`.
///
/// # Errors
///
/// The error of writing to `out`.
pub fn write_status(s: &DaemonStatus, tz: &TimeZone, out: &mut impl Write) -> io::Result<()> {
    let ready = s.volumes.iter().filter(|v| v.phase.is_complete()).count();
    let entries: u64 = s.volumes.iter().map(|v| v.entries).sum();
    writeln!(
        out,
        "Service: {ready} of {} ready, {}",
        plural(s.volumes.len() as u64, "volume", "volumes"),
        plural(entries, "entry", "entries"),
    )?;
    if s.process_private_bytes > 0 {
        writeln!(
            out,
            "Memory: {} private, {} working set",
            bytes(s.process_private_bytes),
            bytes(s.process_working_set),
        )?;
        // Where the private bytes go: the indexes take pages of their own,
        // locked in RAM; the result snapshots live in the allocator, which
        // also holds other data and freed memory it has not returned yet;
        // the rest of the private bytes are outside both. A daemon that
        // reports no index pages keeps its indexes in the allocator. The
        // index pages show also without the allocator's figure, which only
        // the rest of the split needs.
        let (indexes, locked, in_allocator) = match s.index_pages {
            Some(pages) => {
                let locked = if pages.locked == pages.held {
                    ", all locked in RAM".to_owned()
                } else {
                    format!(", {} of them locked in RAM", bytes(pages.locked))
                };
                (pages.held, locked, 0)
            }
            None => {
                let indexes: u64 = (s.volumes.iter())
                    .filter_map(|v| v.memory.as_ref())
                    .map(|m| m.total().alloc)
                    .sum();
                (indexes, String::new(), indexes)
            }
        };
        let split = (s.allocator_committed > 0).then(|| {
            let known = in_allocator.saturating_add(s.result_snapshots_bytes);
            format!(
                "; result snapshots {}, other allocator memory {}, outside the allocator {}",
                bytes(s.result_snapshots_bytes),
                bytes(s.allocator_committed.saturating_sub(known)),
                bytes(
                    (s.process_private_bytes)
                        .saturating_sub(s.allocator_committed)
                        .saturating_sub(indexes - in_allocator)
                ),
            )
        });
        if s.index_pages.is_some() || split.is_some() {
            writeln!(
                out,
                "  indexes {}{locked}{}",
                bytes(indexes),
                split.unwrap_or_default()
            )?;
        }
    }
    for v in &s.volumes {
        writeln!(
            out,
            "\n{}  {}, {}",
            v.mounted().display_prefix(),
            v.phase,
            plural(v.entries, "entry", "entries"),
        )?;
        if v.metadata_pending {
            detail(
                out,
                "Sizes, dates",
                "some unknown: the size and date pass did not finish",
            )?;
        }
        // The journal's size is the replay horizon: everything older
        // than what it holds costs a full rescan on restart.
        if let Some(max) = v.journal_max_bytes {
            detail(out, "Journal", &format!("{} MiB", max / (1024 * 1024)))?;
        }
        if let Some(writes) = &v.writes {
            detail(out, "Writes", &writes_line(writes, tz))?;
        }
        // `allocated` above `used` is capacity slack.
        if let Some(m) = &v.memory {
            let total = m.total();
            detail(
                out,
                "Index memory",
                &format!("{} of {} allocated", bytes(total.used), bytes(total.alloc)),
            )?;
            if total.used > 0 {
                let part = |name: &str, p: &MemPair| format!("{name} {}", bytes(p.used));
                detail(
                    out,
                    "",
                    &format!(
                        "{}, {}, {}",
                        part("entries", &m.entries),
                        part("names", &m.arena_raw),
                        part("folded names", &m.arena_folded)
                    ),
                )?;
                let mut line = format!(
                    "{} ({}), {}, {}, {}",
                    part("file IDs", &m.frn_map),
                    m.frn_map_kind,
                    part("name tables", &m.name_tables),
                    part("folders", &m.dir_children),
                    part("permissions", &m.descriptors)
                );
                // An older service does not report them.
                for (name, p) in [
                    ("writes", &m.writes),
                    ("copies into themselves", &m.repeats),
                ] {
                    if let Some(p) = p {
                        line.push_str(&format!(", {}", part(name, p)));
                    }
                }
                detail(out, "", &line)?;
            }
        }
        // The drift counters are the only outward sign that the index and
        // the volume have diverged, so each shows whenever it is not zero.
        let mut links = Vec::new();
        if let Some(unread) = v.unread_links.filter(|&n| n > 0) {
            links.push(format!(
                "{} whose names could not be read yet; the service reads them again, and until then some names may be stale",
                plural(unread, "file", "files")
            ));
        }
        if v.link_reconciles_dropped > 0 {
            links.push(format!(
                "{} whose names could not be read; their names may be stale until the next rescan",
                plural(v.link_reconciles_dropped, "file", "files")
            ));
        }
        for (at, line) in links.iter().enumerate() {
            detail(out, if at == 0 { "Hard links" } else { "" }, line)?;
        }
        if v.unread_folders > 0 {
            detail(
                out,
                "Permissions",
                &format!(
                    "{} whose permissions are not read yet or could not be read; such a folder's contents stay hidden from users who do not see every file until the service reads its permissions",
                    plural(v.unread_folders, "folder", "folders")
                ),
            )?;
        }
        if let Some(orphans) = v.orphans.filter(|&n| n > 0) {
            detail(
                out,
                "Paths",
                &format!(
                    "{} with no full path, below a folder the index does not hold or in a loop of folders; searches leave such entries out",
                    plural(orphans, "entry", "entries")
                ),
            )?;
        }
        // Not `placeholders_created`: a build makes and fills most of them.
        let drift: Vec<String> = [
            (v.stale_slots, "stale slot", "stale slots"),
            (v.delete_of_unknown, "unknown delete", "unknown deletes"),
        ]
        .into_iter()
        .filter(|&(n, _, _)| n > 0)
        .map(|(n, one, many)| plural(n, one, many))
        .collect();
        if !drift.is_empty() {
            detail(out, "Drift", &drift.join(", "))?;
        }
    }
    Ok(())
}

/// From when a volume's writes are counted, how full its table is, and how
/// low its values may be: `counted since 2026-11-22 10:42, 1,204 of 65,536
/// rows, values may be up to 3 writes and 40.0 MB low`.
fn writes_line(writes: &WritesStatus, tz: &TimeZone) -> String {
    let since = jiff::Timestamp::from_millisecond(filetime_to_unix_ms(writes.counted_since))
        .map(|ts| {
            ts.to_zoned(tz.clone())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| "an unknown time".into());
    let mut line = format!(
        "counted since {since}, {} of {} rows",
        grouped(writes.rows.into()),
        grouped(writes.size.into()),
    );
    let mut low = Vec::new();
    if writes.low_writes > 0 {
        low.push(plural(writes.low_writes, "write", "writes"));
    }
    if writes.low_bytes > 0 {
        low.push(bytes(writes.low_bytes));
    }
    if !low.is_empty() {
        line.push_str(&format!(", values may be up to {} low", low.join(" and ")));
    }
    line
}

/// One labelled line under a volume in the `--status` report.
fn detail(out: &mut impl Write, label: &str, value: &str) -> io::Result<()> {
    writeln!(out, "  {label:<14}{value}")
}

/// `n` and its noun, with thousands grouped: `1 entry`, `2,004,613 entries`.
fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", grouped(n), if n == 1 { one } else { many })
}

/// A byte count in the largest decimal unit that keeps it at least 1:
/// `950 B`, `4.2 KB`, `192.0 MB`, `1.3 GB`.
pub fn bytes(n: u64) -> String {
    match n {
        0..1_000 => format!("{n} B"),
        1_000..1_000_000 => format!("{:.1} KB", n as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", n as f64 / 1e6),
        _ => format!("{:.1} GB", n as f64 / 1e9),
    }
}
