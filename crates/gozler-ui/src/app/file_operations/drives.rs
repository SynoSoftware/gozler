//! The drive cards of the File operations page: static controls that show what
//! `core::drives` says of each drive, updated in place.

use super::page::Fonts;
use crate::app::work::QueueEngine;
use crate::core::drives::{self, Card, State};
use crate::core::file_operations::{DriveRow, Metrics};
use crate::core::glyph::Glyph;
use crate::core::layout::{Dip, Px, Rect, icon};
use crate::core::text::Strings;
use crate::core::unlock::Words;
use crate::win::controls::{Divider, GlyphLabel, Label, Tooltip};
use crate::win::drive_arrow::Arrows;
use crate::win::gdi::{StaticColors, TextMeter, drive_color, icons_shown};
use crate::win::{self, Hwnd};
use gozler_fileops::Disk;
use std::cell::{Cell, RefCell};
use windows::Win32::Foundation::LRESULT;

/// A badge stands in a square of [`icon::LARGE`] and leaves a margin in it.
const BADGE: Dip = Dip(28);

/// The tooltip's area over the last place; those of the cards follow it.
const MORE: usize = 0;

/// The white ground of a place of the row, over a ground 1 pixel larger in the
/// colour of a line, which shows as its frame.
struct Ground {
    /// Made first, so it lies over the other.
    inside: Divider,
    frame: Divider,
}

impl Ground {
    fn create(page: Hwnd) -> windows::core::Result<Ground> {
        Ok(Ground {
            inside: Divider::create(page)?,
            frame: Divider::create(page)?,
        })
    }

    /// In the order of [`DriveRow::frame`].
    fn hwnds(&self) -> [Hwnd; 2] {
        [self.frame.hwnd(), self.inside.hwnd()]
    }

    fn ink(&self, control: Hwnd) -> Option<Ink> {
        if control == self.frame.hwnd() {
            Some(Ink::Line)
        } else {
            (control == self.inside.hwnd()).then_some(Ink::Ground)
        }
    }
}

/// The colour of a card's control.
pub(super) enum Ink {
    Line,
    Ground,
    Muted,
    State(State),
}

impl Ink {
    /// The answer to `WM_CTLCOLORSTATIC`.
    pub(super) fn answer(self, colors: StaticColors) -> LRESULT {
        match self {
            Ink::Line => colors.divider(),
            Ink::Ground => colors.window_background(),
            Ink::Muted => colors.muted_text(),
            Ink::State(state) => colors.drive(state),
        }
    }
}

/// What the colours of a card depend on.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Look {
    state: State,
    /// The line whose percentage limits the drive.
    limit: Option<usize>,
}

/// The controls of one card.
struct Slot {
    badge: GlyphLabel,
    name: Label,
    letters: Label,
    /// Or the warning of a drive that does not answer.
    arrow: GlyphLabel,
    word: Label,
    /// The number, its unit, the percentage and "of peak" of both lines.
    lines: [[Label; 4]; 2],
    /// Below all of them.
    ground: Ground,
    look: Cell<Option<Look>>,
}

impl Slot {
    fn create(page: Hwnd) -> windows::core::Result<Slot> {
        let line = || Label::create_line(page, 0);
        let right = || Label::create_right_line(page, 0);
        let figures =
            || -> windows::core::Result<[Label; 4]> { Ok([right()?, line()?, right()?, right()?]) };
        Ok(Slot {
            badge: GlyphLabel::create(page, 0)?,
            name: line()?,
            letters: line()?,
            arrow: GlyphLabel::create(page, 0)?,
            word: line()?,
            lines: [figures()?, figures()?],
            ground: Ground::create(page)?,
            look: Cell::new(None),
        })
    }

    fn labels(&self) -> impl Iterator<Item = Label> {
        [self.name, self.letters, self.word]
            .into_iter()
            .chain(self.lines.into_iter().flatten())
    }

    fn hwnds(&self) -> impl Iterator<Item = Hwnd> {
        (self.ground.hwnds().into_iter())
            .chain([self.badge.hwnd(), self.arrow.hwnd()])
            .chain(self.labels().map(Label::hwnd))
    }

    /// Writes what `card` says, and returns the widths of its name and its
    /// letters.
    fn fill(&self, card: &Card, low: bool, fonts: &Fonts, words: &Words) -> [Px; 2] {
        let title = card.title(words.strings);
        let [name, letters] = &title;
        self.name.hwnd().set_text(name);
        self.letters.hwnd().set_text(letters);
        let word = card.word(words.strings).unwrap_or_default();
        self.word.hwnd().set_text(word);

        let limits = (card.load.and_then(|load| load.limit())).map(|figure| figure.measure);
        let mut limit = None;
        let figures =
            (card.load.filter(|_| word.is_empty())).map_or([None, None], |load| load.lines(low));
        for (at, (line, figure)) in self.lines.iter().zip(figures).enumerate() {
            let is_limit = figure.is_some_and(|figure| Some(figure.measure) == limits);
            if is_limit {
                limit = Some(at);
            }
            let texts = figure.map_or_else(Default::default, |figure| {
                let share = figure.percent(words.strings, words.numbers);
                let of_peak = (share.as_ref()).map(|_| words.text("drives.share_of_peak"));
                [
                    figure.number(words.numbers),
                    figure.measure.unit(words.strings).to_owned(),
                    share.unwrap_or_default(),
                    of_peak.unwrap_or_default(),
                ]
            });
            for (label, text) in line.iter().zip(&texts) {
                label.hwnd().set_text(text);
            }
            let font = if is_limit { &fonts.strong } else { &fonts.ui };
            let [number, unit, percent, of_peak] = line;
            percent.hwnd().set_font(font);
            for label in [number, unit, of_peak] {
                label.hwnd().set_font(&fonts.ui);
            }
        }
        self.name.hwnd().set_font(&fonts.strong);
        self.letters.hwnd().set_font(&fonts.ui);
        self.word.hwnd().set_font(&fonts.ui);

        let look = Look {
            state: card.state,
            limit,
        };
        if self.look.replace(Some(look)) != Some(look) {
            for label in self.labels() {
                label.hwnd().invalidate();
            }
        }
        [
            TextMeter::new(&fonts.strong).plain_width(name),
            TextMeter::new(&fonts.ui).plain_width(letters),
        ]
    }

    fn ink(&self, control: Hwnd) -> Option<Ink> {
        if let Some(ink) = self.ground.ink(control) {
            return Some(ink);
        }
        let look = self.look.get()?;
        for (at, [_, unit, percent, of_peak]) in self.lines.iter().enumerate() {
            if control == percent.hwnd() && look.limit == Some(at) {
                return Some(Ink::State(look.state));
            }
            if control == unit.hwnd() || control == of_peak.hwnd() {
                return Some(Ink::Muted);
            }
        }
        let is_label = self.labels().any(|label| label.hwnd() == control);
        (is_label && look.state == State::Idle).then_some(Ink::Muted)
    }
}

pub(super) struct DriveCards {
    page: Hwnd,
    /// Says how many files a drive copies at once.
    queue: QueueEngine,
    cards: RefCell<Vec<Card>>,
    /// Made when a card first needs them, and kept for the next.
    slots: RefCell<Vec<Slot>>,
    /// The last place, which says how many drives have no card.
    more: Label,
    more_ground: Ground,
    /// A static control lets the mouse through, so each tip belongs to a place
    /// of the page: [`MORE`], and one for each slot.
    tips: Tooltip,
    arrows: RefCell<Arrows>,
}

impl DriveCards {
    pub(super) fn create(page: Hwnd, queue: QueueEngine) -> windows::core::Result<DriveCards> {
        Ok(DriveCards {
            page,
            queue,
            cards: RefCell::default(),
            slots: RefCell::default(),
            more: Label::create_centred(page, 0)?,
            more_ground: Ground::create(page)?,
            tips: Tooltip::create_areas(page, MORE + 1)?,
            arrows: RefCell::default(),
        })
    }

    pub(super) fn count(&self) -> usize {
        self.cards.borrow().len()
    }

    /// Takes the cards that [`DriveCards::show`] shows.
    pub(super) fn set(&self, cards: Vec<Card>) {
        self.cards.replace(cards);
    }

    /// The drive of the card at the place `at`.
    pub(super) fn drive(&self, at: usize) -> Option<Disk> {
        (self.cards.borrow().get(at)).map(|card| card.in_queue.clone())
    }

    /// What the card of `drive` calls it, such as "SSD 1"; `None` for a drive
    /// without a card, or one that Windows did not describe yet.
    pub(super) fn name(&self, drive: &Disk, strings: &Strings) -> Option<String> {
        let cards = self.cards.borrow();
        let [name, _] = (cards.iter())
            .find(|card| card.in_queue == *drive)?
            .title(strings);
        (!name.is_empty()).then_some(name)
    }

    /// Shows the cards in `row`, and the rest in its last place.
    pub(super) fn show(&self, row: DriveRow, metrics: &Metrics, fonts: &Fonts, words: &Words) {
        let cards = self.cards.borrow();
        let (shown, rest) = cards.split_at(row.cards.min(cards.len()));
        self.make(shown.len());
        let slots = self.slots.borrow();
        let mut moves = Vec::new();
        let mut shows = Vec::new();
        let mut place = |control: Hwnd, rect: Rect, visible: bool| {
            let visible = visible && rect.width > Px(0);
            if visible {
                moves.push((control, rect));
            }
            shows.push((control, visible));
        };
        for (at, slot) in slots.iter().enumerate() {
            let area = MORE + 1 + at;
            let Some(card) = shown.get(at) else {
                for control in slot.hwnds() {
                    place(control, Rect::default(), false);
                }
                self.tips.set_area(area, "");
                continue;
            };
            let title = slot.fill(card, row.low, fonts, words);
            self.show_pictures(slot, card, metrics);
            let l = row.card(at, metrics, title);
            for (ground, rect) in slot.ground.hwnds().into_iter().zip(l.frame) {
                place(ground, rect, true);
            }
            place(slot.badge.hwnd(), l.badge, card.glyph().is_some());
            place(slot.name.hwnd(), l.name, true);
            place(slot.letters.hwnd(), l.letters, true);
            let silent = card.state == State::Silent;
            let has_arrow = card.flow.is_some() || (silent && icons_shown());
            place(slot.arrow.hwnd(), l.arrow, has_arrow);
            let has_word = card.word(words.strings).is_some();
            place(slot.word.hwnd(), l.word, has_word);
            for (labels, rects) in slot.lines.iter().zip(l.lines) {
                for (label, rect) in labels.iter().zip(rects) {
                    place(label.hwnd(), rect, !has_word);
                }
            }
            self.tips.place_area(area, row.place(at));
            let at_once = self.queue.at_once(&card.in_queue);
            self.show_tip(area, &card.tip(words.strings, words.numbers, at_once));
        }

        let last = row.place(shown.len());
        let [text, tip] = if rest.is_empty() {
            Default::default()
        } else {
            drives::more(words.strings, words.numbers, rest)
        };
        self.more.hwnd().set_text(&text);
        self.more.hwnd().set_font(&fonts.ui);
        let one = Px(1);
        let middle = Rect {
            x: last.x + one,
            y: last.y + Px((last.height - metrics.font).0 / 2),
            width: last.width - one - one,
            height: metrics.font,
        };
        place(self.more.hwnd(), middle, !rest.is_empty());
        for (ground, rect) in (self.more_ground.hwnds().into_iter()).zip(DriveRow::frame(last)) {
            place(ground, rect, !rest.is_empty());
        }
        self.tips.place_area(MORE, last);
        self.show_tip(MORE, &tip);
        win::place_children(&moves, &shows);
    }

    /// Makes the controls of `count` cards. When Windows has no more windows,
    /// the cards that have theirs still show.
    fn make(&self, count: usize) {
        while self.slots.borrow().len() < count {
            let Ok(slot) = Slot::create(self.page) else {
                return;
            };
            let mut slots = self.slots.borrow_mut();
            slots.push(slot);
            self.tips.add_area(MORE + slots.len());
        }
    }

    fn show_pictures(&self, slot: &Slot, card: &Card, metrics: &Metrics) {
        let side = icon::SMALL.to_px(metrics.dpi);
        if let Some(glyph) = card.glyph() {
            let muted = drive_color(State::Idle);
            (slot.badge).show_colored(glyph, BADGE.to_px(metrics.dpi), muted);
        }
        if let Some(flow) = card.flow {
            let mut arrows = self.arrows.borrow_mut();
            arrows.show(slot.arrow, flow, side, card.state);
        } else if card.state == State::Silent {
            (slot.arrow).show_colored(Glyph::Warning, side, drive_color(card.state));
        }
    }

    fn show_tip(&self, area: usize, tip: &str) {
        self.tips.set_area(area, &tip.replace('\n', "\r\n"));
    }

    /// Lets go of the arrows, after the colours or the DPI changed;
    /// [`DriveCards::show`] draws those of now.
    pub(super) fn clear_arrows(&self) {
        let slots = self.slots.borrow();
        let controls = slots.iter().map(|slot| slot.arrow);
        self.arrows.borrow_mut().clear(controls);
    }

    /// The colour of `control`; `None` for one of the page's own, and for a
    /// text in the normal colour.
    pub(super) fn ink(&self, control: Hwnd) -> Option<Ink> {
        if let Some(ink) = self.more_ground.ink(control) {
            return Some(ink);
        }
        if control == self.more.hwnd() {
            return Some(Ink::Muted);
        }
        self.slots
            .borrow()
            .iter()
            .find_map(|slot| slot.ink(control))
    }
}
