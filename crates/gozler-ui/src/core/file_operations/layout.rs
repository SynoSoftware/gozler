//! Places the controls of the File operations page in its window.

use super::drive_row::{DriveMetrics, DriveRow};
use super::page::{Place, Tab};
use crate::core::layout::{Dip, Dpi, Px, RELATED, Rect, Size, box_height, button_height, icon};

const HEAD: Dip = Dip(28);
const BUTTON: Dip = Dip(96);
const FIND: Dip = Dip(220);
/// The frame of the tab control around its page.
const FRAME: Dip = Dip(2);
/// A shorter list of operations shows less than four of them.
const LIST: Dip = Dip(110);
/// The rows of the facts under the lists of Failures, and how many a low
/// window has room for.
const FILE_FACTS: [i32; 3] = [3, 1, 0];

/// The room that the texts of the page need, in its language and its fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Metrics {
    pub(crate) dpi: Dpi,
    /// The heights of the message font and of the outcome's.
    pub(crate) font: Px,
    pub(crate) outcome_font: Px,
    /// "100%" in the semibold font.
    pub(crate) share: Px,
    /// The widest amount, speed, and time or half of an item count, in the
    /// rows of the progress.
    pub(crate) amount: Px,
    pub(crate) speed: Px,
    pub(crate) time: Px,
    /// "128,369 of 128,369 items", which takes the room of a speed and a time.
    pub(crate) note: Px,
    /// The widest size.
    pub(crate) size: Px,
    pub(crate) labels: Labels,
    /// The widest rule for existing files.
    pub(crate) rule: Px,
    /// "Group by" and its two choices, each with its circle.
    pub(crate) group_by: [Px; 3],
    /// The widest reason, and the count beside it.
    pub(crate) reason: Px,
    pub(crate) count: Px,
    /// The row of tabs above the page of the tab control, and one tab.
    pub(crate) strip: Px,
    pub(crate) tab: Px,
    /// The widest button, its icon and its caption.
    pub(crate) button: Px,
    pub(crate) drive: DriveMetrics,
}

/// The widest label in each column of the facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Labels {
    pub(crate) left: Px,
    pub(crate) right: Px,
    /// Of the rule and what it replaces, and of Uses and Done, which stand
    /// apart in a small window.
    pub(crate) rule: Px,
    pub(crate) sizes: Px,
    /// In the right column under the lists of Failures.
    pub(crate) files: Px,
}

/// What of the page shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Parts {
    /// `None` when nothing runs and nothing is listed, which the head says.
    pub(crate) tab: Option<Tab>,
    /// Failures has the groups and Find.
    pub(crate) is_grouped: bool,
    /// How many drives the cards are about.
    pub(crate) drives: usize,
    /// How many rows the progress has.
    pub(crate) lines: usize,
    /// The widths of the amounts in it, which can be wider than the usual
    /// ones, of what the work came to, with its icon, and of the text after
    /// that.
    pub(crate) amount: Px,
    pub(crate) outcome: Px,
    pub(crate) counts: Px,
    pub(crate) silent: Option<SilentParts>,
}

/// The widths of what the head says of a drive that does not answer, in full
/// and in short, and of the link after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SilentParts {
    pub(crate) warning: Px,
    pub(crate) brief: Px,
    pub(crate) link: Px,
}

/// A bar with its texts, all on one line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LineRects {
    pub(crate) name: Rect,
    pub(crate) bar: Rect,
    pub(crate) share: Rect,
    pub(crate) amount: Rect,
    pub(crate) speed: Rect,
    pub(crate) time: Rect,
    /// The room of the speed and the time together.
    pub(crate) note: Rect,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FactRects {
    pub(crate) label: Rect,
    pub(crate) value: Rect,
    /// The size, its share and what it is a share of.
    pub(crate) parts: [Rect; 3],
}

/// Where each control stands. One that has no place has no width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Layout {
    is_small: bool,
    pub(crate) back: Rect,
    pub(crate) outcome: Rect,
    pub(crate) counts: Rect,
    pub(crate) silent: Rect,
    /// The head has room only for the short warning.
    pub(crate) is_brief: bool,
    pub(crate) link: Rect,
    pub(crate) drives: DriveRow,
    pub(crate) progress: [LineRects; 3],
    /// The tab control, with the frame around its page.
    pub(crate) tabs: Rect,
    /// Inside that frame.
    pub(crate) page: Rect,
    /// The list of operations, of the queue or of the deletes.
    pub(crate) queue: Rect,
    /// The line above the facts.
    pub(crate) rule: Rect,
    /// In the order of [`Place::ALL`].
    pub(crate) facts: [FactRects; Place::ALL.len()],
    /// "Group by" and its two choices.
    pub(crate) group_by: [Rect; 3],
    pub(crate) find: Rect,
    pub(crate) groups: Rect,
    /// The line between the groups and the files.
    pub(crate) split: Rect,
    pub(crate) files: Rect,
    /// What helps with the files, after the icon of their reason.
    pub(crate) advice: Rect,
    /// Cancel all at the left, then the others against the right edge.
    pub(crate) buttons: [Rect; 7],
    /// What the buttons do with the files.
    pub(crate) footer: Rect,
    /// Replace, Keep both, Retry and Clear, against the right edge.
    pub(crate) actions: [Rect; 4],
}

/// The spacing of the page, which a small window gets less of.
#[derive(Clone, Copy)]
struct Space {
    /// At the edges of the page.
    margin: Px,
    /// Between two groups.
    group: Px,
    /// Inside the tab control's page, and between two columns.
    inside: Px,
    line: Px,
    line_gap: Px,
}

impl Space {
    fn new(is_small: bool, metrics: &Metrics) -> Space {
        let px =
            |normal: i32, small: i32| Dip(if is_small { small } else { normal }).to_px(metrics.dpi);
        Space {
            margin: px(16, 12),
            group: px(24, 16),
            inside: px(12, 8),
            line: metrics.font + px(5, 3),
            line_gap: px(4, 2),
        }
    }

    /// The height of `lines` rows of facts.
    fn facts(&self, lines: i32) -> Px {
        Px(self.line.0 * lines) + self.inside + self.inside
    }
}

/// The rows of the facts, from `top` on.
struct FactRows<'a> {
    top: Px,
    line: Px,
    metrics: &'a Metrics,
}

impl FactRows<'_> {
    /// The places of a fact whose label stands at `x` and whose value ends at
    /// `end`.
    fn place(&self, x: Px, end: Px, row: i32, label: Px) -> FactRects {
        let y = self.top + Px(self.line.0 * row);
        let gap = RELATED.to_px(self.metrics.dpi);
        let part = |x: Px, width: Px| rect(x, y, width, self.line);
        let value = x + label + gap;
        let share = value + self.metrics.size + gap;
        let of = share + self.metrics.share + gap;
        FactRects {
            label: part(x, label),
            value: part(value, end - value),
            parts: [
                part(value, self.metrics.size),
                part(share, self.metrics.share),
                part(of, end - of),
            ],
        }
    }
}

fn half(px: Px) -> Px {
    Px(px.0 / 2)
}

fn percent(px: Px, of: i32) -> Px {
    Px(px.max(Px(0)).0 * of / 100)
}

fn rect(x: Px, y: Px, width: Px, height: Px) -> Rect {
    Rect {
        x,
        y,
        width: width.max(Px(0)),
        height: height.max(Px(0)),
    }
}

impl Layout {
    pub(crate) fn compute(client: Size, metrics: &Metrics, parts: Parts) -> Layout {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let is_small = Layout::is_small(client, metrics.dpi);
        let space = Space::new(is_small, metrics);
        let (margin, right) = (space.margin, client.width - space.margin);
        let mut layout = Layout {
            is_small,
            ..Layout::default()
        };
        layout.place_head(right, metrics, parts, space);
        let mut y = space.inside + px(HEAD);
        if parts.drives > 0 {
            let area = rect(margin, y + space.inside, right - margin, Px(0));
            layout.drives = DriveRow::new(parts.drives, area, metrics, client);
            y = layout.drives.bottom();
        }
        if parts.lines > 0 {
            let wide = Metrics {
                amount: metrics.amount.max(parts.amount),
                ..*metrics
            };
            let rows = parts.lines.min(layout.progress.len());
            let area = rect(margin, y + space.group, right - margin, Px(0));
            y = layout.place_progress(area, rows, &wide, space);
        }
        let top = y + space.group;
        let Some(tab) = parts.tab else {
            return layout;
        };

        let button = button_height(metrics.font, metrics.dpi);
        let button_top = client.height - margin - button;
        let count = Px(layout.buttons.len() as i32);
        // Long captions leave no room for the padding in a small window.
        let fit = Px((right - margin + px(RELATED)).0 / count.0) - px(RELATED);
        let width = metrics.button.max(px(BUTTON)).min(fit);
        let from_right = |at: usize| {
            let places = Px((width + px(RELATED)).0 * (at as i32 + 1));
            rect(right - places + px(RELATED), button_top, width, button)
        };

        layout.tabs = rect(margin, top, right - margin, button_top - space.inside - top);
        let frame = px(FRAME);
        layout.page = rect(
            margin + frame,
            top + metrics.strip,
            layout.tabs.width - frame - frame,
            layout.tabs.height - metrics.strip - frame,
        );
        if tab == Tab::Failures {
            let count = layout.actions.len();
            for (at, place) in layout.actions.iter_mut().enumerate() {
                *place = from_right(count - 1 - at);
            }
            let end = layout.actions[0].x - space.group;
            layout.footer = rect(
                margin,
                button_top + half(button - space.line),
                end - margin,
                space.line,
            );
            layout.place_lists(parts.is_grouped, metrics, space);
        } else {
            let count = layout.buttons.len();
            for (at, place) in layout.buttons.iter_mut().enumerate() {
                *place = from_right(count - 1 - at);
            }
            layout.buttons[0].x = margin;
            layout.place_operations(tab, metrics, space);
        }
        layout
    }

    /// Whether a window of `client` gets less spacing, fewer lines and no
    /// Operation column.
    pub(crate) fn is_small(client: Size, dpi: Dpi) -> bool {
        client.width < Dip(900).to_px(dpi) || client.height < Dip(600).to_px(dpi)
    }

    /// The outcome and what stands beside it share one baseline.
    fn place_head(&mut self, right: Px, metrics: &Metrics, parts: Parts, space: Space) {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let (top, head) = (space.inside, px(HEAD));
        // The arrow has room around it, so the picture itself starts at the
        // margin.
        self.back = rect(space.margin - px(Dip(6)), top, head, head);
        let outcome_top = top + half(head - metrics.outcome_font);
        // Of a line of Segoe UI, 81 % stand above the baseline.
        let y = outcome_top + percent(metrics.outcome_font - metrics.font, 81);
        let line = |x: Px, width: Px| rect(x, y, width, space.line);
        let outcome = self.back.right() + px(icon::GAP);
        // The gap after what the work came to, when it came to something.
        let gap = if parts.outcome > Px(0) {
            px(Dip(12))
        } else {
            Px(0)
        };
        let mut end = right;
        if let Some(silent) = parts.silent {
            self.link = line(right - silent.link, silent.link);
            let end_of_text = self.link.x - px(RELATED);
            let room = end_of_text - outcome;
            let said = parts.outcome + gap + parts.counts;
            self.is_brief = said + space.group + silent.warning > room;
            let text = if self.is_brief {
                // The counts keep a third of the room.
                silent.brief.min(percent(room, 66))
            } else {
                silent.warning
            };
            self.silent = line(end_of_text - text, text);
            end = self.silent.x - space.group;
        }
        let width = parts.outcome.min(end - outcome);
        self.outcome = rect(outcome, outcome_top, width, metrics.outcome_font);
        let counts = self.outcome.right() + gap;
        self.counts = line(counts, end - counts);
    }

    /// Places `rows` rows of progress from the top of `area` on, and returns
    /// where they end. They keep their places also while one is empty.
    fn place_progress(&mut self, area: Rect, rows: usize, metrics: &Metrics, space: Space) -> Px {
        let (margin, right, gap) = (area.x, area.right(), space.inside);
        let half_note = metrics.note - metrics.speed - gap;
        let time = metrics.time.max(half_note);
        // The bars start under the edge of a drive card.
        let is_wide = right - margin > Dip(1400).to_px(metrics.dpi);
        let name = if self.is_small || self.drives.cards == 0 {
            Dip(212).to_px(metrics.dpi)
        } else {
            self.drives.place(if is_wide { 2 } else { 1 }).x - margin - gap
        };
        let mut y = area.y;
        for row in &mut self.progress[..rows] {
            let line = |x: Px, width: Px| rect(x, y, width, space.line);
            let time = line(right - time, time);
            let speed = line(time.x - gap - metrics.speed, metrics.speed);
            let amount = line(speed.x - gap - metrics.amount, metrics.amount);
            let share = line(amount.x - gap - metrics.share, metrics.share);
            let bar = margin + name + gap;
            let height = Dip(12).to_px(metrics.dpi);
            *row = LineRects {
                name: line(margin, name),
                bar: rect(
                    bar,
                    y + half(space.line - height),
                    share.x - gap - bar,
                    height,
                ),
                share,
                amount,
                speed,
                time,
                note: line(speed.x, right - speed.x),
            };
            y = y + space.line + space.line_gap;
        }
        y - space.line_gap
    }

    /// Places a list of operations and the facts under it.
    fn place_operations(&mut self, tab: Tab, metrics: &Metrics, space: Space) {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let page = self.page;
        let list_at = |height: Px| {
            let (side, top) = (px(Dip(6)), px(Dip(4)));
            rect(
                page.x + side,
                page.y + top,
                page.width - side - side,
                height - top,
            )
        };
        let mut lines = if tab == Tab::Deletes { 1 } else { 4 };
        // The columns also show the two folders.
        if lines == 4 && page.height - space.facts(lines) < px(LIST) {
            lines = 2;
        }
        let height = space.facts(lines);
        self.queue = list_at(page.height - height);
        let top = self.place_rule(height);
        self.place_facts(lines, top + space.inside, metrics, space);
    }

    /// Places the line above the facts, which take `height` at the bottom of
    /// the tab's page, and returns where it stands.
    fn place_rule(&mut self, height: Px) -> Px {
        let top = self.page.bottom() - height;
        self.rule = rect(self.page.x, top, self.page.width, Px(1));
        top
    }

    fn place_facts(&mut self, lines: i32, top: Px, metrics: &Metrics, space: Space) {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let gap = px(RELATED);
        let left = self.page.x + px(Dip(12));
        let right = self.page.right() - px(Dip(12));
        let labels = metrics.labels;
        let rows = FactRows {
            top,
            line: space.line,
            metrics,
        };
        let fact = |x: Px, end: Px, row: i32, label: Px| rows.place(x, end, row, label);
        // Not under a column of the list, whose widths follow its rows.
        let middle = self.page.x + half(self.page.width);
        let end = middle - space.group;
        let mut place = |place: Place, rects: FactRects| self.facts[place as usize] = rects;
        if lines == 1 {
            place(Place::Last, fact(left, end, 0, labels.left));
            place(Place::Done, fact(middle, right, 0, labels.right));
            return;
        }
        if !self.is_small {
            place(Place::Operation, fact(left, end, 0, labels.left));
            place(Place::From, fact(left, end, 1, labels.left));
            place(Place::To, fact(left, end, 2, labels.left));
            place(Place::Last, fact(left, end, 3, labels.left));
            place(Place::Rule, fact(middle, right, 0, labels.right));
            place(Place::Replaces, fact(middle, right, 1, labels.right));
            place(Place::Uses, fact(middle, right, 2, labels.right));
            place(Place::Done, fact(middle, right, 3, labels.right));
            return;
        }
        // "of 13.9 GB" is a little wider than a size.
        let of = metrics.size + px(Dip(20));
        let sizes = right - (labels.sizes + metrics.size + metrics.share + of) - Px(gap.0 * 3);
        let rule = sizes - space.group - (labels.rule + gap + metrics.rule);
        let end = rule - space.group;
        place(Place::Operation, fact(left, end, 0, labels.left));
        if lines == 2 {
            place(Place::Last, fact(left, end, 1, labels.left));
        } else {
            place(Place::Items, fact(left, end, 1, labels.left));
            place(Place::From, fact(left, end, 2, labels.left));
            place(Place::To, fact(left, end, 3, labels.left));
            place(Place::Last, fact(rule, right, 2, labels.rule));
        }
        place(Place::Rule, fact(rule, sizes - space.group, 0, labels.rule));
        place(
            Place::Replaces,
            fact(rule, sizes - space.group, 1, labels.rule),
        );
        place(Place::Uses, fact(sizes, right, 0, labels.sizes));
        place(Place::Done, fact(sizes, right, 1, labels.sizes));
    }

    /// Places the choice of the groups and Find, and returns where the lists
    /// under them start.
    fn place_grouping(&mut self, metrics: &Metrics, space: Space) -> Px {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let page = self.page;
        let (left, right) = (page.x + px(Dip(12)), page.right() - px(Dip(12)));
        let row = box_height(metrics.font, metrics.dpi);
        let top = page.y + space.inside;
        let mut x = left;
        for (place, width) in self.group_by.iter_mut().zip(metrics.group_by) {
            *place = rect(x, top + half(row - space.line), width, space.line);
            x = place.right() + px(Dip(16));
        }
        // A label's text stands at its top, an option's in its middle.
        let [label, ..] = &mut self.group_by;
        label.y = top + half(row - metrics.font);
        label.height = metrics.font;
        let find = px(FIND).min(right - x);
        self.find = rect(right - find, top, find, row);
        top + row + px(Dip(if self.is_small { 4 } else { 8 }))
    }

    /// Places the files, the groups beside them when `is_grouped`, what helps
    /// and the facts.
    fn place_lists(&mut self, is_grouped: bool, metrics: &Metrics, space: Space) {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let page = self.page;
        let top = if is_grouped {
            self.place_grouping(metrics, space)
        } else {
            page.y + px(Dip(4))
        };
        // What helps stands over the facts, a little apart from them.
        let below = |rows: i32| space.facts(rows + 1) + Px(space.line_gap.0 * rows.min(1));
        let room = page.bottom() - top;
        let rows = (FILE_FACTS.into_iter())
            .find(|&rows| room - below(rows) >= px(LIST))
            .unwrap_or_default();
        let height = room - below(rows);
        let side = px(Dip(6));
        let mut files = page.x + side;
        if is_grouped {
            let groups = (metrics.reason + metrics.count + px(Dip(86)))
                .max(px(Dip(if self.is_small { 216 } else { 280 })));
            self.groups = rect(files, top, groups, height);
            self.split = rect(self.groups.right(), top, Px(1), height);
            files = self.split.right() + side;
        }
        self.files = rect(files, top, page.right() - side - files, height);
        let inside = px(Dip(12));
        let advice = self.place_rule(below(rows)) + space.inside;
        self.advice = rect(
            page.x + inside,
            advice,
            page.width - inside - inside,
            space.line,
        );
        let facts = self.advice.bottom() + space.line_gap;
        self.place_file_facts(rows, facts, metrics, space);
    }

    /// Places `rows` rows of facts under the lists of Failures: the operation
    /// at the left, and its rule and result at the right.
    fn place_file_facts(&mut self, rows: i32, top: Px, metrics: &Metrics, space: Space) {
        let inside = Dip(12).to_px(metrics.dpi);
        let (left, right) = (self.page.x + inside, self.page.right() - inside);
        // The rule and the result need their room more than a folder, whose
        // tip has all of it.
        let share = if self.is_small { 40 } else { 50 };
        let middle = left + percent(right - left, share);
        let places = FactRows {
            top,
            line: space.line,
            metrics,
        };
        let end = middle - space.group;
        for (row, place) in (0..rows).zip([Place::Operation, Place::From, Place::To]) {
            self.facts[place as usize] = places.place(left, end, row, metrics.labels.left);
        }
        for (row, place) in (0..rows).zip([Place::Rule, Place::Done]) {
            self.facts[place as usize] = places.place(middle, right, row, metrics.labels.files);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::core::file_operations) fn metrics(dpi: u32) -> Metrics {
        let dpi = Dpi::new(dpi).expect("a real DPI");
        let px = |n| Dip(n).to_px(dpi);
        Metrics {
            dpi,
            font: px(15),
            outcome_font: px(27),
            share: px(32),
            amount: px(132),
            speed: px(78),
            time: px(66),
            note: px(150),
            size: px(52),
            labels: Labels {
                left: px(84),
                right: px(110),
                rule: px(110),
                sizes: px(48),
                files: px(96),
            },
            rule: px(130),
            group_by: [px(70), px(70), px(60)],
            reason: px(100),
            count: px(56),
            strip: px(30),
            tab: px(140),
            // "Alles stoppen", one of the widest captions of the languages.
            button: px(130),
            drive: DriveMetrics {
                name: px(36),
                number: px(44),
                // "MB/sn", the widest unit of the languages.
                unit: px(34),
                peak: px(46),
                badge: px(32),
            },
        }
    }

    /// A control that covers another or leaves the window is cut off, and
    /// nothing else sees it before a person does.
    #[test]
    fn the_page_fits_the_smallest_window_on_every_tab() {
        for dpi in [96, 144, 192] {
            let metrics = metrics(dpi);
            let px = |n| Dip(n).to_px(metrics.dpi);
            for (width, height) in [(760, 420), (760, 700), (1100, 640), (1600, 1000)] {
                let client = Size {
                    width: px(width),
                    height: px(height),
                };
                let shown = (Tab::ALL.into_iter()).map(|tab| (tab, true));
                for (tab, is_grouped) in shown.chain([(Tab::Failures, false)]) {
                    let parts = Parts {
                        tab: Some(tab),
                        is_grouped,
                        drives: 9,
                        lines: 3,
                        amount: px(180),
                        // "Finished with 1 failure" and its icon.
                        outcome: px(235),
                        counts: px(210),
                        silent: Some(SilentParts {
                            warning: px(340),
                            brief: px(130),
                            link: px(90),
                        }),
                    };
                    let l = Layout::compute(client, &metrics, parts);
                    let mut placed = vec![l.back, l.outcome, l.counts];
                    placed.extend([l.silent, l.link]);
                    let last = l.drives.cards;
                    placed.extend((last < parts.drives).then(|| l.drives.place(last)));
                    // A server with a long name and many letters.
                    let title = [px(90), px(62)];
                    for at in 0..last {
                        let card = l.drives.card(at, &metrics, title);
                        placed.extend([card.name, card.letters, card.arrow]);
                        let shown = if l.drives.low { 1 } else { 2 };
                        placed.extend(
                            (card.lines[..shown].iter().flatten()).filter(|r| r.width > Px(0)),
                        );
                        placed.extend((card.badge.width > Px(0)).then_some(card.badge));
                    }
                    for line in l.progress {
                        placed.extend([line.name, line.bar, line.share, line.amount]);
                        placed.extend([line.speed, line.time]);
                    }
                    placed.push(Rect {
                        height: metrics.strip,
                        ..l.tabs
                    });
                    let facts = || l.facts.iter().filter(|fact| fact.label.width > Px(0));
                    placed.push(l.rule);
                    placed.extend(facts().map(|fact| fact.label));
                    if tab == Tab::Failures {
                        if is_grouped {
                            placed.extend(l.group_by);
                            placed.extend([l.find, l.groups, l.split]);
                        }
                        placed.extend([l.files, l.advice, l.footer]);
                        placed.extend(l.actions);
                        placed.extend(facts().map(|fact| fact.value));
                    } else {
                        placed.push(l.queue);
                        placed.extend(l.buttons);
                        placed.extend(facts().flat_map(|fact| fact.parts));
                    }
                    for (at, a) in placed.iter().enumerate() {
                        assert!(
                            a.width > Px(0) && a.height > Px(0) && a.x >= Px(0),
                            "{at} {a:?} in {client:?} at {dpi}"
                        );
                        assert!(
                            a.right() <= client.width && a.bottom() <= client.height,
                            "{at} {a:?} in {client:?} at {dpi}"
                        );
                        for b in &placed[at + 1..] {
                            let apart = a.right() <= b.x
                                || b.right() <= a.x
                                || a.bottom() <= b.y
                                || b.bottom() <= a.y;
                            assert!(apart, "{at} {a:?} covers {b:?} in {client:?} at {dpi}");
                        }
                    }
                    // Three rows under a header, also below Group by.
                    let (list, least) = match tab {
                        Tab::Failures => (l.files, px(90)),
                        Tab::Queue | Tab::Deletes => (l.queue, px(100)),
                    };
                    assert!(list.height >= least, "{list:?} in {client:?} at {dpi}");
                }
            }
        }
    }
}
