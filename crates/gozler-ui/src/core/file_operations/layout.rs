//! Places the controls of the File operations page in its window.

use super::drive_row::{DriveMetrics, DriveRow};
use super::page::Tab;
use crate::core::layout::{
    Dip, Dpi, GROUP, MARGIN, Px, RELATED, Rect, SCROLL_BAR, Size, box_height, button_height, icon,
};

/// A line of text is this much taller than its font.
const LINE_PADDING: Dip = Dip(3);
/// Between two lines of the progress.
const LINE_GAP: Dip = Dip(5);
const WHOLE_BAR: Dip = Dip(16);
const BAR: Dip = Dip(9);
const BACK: Dip = Dip(28);
const FIND: Dip = Dip(220);
/// Every tab, so a count that changes moves none.
const TAB: Dip = Dip(164);
/// Below this height the facts take two lines.
const LOW: Dip = Dip(600);
/// Below this width the lists and the names give up room.
const NARROW: Dip = Dip(900);

/// The widths that the page's texts and fonts need.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Metrics {
    pub(crate) dpi: Dpi,
    /// The heights of the message font and of the title's.
    pub(crate) font: Px,
    pub(crate) title_font: Px,
    pub(crate) title: Px,
    /// "100%" in the semibold font.
    pub(crate) share: Px,
    /// The widest size, share and "18.8 GB of 88.3 GB".
    pub(crate) size: Px,
    pub(crate) amount: Px,
    /// The widest label of the facts at the left, and at the right.
    pub(crate) labels: [Px; 2],
    /// The widest button, its icon and its caption.
    pub(crate) button: Px,
    pub(crate) drive: DriveMetrics,
}

/// What of the page shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Parts {
    pub(crate) tab: Tab,
    /// How many drives the cards are about.
    pub(crate) drives: usize,
    pub(crate) progress: bool,
    pub(crate) whole: bool,
    /// The width of the link beside the drive that does not answer.
    pub(crate) link: Px,
    /// The width of the speed and the time left.
    pub(crate) speed: Px,
}

/// A bar with its texts, all on one line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LineRects {
    pub(crate) name: Rect,
    pub(crate) bar: Rect,
    pub(crate) share: Rect,
    pub(crate) amount: Rect,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Fact {
    pub(crate) label: Rect,
    pub(crate) value: Rect,
    /// The size, its share and what it is a share of.
    pub(crate) parts: [Rect; 3],
}

/// Where each control stands. One that has no place has no width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Layout {
    pub(crate) back: Rect,
    pub(crate) title: Rect,
    pub(crate) counts: Rect,
    pub(crate) drives: DriveRow,
    pub(crate) whole: LineRects,
    pub(crate) warning: Rect,
    pub(crate) link: Rect,
    pub(crate) divider: Rect,
    pub(crate) activity: Rect,
    pub(crate) speed: Rect,
    pub(crate) operation: LineRects,
    pub(crate) file: LineRects,
    pub(crate) tabs: Rect,
    pub(crate) tab: Px,
    pub(crate) find: Rect,
    pub(crate) queue: Rect,
    pub(crate) facts: [[Fact; 4]; 2],
    /// Cancel all at the left, then the others against the right edge.
    pub(crate) buttons: [Rect; 7],
    pub(crate) groups: Rect,
    pub(crate) files: Rect,
    /// What the files are, and of which operation.
    pub(crate) footer: [Rect; 2],
    /// Retry, Replace, Keep both and Clear, against the right edge.
    pub(crate) actions: [Rect; 4],
}

impl Layout {
    pub(crate) fn compute(client: Size, metrics: &Metrics, parts: Parts) -> Layout {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let (margin, related, group) = (px(MARGIN), px(RELATED), px(GROUP));
        let line = metrics.font + px(LINE_PADDING);
        let low = Layout::is_low(client, metrics.dpi);
        let narrow = Layout::is_narrow(client, metrics.dpi);
        let right = client.width - margin;
        let mut layout = Layout::default();

        let head = px(BACK).max(metrics.title_font);
        let centred = |y: Px, row: Px, height: Px| y + Px((row.0 - height.0) / 2);
        layout.back = Rect {
            x: related.min(margin),
            y: margin,
            width: px(BACK),
            height: head,
        };
        layout.title = Rect {
            x: layout.back.right() + px(icon::GAP),
            y: centred(margin, head, metrics.title_font),
            width: metrics.title,
            height: metrics.title_font,
        };
        let counts = layout.title.right() + group;
        layout.counts = Rect {
            x: counts,
            y: centred(margin, head, line),
            width: (right - counts).max(Px(0)),
            height: line,
        };
        let mut y = margin + head;
        if parts.drives > 0 {
            let area = Rect {
                x: margin,
                y: y + px(if low { Dip(6) } else { Dip(10) }),
                width: right - margin,
                height: Px(0),
            };
            layout.drives = DriveRow::new(parts.drives, area, metrics, client);
            y = layout.drives.bottom();
        }
        if parts.progress {
            y = layout.place_progress(y + if low { related } else { group }, right, metrics, parts);
        }

        y = y + if low { related } else { margin };
        let row = box_height(metrics.font, metrics.dpi);
        layout.tab = px(TAB).min(Px((client.width - margin - margin).0 / 5));
        layout.tabs = Rect {
            x: margin,
            y,
            width: Px(layout.tab.0 * 3),
            height: row,
        };
        let find = px(FIND).min(right - layout.tabs.right() - group);
        layout.find = Rect {
            x: right - find,
            width: find,
            ..layout.tabs
        };
        let top = y + row + px(icon::GAP);
        let bottom = client.height - margin;
        let button = button_height(metrics.font, metrics.dpi);
        let button_at = |x: Px, bottom: Px| Rect {
            x,
            y: bottom - button,
            width: metrics.button,
            height: button,
        };
        if parts.tab == Tab::Queue {
            let count = layout.buttons.len() as i32;
            // Long captions leave no room for the padding in a small window.
            let width = (metrics.button).min(Px((right - margin + related).0 / count) - related);
            for (rect, from_right) in layout.buttons.iter_mut().zip((1..=count).rev()) {
                let x = if from_right == count {
                    margin
                } else {
                    right - Px(from_right * (width + related).0) + related
                };
                *rect = Rect {
                    width,
                    ..button_at(x, bottom)
                };
            }
            let facts_bottom = bottom - button - if low { related } else { group };
            let lines = if low { 2 } else { 4 };
            let facts_top = facts_bottom - Px(line.0 * lines);
            layout.place_facts(facts_top, right, metrics, low);
            layout.queue = Rect {
                x: margin,
                y: top,
                width: right - margin,
                height: (facts_top - related - top).max(Px(0)),
            };
            return layout;
        }
        let footer = Px(line.0 * 2);
        let lists = Rect {
            x: margin,
            y: top,
            width: if narrow {
                px(Dip(264))
            } else {
                Px(client.width.0 * 26 / 100)
                    .max(px(Dip(290)))
                    .min(px(Dip(340)))
            },
            height: (bottom - footer.max(button) - related - top).max(Px(0)),
        };
        layout.groups = lists;
        layout.files = Rect {
            x: lists.right() + related,
            width: (right - lists.right() - related).max(Px(0)),
            ..lists
        };
        let count = layout.actions.len() as i32;
        // In a small window the footer keeps a third of the row.
        let room = Px((right - margin).0 * 2 / 3 + related.0);
        let width = (metrics.button).min(Px(room.0 / count) - related);
        for (rect, from_right) in layout.actions.iter_mut().zip((1..=count).rev()) {
            *rect = Rect {
                width,
                ..button_at(
                    right - Px(from_right * (width + related).0) + related,
                    centred(bottom - footer, footer, button) + button,
                )
            };
        }
        for (at, rect) in layout.footer.iter_mut().enumerate() {
            *rect = Rect {
                x: margin,
                y: bottom - footer + Px(line.0 * i32::try_from(at).unwrap_or(0)),
                width: (layout.actions[0].x - group - margin).max(Px(0)),
                height: line,
            };
        }
        layout
    }

    /// Whether a window of `client` has no room for the Operation column.
    pub(crate) fn is_narrow(client: Size, dpi: Dpi) -> bool {
        client.width < NARROW.to_px(dpi)
    }

    /// Whether a window of `client` has room for fewer lines.
    pub(super) fn is_low(client: Size, dpi: Dpi) -> bool {
        client.height < LOW.to_px(dpi)
    }

    /// Places the progress from `top` on, and returns where it ends.
    fn place_progress(&mut self, top: Px, right: Px, metrics: &Metrics, parts: Parts) -> Px {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let (margin, gap, group) = (px(MARGIN), px(RELATED), px(GROUP));
        let line = metrics.font + px(LINE_PADDING);
        let next = line + px(LINE_GAP);
        let rows = [top, top + next, top + next + next];
        let line_at = |x: Px, y: Px, width: Px| Rect {
            x,
            y,
            width: width.max(Px(0)),
            height: line,
        };
        let bar_at = |x: Px, y: Px, width: Px, height: Dip| Rect {
            y: y + Px((line - px(height)).0 / 2),
            height: px(height),
            ..line_at(x, y, width)
        };
        let mut left = margin;
        if parts.whole {
            let end = margin + Px((right - margin).0 * 38 / 100);
            let amount = line_at(end - metrics.amount, rows[0], metrics.amount);
            let share = line_at(amount.x - gap - metrics.share, rows[0], metrics.share);
            self.whole = LineRects {
                name: line_at(margin, rows[0], share.x - gap - margin),
                bar: bar_at(margin, rows[1], end - margin, WHOLE_BAR),
                share,
                amount,
            };
            let link = parts.link.min(Px((end - margin).0 / 2));
            self.link = line_at(end - link, rows[2], link);
            self.warning = line_at(margin, rows[2], self.link.x - gap - margin);
            self.divider = Rect {
                x: end + group,
                y: top,
                width: Px(1),
                height: rows[2] + line - top,
            };
            left = end + group + group;
        }
        let speed = parts.speed.min(Px((right - left).0 / 2));
        self.speed = line_at(right - speed, rows[0], speed);
        self.activity = line_at(left, rows[0], self.speed.x - gap - left);
        let measured = |y: Px| {
            let amount = line_at(right - metrics.amount, y, metrics.amount);
            let share = line_at(amount.x - gap - metrics.share, y, metrics.share);
            let name = line_at(left, y, Px((right - left).0 * 27 / 100));
            let bar = name.right() + gap;
            LineRects {
                name,
                bar: bar_at(bar, y, share.x - gap - bar, BAR),
                share,
                amount,
            }
        };
        self.operation = measured(rows[1]);
        self.file = measured(rows[2]);
        rows[2] + line
    }

    /// Places the facts from `top` on: two columns of four, or in a low
    /// window two lines, without the folders, which the queue's columns show.
    fn place_facts(&mut self, top: Px, right: Px, metrics: &Metrics, low: bool) {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let (margin, gap, group) = (px(MARGIN), px(RELATED), px(GROUP));
        let line = metrics.font + px(LINE_PADDING);
        let width = right - margin;
        let fact = |x: Px, end: Px, at: i32, label: Px| {
            let y = top + Px(line.0 * at);
            let rect = |x: Px, width: Px| Rect {
                x,
                y,
                width: width.max(Px(0)),
                height: line,
            };
            let value = x + label + gap;
            let share = value + metrics.size + gap;
            let of = share + metrics.share + gap;
            Fact {
                label: rect(x, label),
                value: rect(value, end - value),
                parts: [
                    rect(value, metrics.size),
                    rect(share, metrics.share),
                    rect(of, end - of),
                ],
            }
        };
        let [left_label, right_label] = metrics.labels;
        if low {
            // A size, its share and what it is a share of need more room than
            // the names, which are cut.
            let names = Px((width.0 - 2 * group.0) * 28 / 100);
            let sizes = Px((width.0 - 2 * group.0 - names.0) / 2);
            let widths = [names, sizes, sizes];
            let columns = [margin, margin + names + group, right - sizes];
            for (at, column, line) in [(0, 0, 0), (3, 0, 1)] {
                let x = columns[column];
                self.facts[0][at] = fact(x, x + widths[column], line, left_label);
            }
            for (at, column, line) in [(0, 1, 0), (1, 1, 1), (2, 2, 0), (3, 2, 1)] {
                let x = columns[column];
                self.facts[1][at] = fact(x, x + widths[column], line, right_label);
            }
            return;
        }
        let half = Px((width - group).0 / 2);
        for at in 0..4 {
            let line = i32::try_from(at).unwrap_or(0);
            self.facts[0][at] = fact(margin, margin + half, line, left_label);
            self.facts[1][at] = fact(right - half, right, line, right_label);
        }
    }

    /// The widths of the queue's columns: the last three hold sizes and
    /// times, and the names share the rest.
    pub(crate) fn queue_columns(&self, metrics: &Metrics) -> [Px; 7] {
        let px = |dip: Dip| dip.to_px(metrics.dpi);
        let number = metrics.size + px(Dip(16));
        let drive = px(Dip(64));
        let rest = (self.queue.width - px(SCROLL_BAR) - drive - Px(number.0 * 3)).max(Px(0));
        let part = |percent: i32| Px(rest.0 * percent / 100);
        [part(36), drive, part(28), part(36), number, number, number]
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
            title_font: px(20),
            title: px(110),
            share: px(32),
            size: px(60),
            amount: px(125),
            labels: [px(70), px(80)],
            // "Ejecutar primero", the widest caption of the languages.
            button: px(130),
            drive: DriveMetrics {
                name: px(36),
                number: px(44),
                // "MB/sn", the widest unit of the languages.
                unit: px(34),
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
            for (width, height) in [(760, 420), (760, 700), (1100, 590), (1600, 1000)] {
                let client = Size {
                    width: px(width),
                    height: px(height),
                };
                for tab in [Tab::Queue, Tab::Reasons] {
                    let parts = Parts {
                        tab,
                        drives: 9,
                        progress: true,
                        whole: true,
                        link: px(90),
                        speed: px(130),
                    };
                    let l = Layout::compute(client, &metrics, parts);
                    let mut placed = vec![l.back, l.title, l.counts, l.warning, l.link];
                    placed.extend([l.divider, l.activity, l.speed, l.tabs]);
                    let last = l.drives.cards;
                    placed.extend((last < parts.drives).then(|| l.drives.place(last)));
                    // A server with a long name and many letters.
                    let title = [px(90), px(62)];
                    for at in 0..last {
                        let card = l.drives.card(at, &metrics, title);
                        placed.extend(card.edges);
                        placed.extend([card.name, card.letters, card.arrow]);
                        placed.extend(card.lines[0]);
                        placed.extend(card.lines[1].iter().filter(|_| !l.drives.low));
                        placed.extend((card.badge.width > Px(0)).then_some(card.badge));
                    }
                    for line in [l.whole, l.operation, l.file] {
                        placed.extend([line.name, line.bar, line.share, line.amount]);
                    }
                    if tab == Tab::Queue {
                        placed.push(l.queue);
                        placed.extend(l.buttons);
                        for fact in l.facts.iter().flatten().filter(|f| f.label.width > Px(0)) {
                            placed.push(fact.label);
                            placed.extend(fact.parts);
                        }
                    } else {
                        placed.extend([l.find, l.groups, l.files]);
                        placed.extend(l.actions);
                        placed.extend(l.footer);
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
                    let list = if tab == Tab::Queue { l.queue } else { l.files };
                    assert!(list.height >= px(110), "{list:?} in {client:?} at {dpi}");
                }
            }
        }
    }
}
