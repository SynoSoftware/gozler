//! A set of entry slots of one index, one bit each: the matches a search
//! counts, the entries a path walk visited, and the rows of a result
//! snapshot. It also holds the names a scan found, by their name ids, and
//! the candidates a name pass kept, by their positions.

use crate::types::EntryIdx;

/// A set of entry slots, or of other numbers below a count, one bit each.
#[derive(Clone, Default)]
pub(crate) struct Slots(Vec<u64>);

impl Slots {
    /// An empty set for an index of `count` slots
    /// ([`VolumeIndex::slot_count`](crate::index::VolumeIndex::slot_count)).
    pub(crate) fn new(count: usize) -> Self {
        Self(vec![0; count.div_ceil(64)])
    }

    /// The set whose bits are `words`: slot `n` is bit `n % 64` of word
    /// `n / 64`.
    pub(crate) fn from_words(words: Vec<u64>) -> Self {
        Self(words)
    }

    /// Makes room for the slots of an index of `count` slots.
    pub(crate) fn grow(&mut self, count: usize) {
        let words = count.div_ceil(64);
        if words > self.0.len() {
            self.0.resize(words, 0);
        }
    }

    /// Adds `idx`, which lies below the set's slot count, and returns
    /// whether it was not in the set.
    #[inline]
    pub(crate) fn insert(&mut self, idx: EntryIdx) -> bool {
        let word = &mut self.0[idx as usize / 64];
        let bit = 1u64 << (idx % 64);
        let added = *word & bit == 0;
        *word |= bit;
        added
    }

    pub(crate) fn remove(&mut self, idx: EntryIdx) {
        if let Some(word) = self.0.get_mut(idx as usize / 64) {
            *word &= !(1u64 << (idx % 64));
        }
    }

    /// Whether `idx` is in the set; `false` for a slot the index made after
    /// the set.
    #[inline]
    pub(crate) fn contains(&self, idx: EntryIdx) -> bool {
        self.0
            .get(idx as usize / 64)
            .is_some_and(|word| word & (1u64 << (idx % 64)) != 0)
    }

    pub(crate) fn len(&self) -> usize {
        self.0.iter().map(|word| word.count_ones() as usize).sum()
    }

    /// The slots in the set, ascending.
    pub(crate) fn iter(&self) -> impl Iterator<Item = EntryIdx> + '_ {
        self.0.iter().enumerate().flat_map(|(at, &word)| {
            let first = (at * 64) as EntryIdx;
            let mut rest = word;
            std::iter::from_fn(move || {
                (rest != 0).then(|| {
                    let bit = rest.trailing_zeros();
                    rest &= rest - 1;
                    first + bit
                })
            })
        })
    }

    /// The bytes the set holds.
    pub(crate) fn bytes(&self) -> u64 {
        (self.0.capacity() * size_of::<u64>()) as u64
    }
}
