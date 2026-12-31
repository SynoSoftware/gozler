//! Places the controls of the File operations page in its window.

use super::drive_row::{DriveMetrics, DriveRow};
use super::page::{Place, Tab, View};
use crate::core::layout::{Dip, Dpi, Px, RELATED, Rect, Size, box_height, button_height, icon};

const HEAD: Dip = Dip(28);
const BUTTON: Dip = Dip(96);
const FIND: Dip = Dip(220);
/// The frame of the tab control around its page.
const FRAME: Dip = Dip(2);
/// A shorter list of operations shows less than four of them.
const LIST: Dip = Dip(110);
/// A shorter bar of the progress does not show how far the work is.
const BAR: Dip = Dip(48);
/// The rows of the facts under the lists of the failures, and how many a low
/// window has room for.
const FILE_FACTS: [usize; 3] = [3, 1, 0];

/// The room that the texts of the page need, in its language and its fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Metrics {
    pub(crate) dpi: Dpi,
    /// The heights of the message font, and of the title's, which the speed
    /// has too.
    pub(crate) font: Px,
    pub(crate) title_font: Px,
    /// "100%" in the semibold font.
    pub(crate) share: Px,
    /// The widest items, size and time in the rows of the progress.
    pub(crate) items: Px,
    pub(crate) size: Px,
    pub(crate) time: Px,
    /// The widest speed and IOPS beside the progress.
    pub(crate) fast: Px,
    pub(crate) labels: Labels,
    pub(crate) cells: Cells,
    /// "Group by" and its three choices, each with its circle.
    pub(crate) group_by: [Px; 4],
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

/// The widest label in each half of the facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Labels {
    pub(crate) left: Px,
    pub(crate) right: Px,
}

/// The columns of the list of operations that are as wide as their widest
/// usual text, and its scroll bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cells {
    pub(crate) from: Px,
    pub(crate) left: Px,
    pub(crate) speed: Px,
    pub(crate) iops: Px,
    pub(crate) time: Px,
    pub(crate) scroll_bar: Px,
}

/// What of the page shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Parts {
    pub(crate) view: View,
    /// How many drives the cards are about.
    pub(crate) drives: usize,
    /// An operation is listed, so the progress has its place.
    pub(crate) has_work: bool,
    /// The width of the link to the other view with its icon; 0 without it.
    pub(crate) flip: Px,
}

/// A row of the progress. Each text has the same place whatever the row says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LineRects {
    pub(crate) name: Rect,
    pub(crate) items: Rect,
    pub(crate) size: Rect,
    pub(crate) time: Rect,
    pub(crate) share: Rect,
    pub(crate) bar: Rect,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FactRects {
    pub(crate) label: Rect,
    pub(crate) value: Rect,
}

/// Where each control stands. One that has no place has no width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Layout {
    is_small: bool,
    pub(crate) back: Rect,
    pub(crate) title: Rect,
    pub(crate) flip: Rect,
    pub(crate) drives: DriveRow,
    pub(crate) progress: [LineRects; 3],
    /// The speed and the IOPS.
    pub(crate) fast: [Rect; 2],
    /// The tab control, with the frame around its page.
    pub(crate) tabs: Rect,
    /// The frame around the failures, which have no tabs.
    pub(crate) frame: Rect,
    /// Inside that frame, or inside the one of the tab control.
    pub(crate) page: Rect,
    /// The list of operations, of the queue or of the deletes.
    pub(crate) queue: Rect,
    /// Its columns for the queue.
    columns: [Px; 8],
    /// The line above the facts.
    pub(crate) rule: Rect,
    /// In the order of [`Place::ALL`].
    pub(crate) facts: [FactRects; Place::ALL.len()],
    /// "Group by" and its three choices.
    pub(crate) group_by: [Rect; 4],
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
    /// Inside the tab control's page.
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
            group: px(20, 10),
            inside: px(12, 8),
            line: metrics.font + px(5, 3),
            line_gap: px(4, 2),
        }
    }

    /// The height of `lines` rows of facts.
    fn facts(&self, lines: usize) -> Px {
        times(self.line, lines) + self.inside + self.inside
    }
}

fn times(px: Px, count: usize) -> Px {
    Px(px.0 * count as i32)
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
        layout.place_head(right, metrics, parts.flip, space);
        let button = button_height(metrics.font, metrics.dpi);
        let button_top = client.height - margin - button;
        let count = Px(layout.buttons.len() as i32);
        // Long captions leave no room for the padding in a small window.
        let fit = Px((right - margin + px(RELATED)).0 / count.0) - px(RELATED);
        let width = metrics.button.max(px(BUTTON)).min(fit);
        let from_right = |at: usize| {
            let places = times(width + px(RELATED), at + 1);
            rect(right - places + px(RELATED), button_top, width, button)
        };

        let mut y = space.inside + px(HEAD);
        let bottom = button_top - space.inside;
        if parts.view == View::Failures {
            let top = y + space.inside;
            layout.frame = rect(margin, top, right - margin, bottom - top);
            let edge = Px(1);
            layout.page = rect(
                margin + edge,
                top + edge,
                layout.frame.width - edge - edge,
                layout.frame.height - edge - edge,
            );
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
            layout.place_lists(metrics, space);
            return layout;
        }

        if parts.drives > 0 {
            let area = rect(margin, y + space.inside, right - margin, Px(0));
            layout.drives = DriveRow::new(parts.drives, area, metrics, client);
            y = layout.drives.bottom();
        }
        if parts.has_work {
            let area = rect(margin, y + space.group, right - margin, Px(0));
            y = layout.place_progress(area, metrics, space);
        }
        let top = y + space.group;
        layout.tabs = rect(margin, top, right - margin, bottom - top);
        let frame = px(FRAME);
        layout.page = rect(
            margin + frame,
            top + metrics.strip,
            layout.tabs.width - frame - frame,
            layout.tabs.height - metrics.strip - frame,
        );
        let count = layout.buttons.len();
        for (at, place) in layout.buttons.iter_mut().enumerate() {
            *place = from_right(count - 1 - at);
        }
        layout.buttons[0].x = margin;
        layout.place_operations(metrics, space);
        layout
    }

    /// Whether a window of `client` gets less spacing, fewer lines and no
    /// Operation column among the failures.
    pub(crate) fn is_small(client: Size, dpi: Dpi) -> bool {
        client.width < Dip(900).to_px(dpi) || client.height < Dip(600).to_px(dpi)
    }

    /// The title and the link share one baseline.
    fn place_head(&mut self, right: Px, metrics: &Metrics, flip: Px, space: Space) {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let (top, head) = (space.inside, px(HEAD));
        // The arrow has room around it, so the picture itself starts at the
        // margin.
        self.back = rect(space.margin - px(Dip(6)), top, head, head);
        let title_top = top + half(head - metrics.title_font);
        // Of a line of Segoe UI, 81 % stand above the baseline.
        let y = title_top + percent(metrics.title_font - metrics.font, 81);
        let title = self.back.right() + px(icon::GAP);
        let mut end = right;
        if flip > Px(0) {
            self.flip = rect(right - flip, y, flip, space.line);
            end = self.flip.x - space.group;
        }
        self.title = rect(title, title_top, end - title, metrics.title_font);
    }

    /// Places the rows of the progress and the speed beside them from the top
    /// of `area` on, and returns where they end. The places depend only on the
    /// window, so no number moves when other work starts or the tab changes.
    fn place_progress(&mut self, area: Rect, metrics: &Metrics, space: Space) -> Px {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let (gap, apart) = if self.is_small {
            (px(Dip(12)), px(Dip(16)))
        } else if area.width > px(Dip(1400)) {
            (px(Dip(24)), px(Dip(32)))
        } else {
            (px(Dip(16)), px(Dip(32)))
        };
        let fast = area.right() - metrics.fast;
        let mut fast_top = area.y;
        for place in &mut self.fast {
            *place = rect(fast, fast_top, metrics.fast, metrics.title_font);
            fast_top = place.bottom();
        }

        let end = fast - apart;
        let texts = metrics.items + metrics.size + metrics.time + metrics.share;
        let free = end - area.x - texts - times(gap, 5);
        let name = half(free)
            .max(px(Dip(210)))
            .min(px(Dip(320)))
            .min(free - px(BAR));
        let mut y = area.y;
        for row in &mut self.progress {
            let line = |x: Px, width: Px| rect(x, y, width, space.line);
            let name = line(area.x, name);
            let items = line(name.right() + gap, metrics.items);
            let size = line(items.right() + gap, metrics.size);
            let time = line(size.right() + gap, metrics.time);
            let share = line(time.right() + gap, metrics.share);
            let (bar, height) = (share.right() + gap, px(Dip(12)));
            *row = LineRects {
                name,
                items,
                size,
                time,
                share,
                bar: rect(bar, y + half(space.line - height), end - bar, height),
            };
            y = y + space.line + space.line_gap;
        }
        (y - space.line_gap).max(fast_top)
    }

    /// Places a list of operations and the facts under it, at the same places
    /// for the queue and for the deletes.
    fn place_operations(&mut self, metrics: &Metrics, space: Space) {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let page = self.page;
        let mut left = &[Place::Operation, Place::From, Place::To, Place::Last][..];
        let mut right = &[Place::Rule, Place::Replaces, Place::Uses, Place::Done][..];
        // The columns also show the two folders.
        if page.height - space.facts(left.len()) < px(LIST) {
            left = &[Place::Operation, Place::Last];
            right = &[Place::Uses, Place::Done];
        }
        let height = space.facts(left.len());
        let (side, above) = (px(Dip(6)), px(Dip(4)));
        self.queue = rect(
            page.x + side,
            page.y + above,
            page.width - side - side,
            page.height - height - above,
        );
        let top = self.place_rule(height);
        self.place_facts(top + space.inside, [left, right], metrics, space);

        let cells = metrics.cells;
        let numbers = [cells.left, cells.speed, cells.iops, cells.time];
        let fixed = numbers
            .into_iter()
            .fold(cells.from, |sum, width| sum + width);
        let free = self.queue.width - cells.scroll_bar - fixed;
        let (operation, to) = (percent(free, 42), percent(free, 14));
        let status = (free - operation - to).max(Px(0));
        let [left, speed, iops, time] = numbers;
        self.columns = [operation, cells.from, to, status, left, speed, iops, time];
    }

    /// The widths of the columns of the list on `tab`. A delete goes nowhere
    /// and moves no bytes, so its folder also takes the room of To, and its
    /// IOPS that of the speed.
    pub(crate) fn columns(&self, tab: Tab) -> Vec<Px> {
        let [operation, from, to, status, left, speed, iops, time] = self.columns;
        match tab {
            Tab::Queue => self.columns.to_vec(),
            Tab::Deletes => vec![operation, from + to, status, left, speed + iops, time],
        }
    }

    /// Places the line above the facts, which take `height` at the bottom of
    /// the page, and returns where it stands.
    fn place_rule(&mut self, height: Px) -> Px {
        let top = self.page.bottom() - height;
        self.rule = rect(self.page.x, top, self.page.width, Px(1));
        top
    }

    /// Places `halves`, the facts at the left and those at the right, in rows
    /// from `top` on.
    fn place_facts(&mut self, top: Px, halves: [&[Place]; 2], metrics: &Metrics, space: Space) {
        let inside = Dip(12).to_px(metrics.dpi);
        let gap = RELATED.to_px(metrics.dpi);
        let right = self.page.right() - inside;
        // Not under a column of the list, whose widths follow the window.
        let middle = self.page.x + half(self.page.width);
        let rooms = [
            (
                self.page.x + inside,
                middle - space.group,
                metrics.labels.left,
            ),
            (middle, right, metrics.labels.right),
        ];
        for (places, (x, end, label)) in halves.into_iter().zip(rooms) {
            for (row, place) in places.iter().enumerate() {
                let y = top + times(space.line, row);
                let value = x + label + gap;
                self.facts[*place as usize] = FactRects {
                    label: rect(x, y, label, space.line),
                    value: rect(value, y, end - value, space.line),
                };
            }
        }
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

    /// Places the groups, the files beside them, what helps and the facts.
    fn place_lists(&mut self, metrics: &Metrics, space: Space) {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let page = self.page;
        let top = self.place_grouping(metrics, space);
        // What helps stands over the facts, a little apart from them.
        let below = |rows: usize| space.facts(rows + 1) + times(space.line_gap, rows.min(1));
        let room = page.bottom() - top;
        let rows = (FILE_FACTS.into_iter())
            .find(|&rows| room - below(rows) >= px(LIST))
            .unwrap_or_default();
        let height = room - below(rows);
        let side = px(Dip(6));
        let groups = (metrics.reason + metrics.count + px(Dip(86)))
            .max(px(Dip(if self.is_small { 216 } else { 280 })));
        self.groups = rect(page.x + side, top, groups, height);
        self.split = rect(self.groups.right(), top, Px(1), height);
        let files = self.split.right() + side;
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
        let left = &[Place::Operation, Place::From, Place::To][..rows];
        let right = &[Place::Rule, Place::Replaces][..rows.min(2)];
        self.place_facts(facts, [left, right], metrics, space);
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
            title_font: px(27),
            share: px(32),
            // The widest of the languages.
            items: px(168),
            size: px(132),
            time: px(110),
            fast: px(122),
            labels: Labels {
                left: px(84),
                right: px(110),
            },
            cells: Cells {
                from: px(56),
                left: px(92),
                speed: px(80),
                iops: px(60),
                time: px(72),
                scroll_bar: px(17),
            },
            group_by: [px(70), px(70), px(60), px(84)],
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
    fn the_page_fits_the_smallest_window_on_both_views() {
        for dpi in [96, 144, 192] {
            let metrics = metrics(dpi);
            let px = |n| Dip(n).to_px(metrics.dpi);
            for (width, height) in [(760, 420), (760, 700), (1100, 640), (1600, 1000)] {
                let client = Size {
                    width: px(width),
                    height: px(height),
                };
                for view in [View::Operations, View::Failures] {
                    let parts = Parts {
                        view,
                        drives: 9,
                        has_work: true,
                        // "File operations" with its icon.
                        flip: px(120),
                    };
                    let l = Layout::compute(client, &metrics, parts);
                    let mut placed = vec![l.back, l.title, l.flip, l.rule];
                    let facts = l.facts.iter().filter(|fact| fact.label.width > Px(0));
                    placed.extend(facts.flat_map(|fact| [fact.label, fact.value]));
                    let list = if view == View::Failures {
                        placed.extend(l.group_by);
                        placed.extend([l.find, l.groups, l.split]);
                        placed.extend([l.files, l.advice, l.footer]);
                        placed.extend(l.actions);
                        l.files
                    } else {
                        let last = l.drives.cards;
                        placed.extend((last < parts.drives).then(|| l.drives.place(last)));
                        // A server with a long name and many letters.
                        let title = [px(90), px(62)];
                        for at in 0..last {
                            let card = l.drives.card(at, &metrics, title);
                            placed.extend([card.name, card.letters, card.arrow]);
                            let lines = card.lines.iter().flatten();
                            placed.extend(lines.filter(|r| r.width > Px(0)));
                            placed.extend((card.badge.width > Px(0)).then_some(card.badge));
                        }
                        for line in l.progress {
                            placed.extend([line.name, line.items, line.size]);
                            placed.extend([line.time, line.share, line.bar]);
                        }
                        placed.extend(l.fast);
                        placed.push(Rect {
                            height: metrics.strip,
                            ..l.tabs
                        });
                        placed.push(l.queue);
                        placed.extend(l.buttons);
                        l.queue
                    };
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
                    assert!(list.height >= px(90), "{list:?} in {client:?} at {dpi}");
                }
            }
        }
    }

    /// The person learns where each number stands. A column that is a few
    /// pixels off on the other tab makes them look for it again.
    #[test]
    fn the_columns_of_both_tabs_stand_at_the_same_places() {
        let client = Size {
            width: Px(1100),
            height: Px(700),
        };
        let parts = Parts {
            has_work: true,
            ..Parts::default()
        };
        let l = Layout::compute(client, &metrics(96), parts);
        let ends = |tab| {
            let mut end = Px(0);
            let add = |width| {
                end = end + width;
                end
            };
            l.columns(tab).into_iter().map(add).collect::<Vec<_>>()
        };
        let (queue, deletes) = (ends(Tab::Queue), ends(Tab::Deletes));
        assert_eq!(deletes, [0, 2, 3, 4, 6, 7].map(|at: usize| queue[at]));
        assert!(queue[7] <= l.queue.width, "{queue:?} in {:?}", l.queue);
    }
}
