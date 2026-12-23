use super::captions::JobProgress;
use super::file_operations::{Gap, QueueAction};
use super::glyph::Glyph;
use super::layout::{COMPACT_GAP, Dip, Dpi, Px, Rect, icon};
use gozler_fileops::OperationId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Caption {
    pub(crate) id: OperationId,
    pub(crate) name: String,
    pub(crate) status: String,
    pub(crate) activity: String,
    pub(crate) glyph: Option<Glyph>,
    pub(crate) progress: JobProgress,
    /// The piece of the bar whose location does not answer.
    pub(crate) gap: Option<Gap>,
    pub(crate) paused: bool,
    pub(crate) percent: String,
    /// "9 min left", or empty while nothing moves or no total is known.
    pub(crate) left: String,
    pub(crate) byte_rate: String,
    pub(crate) file_rate: String,
    pub(crate) pause: Option<QueueAction>,
    pub(crate) cancel: Option<QueueAction>,
    pub(crate) report: Option<QueueAction>,
    pub(crate) summary_tip: String,
}

/// What the person still has to look at: files that failed and operations that
/// were interrupted (DESIGN.md: Status bar).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Warning {
    pub(crate) text: String,
    pub(crate) tip: String,
    /// What a click opens the File operations page on.
    pub(crate) operations: Vec<OperationId>,
}

impl Caption {
    /// Whether the transfer runs, which its Cancel tells: it waits, is
    /// prepared, runs or is paused.
    pub(crate) fn runs(&self) -> bool {
        self.cancel.is_some()
    }

    /// The actions that the entry's context menu offers, in its order; a
    /// separator goes between the groups.
    pub(crate) fn menu(&self) -> Vec<Vec<QueueAction>> {
        let actions: Vec<_> = [self.pause, self.cancel, self.report]
            .into_iter()
            .flatten()
            .collect();
        if actions.is_empty() {
            Vec::new()
        } else {
            vec![actions]
        }
    }
}

/// What the person did to the transfer entry of the status bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Click {
    /// A click: opens the File operations page.
    Open,
    /// A click on the warning: opens the page on what it warns of.
    Warning,
    /// A right click: the menu of what the transfer can do.
    Menu,
}

/// What the entry needs, in pixels. The activity, the percent, the time
/// left and the rates hold their widths (`Held`), so the entry does not move while they change.
pub(crate) struct Widths {
    pub(crate) icon: Px,
    pub(crate) name: Px,
    pub(crate) activity: Px,
    pub(crate) percent: Px,
    pub(crate) left: Px,
    pub(crate) byte_rate: Px,
    pub(crate) file_rate: Px,
    /// Whether the entry shows a progress bar.
    pub(crate) bar: bool,
    /// The height of a line of text.
    pub(crate) line: Px,
}

/// Where the parts of the entry stand. A part that has no room is `None`,
/// and every part after it too, so the entry loses its rates first, then
/// its time left, its percent and its bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    /// The whole entry, which the clicks and the tooltip belong to.
    pub(crate) entry: Rect,
    pub(crate) icon: Option<Rect>,
    pub(crate) name: Rect,
    pub(crate) activity: Rect,
    pub(crate) progress: Option<Rect>,
    pub(crate) percent: Option<Rect>,
    pub(crate) left: Option<Rect>,
    pub(crate) byte_rate: Option<Rect>,
    pub(crate) file_rate: Option<Rect>,
}

impl Layout {
    pub(crate) fn compute(middle: Rect, widths: &Widths, dpi: Dpi) -> Layout {
        let px = |dip: Dip| dip.to_px(dpi);
        let gap = px(COMPACT_GAP);
        let icon_side = px(icon::TEXT_HEIGHT);
        let end = middle.right();
        let line = |x: Px, width: Px| Rect {
            x,
            y: middle.y + Px((middle.height - widths.line).0 / 2),
            width,
            height: widths.line,
        };
        let mut x = middle.x;
        let icon = (widths.icon > Px(0) && x + widths.icon <= end).then(|| {
            let rect = Rect {
                x,
                y: middle.y + Px((middle.height - icon_side).0 / 2),
                width: icon_side,
                height: icon_side,
            };
            x = x + widths.icon;
            rect
        });
        let name = line(x, widths.name.min((end - x).max(Px(0))));
        x = (name.right() + gap).min(end);
        let activity = line(x, widths.activity.min((end - x).max(Px(0))));
        x = (activity.right() + gap).min(end);
        // Each part after the activity shows whole or not at all, and ends
        // the entry when it does not fit. A part with no width, such as a
        // rate that is not shown, ends nothing.
        let mut fits = true;
        let mut place = |width: Px, rect: &dyn Fn(Px, Px) -> Rect| {
            if width <= Px(0) {
                return None;
            }
            fits = fits && x + width <= end;
            fits.then(|| {
                let placed = rect(x, width);
                x = placed.right() + gap;
                placed
            })
        };
        // The bar takes the room that the parts after it leave, so it is long
        // enough to show its pieces and never costs a rate its place.
        let after = [
            widths.percent,
            widths.left,
            widths.byte_rate,
            widths.file_rate,
        ]
        .into_iter()
        .filter(|width| *width > Px(0))
        .fold(Px(0), |sum, width| sum + width + gap);
        let bar = (end - activity.right() - gap - after).clamp(px(Dip(64)), px(Dip(220)));
        let progress = widths
            .bar
            .then(|| {
                place(bar, &|x, width| Rect {
                    x,
                    y: middle.y + Px((middle.height - px(Dip(10))).0 / 2),
                    width,
                    height: px(Dip(10)),
                })
            })
            .flatten();
        let percent = place(widths.percent, &line);
        let left = place(widths.left, &line);
        let byte_rate = place(widths.byte_rate, &line);
        let file_rate = place(widths.file_rate, &line);
        let last = [file_rate, byte_rate, left, percent, progress]
            .into_iter()
            .flatten()
            .next()
            .unwrap_or(activity);
        Layout {
            entry: Rect {
                width: last.right() - middle.x,
                ..middle
            },
            icon,
            name,
            activity,
            progress,
            percent,
            left,
            byte_rate,
            file_rate,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widths(bar: bool) -> Widths {
        Widths {
            icon: Px(20),
            name: Px(30),
            activity: Px(60),
            percent: Px(30),
            left: Px(0),
            byte_rate: Px(60),
            file_rate: Px(70),
            bar,
            line: Px(16),
        }
    }

    fn middle(width: i32) -> Rect {
        Rect {
            x: Px(100),
            y: Px(0),
            width: Px(width),
            height: Px(24),
        }
    }

    fn compute(width: i32, bar: bool) -> Layout {
        Layout::compute(middle(width), &widths(bar), Dpi::new(96).unwrap())
    }

    /// The last parts are the least needed, so a narrow bar loses them
    /// first and never shows half of one.
    #[test]
    fn a_narrow_room_drops_the_rates_before_the_percent_and_the_bar() {
        let whole = compute(364, true);
        assert_eq!(whole.progress.unwrap().width, Px(64));
        assert!(whole.file_rate.is_some() && whole.progress.is_some());
        assert_eq!(whole.entry.right(), whole.file_rate.unwrap().right());

        let no_files = compute(whole.byte_rate.unwrap().right().0 - 100, true);
        assert!(no_files.byte_rate.is_some() && no_files.file_rate.is_none());

        let no_rates = compute(whole.percent.unwrap().right().0 - 100, true);
        assert!(no_rates.percent.is_some() && no_rates.byte_rate.is_none());

        let no_percent = compute(whole.progress.unwrap().right().0 - 100, true);
        assert!(no_percent.progress.is_some() && no_percent.percent.is_none());

        let only_text = compute(50, true);
        assert!(only_text.progress.is_none() && only_text.percent.is_none());
        assert!(only_text.activity.right() <= middle(50).right());
    }

    /// A transfer that has no bar still shows its rates, and its clicks
    /// reach only what it shows.
    #[test]
    fn an_entry_without_a_bar_ends_at_its_last_part() {
        let layout = compute(500, false);
        assert!(layout.progress.is_none() && layout.percent.is_some());
        assert_eq!(layout.entry.right(), layout.file_rate.unwrap().right());
        assert!(layout.entry.right() <= middle(500).right());
    }

    #[test]
    fn the_menu_offers_what_the_caption_can_do() {
        let mut caption = Caption {
            id: OperationId::for_tests(1),
            name: String::new(),
            status: String::new(),
            activity: String::new(),
            glyph: None,
            progress: Default::default(),
            gap: None,
            paused: false,
            percent: String::new(),
            left: String::new(),
            byte_rate: String::new(),
            file_rate: String::new(),
            pause: Some(QueueAction::Pause),
            cancel: Some(QueueAction::Cancel),
            report: None,
            summary_tip: String::new(),
        };
        assert_eq!(
            caption.menu(),
            vec![vec![QueueAction::Pause, QueueAction::Cancel]]
        );
        caption.pause = None;
        caption.cancel = None;
        caption.report = Some(QueueAction::Report);
        assert_eq!(caption.menu(), vec![vec![QueueAction::Report]]);
        caption.report = None;
        assert!(caption.menu().is_empty());
    }
}
