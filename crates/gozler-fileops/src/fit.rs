//! What an entry takes of a drive, which selected entries go there, and what
//! the operations of the queue will still write to it. All work on plain
//! numbers, so the dialog and the engine decide the same.

use std::ops::Add;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Why an entry cannot go to a drive.
///
/// The names are a saved format, as [`crate::Reason`]'s are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NoFit {
    /// It needs more than the entries before it left.
    NoSpace,
    /// It is a file larger than the drive's file system holds.
    FileTooLarge,
}

/// A number of files or bytes, by what is known of it. Amounts add up, so
/// the sum of several entries says the same of their sum. The default is a
/// number of which nothing is known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Amount {
    pub least: i64,
    /// `None` when nothing bounds it.
    pub most: Option<i64>,
}

impl Amount {
    pub(crate) fn exactly(number: i64) -> Amount {
        Amount {
            least: number,
            most: Some(number),
        }
    }

    /// The number, when it is known exactly.
    pub fn exact(self) -> Option<i64> {
        self.most.filter(|&most| most == self.least)
    }
}

impl Add for Amount {
    type Output = Amount;

    fn add(self, other: Amount) -> Amount {
        Amount {
            least: self.least.saturating_add(other.least),
            most: (self.most.zip(other.most)).map(|(a, b)| a.saturating_add(b)),
        }
    }
}

impl std::iter::Sum for Amount {
    fn sum<I: Iterator<Item = Amount>>(amounts: I) -> Amount {
        amounts.fold(Amount::exactly(0), Add::add)
    }
}

/// How an entry gets to the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Arrival {
    Copied,
    /// Within one volume that can share the blocks of a file, so it takes no
    /// more than its size, and mostly nothing.
    Cloned,
    /// A move within one volume.
    Renamed,
}

impl Arrival {
    /// What the drive loses to an entry whose files to write hold `bytes`: the
    /// bytes written less the `replaced` bytes of the files that they replace,
    /// so it can be negative.
    pub(crate) fn uses(self, bytes: Amount, replaced: i64) -> Amount {
        let written = match self {
            Arrival::Copied => bytes,
            Arrival::Cloned => Amount { least: 0, ..bytes },
            Arrival::Renamed => Amount::exactly(0),
        };
        written + Amount::exactly(-replaced)
    }
}

/// What an entry needs of a drive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Need {
    /// What the drive loses ([`Arrival::uses`]).
    pub(crate) bytes: Amount,
    /// The size of an entry that is a file and is written.
    pub(crate) file: Option<u64>,
}

impl Need {
    /// Of an entry that takes `bytes`; `file` is its size when it is a file.
    /// One that is not written meets no limit for a file.
    pub(crate) fn new(bytes: Amount, file: Option<u64>) -> Need {
        Need {
            bytes,
            file: file.filter(|_| bytes != Amount::exactly(0)),
        }
    }

    /// The part of its bytes that is certain. Replaced files give their room
    /// back only when the bytes written are known exactly.
    pub(crate) fn known(self) -> i64 {
        (self.bytes.exact()).unwrap_or(self.bytes.least.max(0))
    }
}

/// What a drive has for a copy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Space {
    /// The free space less what the operations before it will still write
    /// there. `None` when it cannot be read, and then it refuses nothing.
    pub(crate) room: Option<u64>,
    /// The most bytes that one file holds there; `None` without a limit.
    pub(crate) max_file: Option<u64>,
}

/// Decides for each of `needs`, in their order, whether it goes: `None` when
/// it does. An entry that does not go leaves its room to the ones after it.
/// Only what is [known](Need::known) of its size counts, because leaving an
/// entry out for the rest would be a guess. A folder is not refused for a
/// file in it that is too large; the copy lists that file and copies the
/// others.
pub(crate) fn fit(needs: impl IntoIterator<Item = Need>, space: Space) -> Vec<Option<NoFit>> {
    let mut room = space.room.map(i128::from);
    (needs.into_iter())
        .map(|need| {
            if let (Some(size), Some(limit)) = (need.file, space.max_file)
                && size > limit
            {
                return Some(NoFit::FileTooLarge);
            }
            if let Some(room) = room.as_mut() {
                let bytes = i128::from(need.known());
                if bytes > *room {
                    return Some(NoFit::NoSpace);
                }
                *room -= bytes;
            }
            None
        })
        .collect()
}

/// `bytes` as a signed number. A corrupt size can be near 2^64, which no
/// drive holds, so the largest signed number stands for it.
pub(crate) fn signed(bytes: u64) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

/// What an operation takes of the drive it writes to, as prepare knew it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Claim {
    /// The volume part of the destination's identity.
    pub(crate) volume: Vec<u16>,
    /// The drive as the person knows it, such as `F:`.
    pub(crate) drive: PathBuf,
    /// The destination folder that exists, to read the free space of.
    pub(crate) folder: Vec<u16>,
    /// What the drive loses.
    pub(crate) net: u64,
    /// The bytes that it writes.
    pub(crate) writes: u64,
    /// The bytes of the same entries in the operation's total, which also
    /// counts the files that it only passes.
    pub(crate) gross: u64,
}

impl Claim {
    /// What the operation will still take once `gone` bytes of its total are
    /// written, being written or passed. The free space already lacks a file
    /// from its start, because both engines give it its full size at once.
    /// `gone` does not tell the passed bytes from the written ones, so the
    /// passed ones are taken to come first.
    pub(crate) fn still(&self, gone: u64) -> u64 {
        if self.writes == 0 {
            return 0;
        }
        let left = self.gross.saturating_sub(gone).min(self.writes);
        let still = u128::from(self.net) * u128::from(left) / u128::from(self.writes);
        still as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(bytes: i64) -> Need {
        Need {
            bytes: Amount::exactly(bytes),
            file: None,
        }
    }

    fn room(room: u64) -> Space {
        Space {
            room: Some(room),
            max_file: None,
        }
    }

    /// One large item must not refuse the copy of the others, also when a
    /// small one comes after it, and an item of unknown size must not be
    /// left out on a guess.
    #[test]
    fn an_entry_that_does_not_fit_leaves_its_room_to_later_ones() {
        let needs = [bytes(4), bytes(50), Need::default(), bytes(6), bytes(1)];
        let no_space = Some(NoFit::NoSpace);
        assert_eq!(fit(needs, room(10)), [None, no_space, None, None, no_space]);
        assert_eq!(fit(needs, Space::default()), [None; 5]);
    }

    /// A replaced file gives its room back, so an update of a full drive is
    /// not refused.
    #[test]
    fn a_replaced_file_gives_its_room_back() {
        assert_eq!(fit([bytes(-5), bytes(5)], room(0)), [None, None]);
    }

    /// A file that a FAT32 drive cannot hold must not take the room of the
    /// ones that it can.
    #[test]
    fn a_file_above_the_limit_of_the_drive_does_not_go() {
        let file = |size: u64| Need {
            bytes: Amount::exactly(size as i64),
            file: Some(size),
        };
        let space = Space {
            room: Some(9),
            max_file: Some(5),
        };
        assert_eq!(
            fit([file(6), file(5), file(4)], space),
            [Some(NoFit::FileTooLarge), None, None]
        );
    }

    /// Bytes that are written already are gone from the free space, so
    /// counting them again would promise the next copy too little room. Those
    /// that a synchronization passes are not written, so taking them for that
    /// would promise too much.
    #[test]
    fn a_claim_shrinks_with_what_is_written() {
        let copy = Claim {
            volume: Vec::new(),
            drive: PathBuf::new(),
            folder: Vec::new(),
            net: 50,
            writes: 100,
            gross: 100,
        };
        assert_eq!(
            [0, 40, 100, 120].map(|gone| copy.still(gone)),
            [50, 30, 0, 0]
        );
        let synchronization = Claim {
            gross: 1000,
            ..copy
        };
        assert_eq!(
            [0, 900, 950, 1000].map(|gone| synchronization.still(gone)),
            [50, 50, 25, 0]
        );
    }
}
