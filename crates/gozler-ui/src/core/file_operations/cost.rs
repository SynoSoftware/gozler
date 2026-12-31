//! What a copy or a move costs, in words (DESIGN.md: Copy and Move): the
//! files that it replaces, the files that a move leaves behind and what it
//! uses of the drive. The dialog and the File operations page both say it
//! from here.

use super::page::Value;
use super::*;
use gozler_fileops::{Amount, Classes, Drive, Facts, Policy};

/// Why an icon stands before a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sign {
    Info,
    Warning,
}

/// A fact in words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) text: String,
    pub(crate) sign: Option<Sign>,
    pub(crate) tip: String,
}

impl Line {
    pub(super) fn plain(text: String) -> Line {
        Line {
            text,
            ..Line::default()
        }
    }

    pub(super) fn signed(sign: Sign, text: String, tip: String) -> Line {
        Line {
            text,
            sign: Some(sign),
            tip,
        }
    }
}

/// The sums over the entries that go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cost {
    policy: Policy,
    replaces: Classes,
    stays: Classes,
    uses: Amount,
    /// A copy gets a number under every rule, because its name is taken.
    numbered: bool,
    drive: Option<Drive>,
}

/// An amount as a sentence can give it.
enum Said {
    Nothing,
    Unknown,
    /// The key of the words around the number, and the number.
    Number(Option<&'static str>, u64),
}

impl Said {
    /// Nothing for an amount of at most 0, because a copy that frees room
    /// uses none.
    fn of(amount: Amount) -> Said {
        let positive = |n: i64| u64::try_from(n).unwrap_or_default();
        match amount.most {
            Some(most) if most <= 0 => Said::Nothing,
            Some(most) if most == amount.least => Said::Number(None, positive(most)),
            Some(most) => Said::Number(Some("cost.up_to"), positive(most)),
            None if amount.least <= 0 => Said::Unknown,
            None => Said::Number(Some("cost.over"), positive(amount.least)),
        }
    }

    /// As [`Said::of`], for a number of files, which says "Up to" only when
    /// at least one is certain.
    fn count(amount: Amount) -> Said {
        if amount.least <= 0 && amount.exact().is_none() {
            Said::Unknown
        } else {
            Said::of(amount)
        }
    }

    /// The number written by `write`, within its words.
    fn text(&self, words: &Words, write: impl Fn(u64) -> String) -> Option<String> {
        match self {
            Said::Nothing | Said::Unknown => None,
            Said::Number(None, n) => Some(write(*n)),
            Said::Number(Some(frame), n) => Some(words.strings.format(frame, &[&write(*n)])),
        }
    }
}

/// Those of `counts` that are known and not 0, each with its counted text.
pub(super) fn counted(words: &Words, counts: &[(Amount, &str)]) -> Vec<String> {
    (counts.iter())
        .filter_map(|&(count, key)| Said::count(count).text(words, |n| words.count(key, n, &[])))
        .collect()
}

/// `parts` as one sentence: only the first keeps its capital.
pub(super) fn sentence(words: &Words, parts: Vec<String>) -> String {
    let mut parts = parts.into_iter();
    let first = parts.next().unwrap_or_default();
    parts.fold(first, |all, part| {
        let mut rest = part.chars();
        let part: String = (rest.next().into_iter().flat_map(char::to_lowercase))
            .chain(rest)
            .collect();
        words
            .strings
            .format("operations_page.comma", &[&all, &part])
    })
}

fn total(classes: Classes) -> Amount {
    classes.older + classes.newer + classes.same + classes.resized
}

impl Cost {
    /// Of the entries of `facts` whose index `goes`.
    pub(crate) fn of(facts: &Facts, policy: Policy, goes: impl Fn(usize) -> bool) -> Cost {
        let going = || {
            (facts.entries.iter().enumerate())
                .filter(|(at, _)| goes(*at))
                .map(|(_, entry)| entry)
        };
        Cost {
            policy,
            replaces: going().map(|entry| entry.replaces(policy)).sum(),
            stays: going().map(|entry| entry.stays(policy)).sum(),
            uses: going().map(|entry| entry.uses(policy)).sum(),
            numbered: policy != Policy::Skip && going().any(|entry| entry.numbered()),
            drive: facts.drive.clone(),
        }
    }

    /// Of an operation of the queue, whose own bytes the room lacks already.
    pub(crate) fn of_queued(facts: &Facts, policy: Policy) -> Cost {
        Cost::of(facts, policy, |_| true).queued()
    }

    /// Once its operation is in the queue.
    pub(crate) fn queued(mut self) -> Cost {
        if let Some(drive) = &mut self.drive {
            drive.room = None;
        }
        self
    }

    /// "82 older files, 6 newer stay". A move says what stays in a line of
    /// its own ([`Cost::stays`]).
    pub(crate) fn replaces(&self, words: &Words, moves: bool) -> Line {
        let gone = self.replaces;
        let replaced = total(gone);
        if replaced.exact() == Some(0) {
            let gets_number =
                self.policy == Policy::KeepBoth && !moves && total(self.stays).most != Some(0);
            if gets_number || self.numbered {
                return Line::plain(words.text("cost.numbered"));
            }
            let nothing = vec![words.text("cost.nothing")];
            return Line::plain(self.with_staying(words, nothing, moves));
        }
        let parts = counted(
            words,
            &[
                (gone.newer, "cost.newer_files"),
                (gone.older, "cost.older_files"),
                (gone.same + gone.resized, "cost.other_files"),
            ],
        );
        if parts.is_empty() {
            let unknown = match self.policy {
                Policy::UpdateNewer => "cost.older_unknown",
                _ => "cost.changed_unknown",
            };
            let text = self.with_staying(words, vec![words.text(unknown)], moves);
            return Line::signed(Sign::Info, text, words.text("cost.unknown_tip"));
        }
        let text = self.with_staying(words, parts, moves);
        if gone.newer.least > 0 {
            Line::signed(Sign::Warning, text, words.text("cost.newer_tip"))
        } else if gone.newer.exact().is_none() {
            Line::signed(Sign::Info, text, words.text("cost.newer_unknown_tip"))
        } else {
            Line::plain(text)
        }
    }

    /// `parts` with what the rule leaves at the destination of a copy.
    fn with_staying(&self, words: &Words, mut parts: Vec<String>, moves: bool) -> String {
        if !moves {
            parts.extend(match self.policy {
                Policy::UpdateNewer => counted(
                    words,
                    &[
                        (self.stays.newer, "cost.newer_stay"),
                        (self.stays.resized, "cost.other_stay"),
                    ],
                ),
                Policy::Skip => counted(words, &[(total(self.stays), "cost.files_stay")]),
                Policy::UpdateChanged | Policy::Replace | Policy::KeepBoth => Vec::new(),
            });
        }
        sentence(words, parts)
    }

    /// Of a move, the files that stay at the source, because a file is at
    /// the destination already.
    pub(crate) fn stays(&self, words: &Words) -> Line {
        let stays = self.stays;
        let nothing = self.policy == Policy::KeepBoth || total(stays).exact() == Some(0);
        if nothing {
            return Line::plain(words.text("cost.nothing"));
        }
        let parts = counted(
            words,
            &[
                (stays.newer, "cost.newer_there"),
                (stays.older, "cost.older_there"),
                (stays.same, "cost.same_there"),
                (stays.resized, "cost.other_there"),
            ],
        );
        let text = if parts.is_empty() {
            words.text("cost.there_unknown")
        } else {
            sentence(words, parts)
        };
        Line::signed(Sign::Info, text, words.text("cost.stays_tip"))
    }

    /// "88.3 GB, 4% of D:", or "41.7 GB, 16.1 GB too much".
    pub(crate) fn uses(&self, words: &Words) -> Line {
        let size = |n| bytes(words.strings, words.numbers, n);
        let said = Said::of(self.uses);
        let Some(amount) = said.text(words, size) else {
            return match said {
                Said::Unknown => Line::signed(
                    Sign::Info,
                    words.text("cost.unknown"),
                    words.text("cost.unknown_tip"),
                ),
                _ => Line::plain(words.text("cost.nothing")),
            };
        };
        let Some(drive) = &self.drive else {
            return Line::plain(amount);
        };
        let name = text_of(&drive.name);
        let room = drive.room.map(|room| (room, size(room)));
        // What is certain does not fit, against what may not.
        let least = u64::try_from(self.uses.least).unwrap_or_default();
        if let Some((room, room_text)) = &room
            && least > *room
        {
            let missing = size(least - room);
            return Line::signed(
                Sign::Warning,
                (words.strings).format("cost.too_much", &[&amount, &missing]),
                (words.strings).format("cost.room_tip", &[&name, room_text]),
            );
        }
        let text = match self.share(words) {
            Some(share) => (words.strings).format("cost.uses", &[&amount, &share, &name]),
            None => amount,
        };
        match room {
            Some((room, room_text)) if self.number() > room => Line::signed(
                Sign::Warning,
                text,
                (words.strings).format("cost.tight_tip", &[&name, &room_text]),
            ),
            _ => Line::plain(text),
        }
    }

    /// The bytes that [`Cost::uses`] names.
    fn number(&self) -> u64 {
        match Said::of(self.uses) {
            Said::Number(_, n) => n,
            Said::Nothing | Said::Unknown => 0,
        }
    }

    /// The part of the whole drive, "4%", or "<1%".
    fn share(&self, words: &Words) -> Option<String> {
        let size = (self.drive.as_ref()?.size).filter(|&size| size > 0)?;
        let percent = self.number() as f64 * 100.0 / size as f64;
        let number = if percent < 1.0 {
            "<1".to_owned()
        } else {
            words.numbers.integer(percent.round() as u64)
        };
        Some((words.strings).format("file_operations.percent", &[&number]))
    }

    /// [`Cost::uses`] in the columns of the page.
    pub(super) fn uses_value(&self, words: &Words) -> Value {
        let size = |n| bytes(words.strings, words.numbers, n);
        let amount = Said::of(self.uses).text(words, size);
        match (amount, self.share(words), &self.drive) {
            (Some(amount), Some(share), Some(drive)) => {
                let name = text_of(&drive.name);
                let of = (words.strings).format("operations_page.share_of", &[&name]);
                Value::Parts([amount, share, of])
            }
            _ => Value::Text(self.uses(words).text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::tests::{English, english};

    fn exactly(n: i64) -> Amount {
        Amount {
            least: n,
            most: Some(n),
        }
    }

    fn between(least: i64, most: Option<i64>) -> Amount {
        Amount { least, most }
    }

    fn classes(older: Amount, newer: Amount) -> Classes {
        Classes {
            older,
            newer,
            same: exactly(0),
            resized: exactly(0),
        }
    }

    const GB: i64 = 1 << 30;

    /// Under `policy`, onto a drive of 2,000 GB with room for 100.
    fn cost(policy: Policy, replaces: Classes, uses: Amount) -> Cost {
        Cost {
            policy,
            replaces,
            stays: classes(exactly(0), exactly(0)),
            uses,
            numbered: false,
            drive: Some(Drive {
                name: PathBuf::from("D:"),
                size: Some(2000 * GB as u64),
                free: Some(150 * GB as u64),
                room: Some(100 * GB as u64),
                max_file: None,
            }),
        }
    }

    fn with_words<T>(read: impl FnOnce(&Words) -> T) -> T {
        read(&Words {
            strings: &english(),
            numbers: &English,
            windows: &|code| code.to_string(),
        })
    }

    /// A count that is not exact must say so: "12,000 older files" for a
    /// comparison that its time limit cut promises less loss than the copy
    /// does, and 0 for an unknown number promises none.
    #[test]
    fn replaces_says_how_exact_its_number_is() {
        let text = |older| {
            let cost = cost(Policy::UpdateNewer, classes(older, exactly(0)), exactly(GB));
            with_words(|words| cost.replaces(words, false).text)
        };
        assert_eq!(text(exactly(82)), "82 older files");
        assert_eq!(text(exactly(1)), "1 older file");
        assert_eq!(text(between(12_000, None)), "Over 12,000 older files");
        assert_eq!(text(between(3, Some(10))), "Up to 10 older files");
        assert_eq!(text(between(0, None)), "Older files, number not known");
        assert_eq!(text(between(0, Some(9))), "Older files, number not known");
        assert_eq!(text(exactly(0)), "Nothing");
    }

    /// Losing a newer file is the damage that the line exists to show, so it
    /// warns, and a rule that keeps the newer files says that they stay.
    #[test]
    fn replaces_warns_of_newer_files_and_says_which_stay() {
        let line = |cost: Cost, moves| with_words(|words| cost.replaces(words, moves));
        let both = classes(exactly(82), exactly(6));
        let lost = line(cost(Policy::UpdateChanged, both, exactly(GB)), false);
        assert_eq!(lost.text, "6 newer files, 82 older files");
        assert_eq!(lost.sign, Some(Sign::Warning));
        // The line itself names no newer file that may go.
        let cut = classes(between(1, None), between(0, None));
        let may_lose = line(cost(Policy::UpdateChanged, cut, exactly(GB)), false);
        assert_eq!(may_lose.text, "Over 1 older file");
        assert_eq!(may_lose.sign, Some(Sign::Info));

        let older = classes(exactly(82), exactly(0));
        let kept = Cost {
            stays: classes(exactly(0), between(6, None)),
            ..cost(Policy::UpdateNewer, older, exactly(GB))
        };
        let says = line(kept.clone(), false);
        assert_eq!(says.text, "82 older files, over 6 newer stay");
        assert_eq!(says.sign, None);
        // An unknown number of older files hides no known one.
        let unknown = Cost {
            replaces: classes(between(0, None), exactly(0)),
            ..kept.clone()
        };
        assert_eq!(
            line(unknown, false).text,
            "Older files, number not known, over 6 newer stay"
        );
        // A move says it in a line of its own.
        assert_eq!(line(kept.clone(), true).text, "82 older files");
        assert_eq!(
            with_words(|words| kept.stays(words).text),
            "Over 6 newer there"
        );
    }

    /// The price of the copy: a bound that reads as an exact size, or a copy
    /// that needs no room and names one, misleads the person who decides by
    /// it.
    #[test]
    fn uses_says_the_share_of_the_drive_and_how_exact_it_is() {
        let says = |uses| {
            let nothing = classes(exactly(0), exactly(0));
            with_words(|words| cost(Policy::UpdateNewer, nothing, uses).uses(words))
        };
        assert_eq!(says(exactly(88 * GB)).text, "88.0 GB, 4% of D:");
        assert_eq!(says(exactly(9 * GB)).text, "9.00 GB, <1% of D:");
        assert_eq!(says(between(40 * GB, None)).text, "Over 40.0 GB, 2% of D:");
        assert_eq!(
            says(between(0, Some(60 * GB))).text,
            "Up to 60.0 GB, 3% of D:"
        );
        assert_eq!(says(between(0, None)).text, "Not known");
        for free in [exactly(0), exactly(-GB), between(-GB, Some(0))] {
            assert_eq!(says(free).text, "Nothing");
        }
        // The queue takes 50 of the 150 GB that are free.
        let over = says(exactly(116 * GB));
        assert_eq!(over.text, "116 GB, 16.0 GB too much");
        assert_eq!(over.sign, Some(Sign::Warning));
        // It may fit, so it does not claim that it is too much.
        let tight = says(between(0, Some(160 * GB)));
        assert_eq!(tight.text, "Up to 160 GB, 8% of D:");
        assert_eq!(tight.sign, Some(Sign::Warning));
    }
}
