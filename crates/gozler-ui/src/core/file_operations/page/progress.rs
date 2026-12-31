//! The progress on the File operations page (DESIGN.md: What the queue and its
//! failed files say): everything on the open tab, the operation at work and its
//! current file, each in a row of its own, and how fast all of it goes.

use super::*;

/// The least seconds that a file takes to get a name and a bar. Smaller ones
/// change too fast to read.
const LONG: f64 = 3.0;

/// A row of the progress. Each text has one column on both tabs, and an empty
/// one leaves its place empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Line {
    /// "All copies and moves", "Copying Music", the name of the current file,
    /// or the folder of small ones.
    pub(crate) name: String,
    /// "to D:\Backup", after the name where both have room.
    pub(crate) target: String,
    pub(crate) tip: String,
    /// "120 of 340 items".
    pub(crate) items: String,
    /// "18.8 GB of 88.3 GB"; empty when no bytes move.
    pub(crate) size: String,
    /// "9 min left", or why there is no time.
    pub(crate) time: String,
    /// What the time leaves out.
    pub(crate) time_tip: String,
    /// "38%", or empty without a total.
    pub(crate) share: String,
    pub(crate) bar: Option<Bar>,
    /// The yellow piece that waits for a drive that does not answer.
    pub(crate) gap: Option<Gap>,
    pub(crate) gap_tip: String,
    pub(crate) paused: bool,
}

/// How fast everything that runs on the open tab goes together; empty until
/// that is measured.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Fast {
    /// "143 MB/s"; empty for deletes, which move no bytes.
    pub(crate) speed: String,
    /// "177 IOPS".
    pub(crate) iops: String,
    pub(crate) tip: String,
}

fn share_of(words: &Words, bar: Option<Bar>) -> String {
    match bar {
        Some(Bar::Measured(measure)) => percent(words, measure),
        Some(Bar::Moving) | None => String::new(),
    }
}

/// "120 of 340 items", or "120 items" without a total.
fn items_text(words: &Words, done: u64, total: Option<u64>) -> String {
    match total {
        Some(total) => {
            let done = words.numbers.integer(done);
            words.count("file_operations.items_of", total, &[&done])
        }
        None => words.count("file_operations.size_items", done, &[]),
    }
}

/// "18.8 GB of 88.3 GB", or "18.8 GB" without a total.
fn size_text(words: &Words, done: u64, total: Option<u64>) -> String {
    let size = |n| bytes(words.strings, words.numbers, n);
    match total {
        Some(0) => String::new(),
        Some(total) => {
            (words.strings).format("file_operations.bytes_of", &[&size(done), &size(total)])
        }
        None if done == 0 => String::new(),
        None => size(done),
    }
}

impl Page {
    /// The rows of the progress, in their fixed order: everything on the open
    /// tab, the operation at work, and its current file.
    pub(super) fn progress(&self, words: &Words, now: &Now) -> [Option<Line>; 3] {
        let pool = self.pool(now);
        if pool.is_empty() {
            return Default::default();
        }
        if !pool.iter().any(|one| is_live(one)) {
            // The row goes on with what it counted while the work went on.
            let counted: Vec<&Operation> = (pool.iter().copied())
                .filter(|one| now.counts(self.tab).has(one.id))
                .collect();
            let pool = if counted.is_empty() { pool } else { counted };
            return [Some(self.result(words, &pool)), None, None];
        }
        let work =
            (self.at_work(&now.listed)).or_else(|| pool.iter().copied().find(|one| is_live(one)));
        [
            Some(self.whole(words, now, &pool)),
            work.map(|one| self.operation(words, one, now)),
            work.and_then(|one| self.file(words, one)),
        ]
    }

    /// The operations in the list of the open tab.
    fn pool<'a>(&self, now: &'a Now) -> Vec<&'a Operation> {
        (now.listed.iter())
            .filter(|one| self.tab.lists(one))
            .collect()
    }

    /// The row's name of everything on the open tab.
    fn all(&self, words: &Words) -> String {
        words.text(match self.tab {
            Tab::Queue => "operations_page.whole",
            Tab::Deletes => "operations_page.all_deletes",
        })
    }

    fn whole(&self, words: &Words, now: &Now, pool: &[&Operation]) -> Line {
        let batch = now.counts(self.tab);
        let known = batch.known();
        let bar = Some(batch.bar());
        let blocked: Vec<&Operation> = (pool.iter().copied())
            .filter(|one| is_blocked(one))
            .collect();
        let drives = silent_drives(blocked.iter().copied());
        let (count, drives) = (drives.len() as u64, list(words, &drives));
        let has_run = || pool.iter().any(|one| is_live(one) && self.has_run(one));
        let left = whole_time(now, pool, batch).map(|time| time_text(words, time));
        let time = match (known.unknown, left) {
            (0, Some(left)) => words.strings.format("operations_page.time", &[&left]),
            (1.., _) if has_run() => {
                words.count("operations_page.totals_unknown", known.unknown, &[])
            }
            _ => String::new(),
        };
        let waits: u64 = blocked.iter().filter_map(|one| bytes_left(one)).sum();
        let gap = batch.gap();
        Line {
            name: self.all(words),
            items: items_text(words, known.done.items, known.total.map(|all| all.items)),
            size: match self.tab {
                Tab::Queue => size_text(words, known.done.bytes, known.total.map(|all| all.bytes)),
                Tab::Deletes => String::new(),
            },
            time_tip: match count > 0 && known.unknown == 0 && !time.is_empty() {
                true => words.count("operations_page.time_leaves", count, &[&drives]),
                false => String::new(),
            },
            time,
            share: share_of(words, bar),
            bar,
            gap_tip: match (gap, waits) {
                (None, _) => String::new(),
                (Some(_), 0) => words.count("operations_page.yellow", count, &[&drives]),
                (Some(_), waits) => {
                    let waits = bytes(words.strings, words.numbers, waits);
                    words.count("operations_page.yellow_amount", count, &[&drives, &waits])
                }
            },
            gap,
            ..Line::default()
        }
    }

    /// The row of `operation`, which is not done.
    fn operation(&self, words: &Words, operation: &Operation, now: &Now) -> Line {
        let work = &*retries::work(operation);
        let (done, total) = match &work.state {
            State::Running(running) => match done_of(running) {
                Some((done, total)) => (done, Some(total)),
                None => {
                    let done = Total {
                        items: running.items,
                        bytes: running.bytes + running.passed,
                    };
                    (done, None)
                }
            },
            State::Waiting { total, .. } => (Total::default(), *total),
            State::Prepared(prepared) => (Total::default(), prepared.total),
            _ => (Total::default(), None),
        };
        let bar = match &work.state {
            State::Running(running) => measure_of(running).map(Bar::Measured),
            _ => None,
        };
        let left = match &work.state {
            State::Running(running) => {
                (now.speed(operation)).and_then(|speed| remaining(running, speed))
            }
            _ => None,
        };
        let runs = runs(operation);
        let name = match runs {
            true => self.does(words, operation),
            false => name(words, &work.request),
        };
        let target = target_of(&work.request).filter(|_| is_transfer(&work.request));
        let target = target.map_or_else(String::new, |folder| {
            (words.strings).format("operations_page.to_folder", &[&folder])
        });
        let moves = is_transfer(&work.request)
            && !matches!(&work.state, State::Running(running) if running.renames);
        Line {
            tip: match target.is_empty() {
                true => name.clone(),
                false => format!("{name} {target}"),
            },
            name,
            target,
            items: items_text(words, done.items, total.map(|all| all.items)),
            size: match moves {
                true => size_text(words, done.bytes, total.map(|all| all.bytes)),
                false => String::new(),
            },
            time: match left {
                _ if !runs => words.text(state_key(operation)),
                Some(left) => {
                    (words.strings).format("operations_page.time", &[&time_text(words, left)])
                }
                None if lacks_total(work) && self.has_run(operation) => {
                    words.text("file_operations.total_unknown")
                }
                None => String::new(),
            },
            share: share_of(words, bar),
            gap: bar.filter(|_| is_blocked(operation)).map(Gap::rest),
            bar,
            paused: matches!(&work.state, State::Running(running) if held(running).is_some()),
            ..Line::default()
        }
    }

    /// "Copying Music", of `operation`, which runs.
    fn does(&self, words: &Words, operation: &Operation) -> String {
        let State::Running(running) = retries::state(operation) else {
            return String::new();
        };
        match retries::shown(operation) {
            _ if running.phase == gozler_fileops::RunningPhase::Comparing => {
                words.text("sync.comparing")
            }
            Some(retry) => {
                let subject = retries::subject(words, retry);
                (words.strings).format(
                    "file_operations.running_label",
                    &[words.strings.text(doing_key(operation, running)), &subject],
                )
            }
            None => doing_line(words.strings, words.numbers, &operation.request),
        }
    }

    /// The row of the file that `operation` works on: its name and its own bar
    /// when it is long, else only the folder. `None` for the one file of an
    /// operation, whose row says all of it.
    fn file(&self, words: &Words, operation: &Operation) -> Option<Line> {
        let State::Running(running) = retries::state(operation) else {
            return None;
        };
        let current = running.current.as_ref()?;
        if running.total.is_some_and(|total| total.items <= 1) {
            return None;
        }
        let source = text_of(&current.source);
        if self.long.as_ref() != Some(&current.source) {
            let folder = parent_of(&source);
            return Some(Line {
                name: (words.strings).format("operations_page.in_folder", &[folder]),
                tip: folder.to_owned(),
                ..Line::default()
            });
        }
        let bar = Some(Bar::Measured(Measure {
            done: current.done,
            total: current.size,
        }));
        Some(Line {
            name: name_of(&source).to_owned(),
            tip: match &current.destination {
                Some(destination) => format!("{source}\n→ {}", text_of(destination)),
                None => source.clone(),
            },
            size: size_text(words, current.done, Some(current.size)),
            share: share_of(words, bar),
            bar,
            gap: bar.filter(|_| is_blocked(operation)).map(Gap::rest),
            paused: held(running).is_some(),
            ..Line::default()
        })
    }

    /// Notes whether the current file is a long one, which it then stays, also
    /// when the speed changes.
    pub(super) fn follow_file(&mut self, now: &Now) {
        let current = self.at_work(&now.listed).and_then(|operation| {
            let State::Running(running) = retries::state(operation) else {
                return None;
            };
            Some((running.current.as_ref()?, now.speed(operation)))
        });
        let Some((current, speed)) = current else {
            self.long = None;
            return;
        };
        if self.long.as_ref() == Some(&current.source) {
            return;
        }
        let is_long = speed
            .is_some_and(|speed| speed.bytes > 0.0 && current.size as f64 > speed.bytes * LONG);
        self.long = is_long.then(|| current.source.clone());
    }

    /// What `operation`, which ended, did, and what it was asked to do;
    /// `None` for that when it stopped before its total was known.
    pub(super) fn came_to(&self, operation: &Operation) -> Option<(Total, Option<Total>)> {
        let State::Ended(outcome) = &operation.state else {
            return None;
        };
        let done = Total {
            items: outcome.completed,
            bytes: outcome.bytes,
        };
        if outcome.end != End::Complete {
            let Some(&(reached, total)) = self.reached.get(&operation.id) else {
                return Some((done, None));
            };
            // A Retry can have done more since.
            let done = most(done, reached);
            let within = |total: Total| Total {
                items: done.items.min(total.items),
                bytes: done.bytes.min(total.bytes),
            };
            return Some((total.map_or(done, within), total));
        }
        let left = self.tallies.get(&operation.id);
        let left = Total {
            items: left.map_or(0, |left| left.source.len() as u64),
            bytes: left.map_or(0, |left| left.bytes),
        };
        // Its outcome leaves out what was at the destination already, such as
        // what it did before Continue.
        let known = Total {
            items: done.items + left.items,
            bytes: done.bytes + left.bytes,
        };
        let total = match self.reached.get(&operation.id) {
            Some(&(reached, total)) => total.unwrap_or(most(known, reached)),
            None => known,
        };
        let done = Total {
            items: total.items.saturating_sub(left.items),
            bytes: total.bytes.saturating_sub(left.bytes),
        };
        Some((done, Some(total)))
    }

    /// The row of everything on the open tab once nothing of `pool` goes on.
    fn result(&self, words: &Words, pool: &[&Operation]) -> Line {
        let (mut done, mut total) = (Total::default(), Total::default());
        let mut unknown = 0;
        for (did, all) in pool.iter().filter_map(|one| self.came_to(one)) {
            done.items += did.items;
            done.bytes += did.bytes;
            // One without a total adds what it did.
            total.items += all.unwrap_or(did).items;
            total.bytes += all.unwrap_or(did).bytes;
            unknown += u64::from(all.is_none());
        }
        let by_bytes = self.tab == Tab::Queue && total.bytes > 0;
        let measure = match by_bytes {
            true => Measure {
                done: done.bytes,
                total: total.bytes,
            },
            false => Measure {
                done: done.items,
                total: total.items,
            },
        };
        let (bytes_short, items_short) = (
            total.bytes.saturating_sub(done.bytes),
            total.items.saturating_sub(done.items),
        );
        let is_short = bytes_short > 0 || items_short > 0;
        let all = |fits: fn(&Operation) -> bool| pool.iter().all(|one| fits(one));
        let time = if all(is_interrupted) {
            words.text("file_operations.interrupted")
        } else if all(is_cancelled) {
            words.text("file_operations.cancelled")
        } else if is_short {
            let amount = match by_bytes && bytes_short > 0 {
                true => bytes(words.strings, words.numbers, bytes_short),
                false => words.numbers.integer(items_short),
            };
            (words.strings).format("operations_page.amount_not_done", &[&amount])
        } else if unknown > 0 {
            words.count("operations_page.totals_unknown", unknown, &[])
        } else {
            words.text("operations_page.finished")
        };
        // A full bar says that everything was done.
        let bar = (measure.total > 0 && unknown == 0).then(|| {
            Bar::Measured(match is_short {
                true => short_of(measure),
                false => measure,
            })
        });
        Line {
            name: self.all(words),
            // What was only interrupted counted nothing.
            items: match total.items {
                0 => String::new(),
                all => items_text(words, done.items, (unknown == 0).then_some(all)),
            },
            size: match self.tab {
                Tab::Queue => size_text(words, done.bytes, (unknown == 0).then_some(total.bytes)),
                Tab::Deletes => String::new(),
            },
            time,
            share: share_of(words, bar),
            bar,
            ..Line::default()
        }
    }

    pub(super) fn fast(&self, words: &Words, now: &Now) -> Fast {
        let speeds: Vec<Speed> = (self.pool(now).into_iter())
            .filter(|one| runs(one) && self.lasts(one))
            .filter_map(|one| now.speed(one))
            .collect();
        if speeds.is_empty() {
            return Fast::default();
        }
        // Each as its row rounds it, so the rows add up to the sum.
        let iops: f64 = speeds.iter().map(|speed| speed.iops.round()).sum();
        let moved: f64 = speeds.iter().map(|speed| speed.bytes).sum();
        Fast {
            speed: match self.tab {
                Tab::Queue => bytes_per_second(words.strings, words.numbers, moved),
                Tab::Deletes => String::new(),
            },
            iops: iops_text(words.strings, words.numbers, iops),
            tip: words.text(match self.tab {
                Tab::Queue => "operations_page.fast_tip",
                Tab::Deletes => "operations_page.fast_deletes_tip",
            }),
        }
    }
}

/// How long everything in `pool` still needs, without what waits for a drive
/// that does not answer. Drives work side by side, so it is never less than
/// the longest of the operations. `None` when it can't be told.
fn whole_time(now: &Now, pool: &[&Operation], batch: &Batch) -> Option<Duration> {
    let (left, is_bytes) = batch.left().filter(|(left, _)| *left > 0)?;
    let (mut together, mut longest) = (0.0, Duration::ZERO);
    for operation in pool {
        let (State::Running(running), Some(speed)) =
            (retries::state(operation), now.speed(operation))
        else {
            continue;
        };
        if moves_bytes(running) == is_bytes {
            together += if is_bytes { speed.bytes } else { speed.items };
        }
        longest = longest.max(remaining(running, speed).unwrap_or_default());
    }
    let all = (together > 0.0)
        .then(|| Duration::try_from_secs_f64(left as f64 / together).ok())
        .flatten()?;
    Some(all.max(longest))
}
