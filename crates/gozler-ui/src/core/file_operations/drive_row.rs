//! Places the drive cards of the File operations page and what each shows.

use super::layout::{Layout, Metrics};
use crate::core::layout::{Dip, Px, RELATED, Rect, Size, icon};

/// The narrowest card that shows a name, its arrow and one number whole.
const NARROWEST: Dip = Dip(138);
/// A wider card would pull a name and its numbers apart.
const WIDEST: Dip = Dip(212);
/// A card with less room inside has no badge, because its name already says
/// what the drive is.
const BADGE_ROOM: Dip = Dip(160);
/// Between the name, the letters and the arrow.
const SPACE: Dip = Dip(10);

/// The widths that the texts of the cards need. They are the same for every
/// card, so a number that changes moves nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DriveMetrics {
    /// A name such as "SSD 1", in the semibold font.
    pub(crate) name: Px,
    /// A number of six digits.
    pub(crate) number: Px,
    /// The wider unit.
    pub(crate) unit: Px,
    /// "of peak", after a percentage.
    pub(crate) peak: Px,
    /// The square badge; 0 while icons are hidden.
    pub(crate) badge: Px,
}

/// Where a card shows what. One that has no place has no width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CardRects {
    /// The frame, and the card inside it.
    pub(crate) frame: [Rect; 2],
    pub(crate) badge: Rect,
    pub(crate) name: Rect,
    pub(crate) letters: Rect,
    pub(crate) arrow: Rect,
    /// In place of the numbers.
    pub(crate) word: Rect,
    /// The number, its unit, the percentage and "of peak" of both lines. The
    /// last has no place in a narrow card.
    pub(crate) lines: [[Rect; 4]; 2],
}

/// The row of the drive cards: places of one size, from the left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DriveRow {
    first: Rect,
    gap: Px,
    padding: Px,
    /// The window has room for one line of numbers in a card.
    pub(crate) low: bool,
    /// How many drives have a card. When there are more, the place after the
    /// cards says how many.
    pub(crate) cards: usize,
}

impl DriveRow {
    /// The row for `drives` drives, from the top left corner of `area` on and
    /// at most as wide, in a window of `client`.
    pub(crate) fn new(drives: usize, area: Rect, metrics: &Metrics, client: Size) -> DriveRow {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let low = Layout::is_small(client, metrics.dpi);
        let (gap, padding) = (px(RELATED), px(RELATED));
        let numbers = metrics.drive.number + metrics.drive.unit + metrics.share;
        let narrowest = px(NARROWEST).max(numbers + Px(2 * (padding.0 + px(icon::GAP).0)));
        let fit = usize::try_from((area.width + gap).0 / (narrowest + gap).0).unwrap_or(0);
        let places = drives.min(fit.max(1));
        let cards = if drives > places { places - 1 } else { drives };
        let [head, line] = heights(metrics);
        let height = if low {
            head + line + px(Dip(8))
        } else {
            head + line + line + px(Dip(16))
        };
        let count = i32::try_from(places).unwrap_or(1).max(1);
        let width = Px((area.width + gap).0 / count) - gap;
        DriveRow {
            first: Rect {
                width: width.min(px(WIDEST)),
                height,
                ..area
            },
            gap,
            padding,
            low,
            cards,
        }
    }

    pub(crate) fn bottom(&self) -> Px {
        self.first.bottom()
    }

    pub(crate) fn place(&self, at: usize) -> Rect {
        let at = i32::try_from(at).unwrap_or(0);
        Rect {
            x: self.first.x + Px((self.first.width + self.gap).0 * at),
            ..self.first
        }
    }

    /// The frame of the card at `place`, and the card inside it.
    pub(crate) fn frame(place: Rect) -> [Rect; 2] {
        let one = Px(1);
        let inside = Rect {
            x: place.x + one,
            y: place.y + one,
            width: place.width - one - one,
            height: place.height - one - one,
        };
        [place, inside]
    }

    /// The parts of the card at the place `at`. `title` holds the widths of
    /// its name and its letters.
    pub(crate) fn card(&self, at: usize, metrics: &Metrics, title: [Px; 2]) -> CardRects {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let place = self.place(at);
        let [head, line] = heights(metrics);
        let right = place.right() - self.padding;
        let mut left = place.x + self.padding;
        let top = place.y + px(Dip(if self.low { 4 } else { 8 }));
        let mut badge = Rect::default();
        let side = metrics.drive.badge;
        if side > Px(0) && right - left > px(BADGE_ROOM) {
            badge = Rect {
                x: left,
                y: place.y + Px((place.height - side).0 / 2),
                width: side,
                height: side,
            };
            left = badge.right() + px(RELATED);
        }
        let part = |x: Px, y: Px, width: Px, height: Px| Rect {
            x,
            y,
            width: width.max(Px(0)),
            height,
        };
        let side = px(icon::SMALL);
        let arrow = part(right - side, top + Px((head - side).0 / 2), side, side);

        let [name, letters] = title;
        let room = arrow.x - px(SPACE) - left;
        // The letters stand where they will when a name that is not known yet
        // comes, and a long name gives way to them.
        let (name, letters) = if letters > Px(0) {
            let short = metrics.drive.name;
            let after = room - px(SPACE);
            let name = (name.max(short)).min((after - letters).max(short));
            (name, letters.min(after - name))
        } else {
            (name.min(room), Px(0))
        };

        let texts = metrics.drive.number + px(icon::GAP) + metrics.drive.unit + metrics.share;
        let peak = Some(metrics.drive.peak)
            .filter(|peak| texts + px(RELATED) + *peak <= right - left)
            .unwrap_or_default();
        let mut lines = [[Rect::default(); 4]; 2];
        let shown = if self.low { 1 } else { 2 };
        let mut y = top + head;
        for rects in lines.iter_mut().take(shown) {
            let number = part(left, y, metrics.drive.number, line);
            let unit = part(number.right() + px(icon::GAP), y, metrics.drive.unit, line);
            *rects = [
                number,
                unit,
                part(right - peak - metrics.share, y, metrics.share, line),
                part(right - peak, y, peak, line),
            ];
            y = y + line;
        }
        CardRects {
            frame: DriveRow::frame(place),
            badge,
            name: part(left, top, name, head),
            letters: part(left + name + px(SPACE), top, letters, head),
            arrow,
            word: part(left, top + head, right - left, line),
            lines,
        }
    }
}

/// The heights of the title and of a line of numbers.
fn heights(metrics: &Metrics) -> [Px; 2] {
    [3, 2].map(|padding| metrics.font + Dip(padding).to_px(metrics.dpi))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::file_operations::layout::tests::metrics;

    /// A card that does not fit would be cut off or leave the window, and a
    /// drive that is neither shown nor counted looks as if the queue did not
    /// use it.
    #[test]
    fn drives_that_do_not_fit_leave_the_last_place_to_their_number() {
        let metrics = metrics(96);
        let client = Size {
            width: Px(760),
            height: Px(700),
        };
        let area = Rect {
            x: Px(12),
            y: Px(50),
            width: Px(736),
            height: Px(0),
        };
        let cards = |drives| DriveRow::new(drives, area, &metrics, client).cards;
        assert_eq!([1, 4, 5, 6, 9].map(cards), [1, 4, 5, 4, 4]);
        for drives in [1, 5, 9] {
            let row = DriveRow::new(drives, area, &metrics, client);
            let places = drives.min(5);
            assert!(row.place(places - 1).right() <= area.right(), "{row:?}");
        }
    }
}
