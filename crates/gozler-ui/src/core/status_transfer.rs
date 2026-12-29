use super::captions::JobProgress;
use super::file_operations::{Gap, QueueAction};
use super::glyph::Glyph;
use super::layout::{COMPACT_GAP, Dip, Dpi, Px, Rect, icon};
use gozler_fileops::OperationId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Caption {
    pub(crate) id: OperationId,
    /// "Copying Music and 2 more", or "Copy: Paused".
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
    /// What the tooltip adds to the activity, such as the location that does
    /// not answer; empty without it.
    pub(crate) summary_tip: String,
}

/// What the person still has to look at: files that failed, or operations that
/// were interrupted (DESIGN.md: Status bar).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Warning {
    pub(crate) text: String,
    /// The text for a bar without the room: "37 failed".
    pub(crate) brief: String,
    pub(crate) tip: String,
    /// What a click opens the File operations page on.
    pub(crate) operations: Vec<OperationId>,
    /// `None` for a warning without Clear.
    pub(crate) clear: Option<Clear>,
}

/// What Clear after a warning takes off the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Clear {
    /// The ended operations that list the items.
    pub(crate) operations: Vec<OperationId>,
    /// How many items they list that no unfinished retry has. Clear is off
    /// at 0.
    pub(crate) items: u64,
    /// What screen readers say for the button.
    pub(crate) name: String,
    /// The button's tooltip: what it does, or why it is off.
    pub(crate) tip: String,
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
    /// A click on this warning: opens the page on what it warns of.
    Warning(usize),
    /// A right click: the menu of what the transfer can do.
    Menu,
    /// A right click on this warning: its menu, Show and Clear.
    WarningMenu(usize),
}

impl Click {
    /// Whether a menu answered the click, so Windows opens no other.
    pub(crate) fn is_menu(self) -> bool {
        matches!(self, Click::Menu | Click::WarningMenu(_))
    }
}

/// What the entry needs, in pixels. The activity, the percent, the time
/// left and the rates hold their widths (`Held`), so the entry does not move while they change.
pub(crate) struct Widths {
    pub(crate) icon: Px,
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

/// The least and the greatest width of the bar.
const BAR: [Dip; 2] = [Dip(64), Dip(220)];

/// The width down to which a long activity is cut. Without it, the name of one
/// file would take the room of the warnings.
const ACTIVITY: Dip = Dip(120);

impl Widths {
    /// The room of the entry without its rates, with the shortest bar and a
    /// long activity cut.
    pub(crate) fn least(&self, dpi: Dpi) -> Px {
        self.icon + self.activity.min(ACTIVITY.to_px(dpi)) + self.after_activity(dpi)
    }

    /// The room of the shortest bar, the percent and the time, each with the
    /// gap before it.
    fn after_activity(&self, dpi: Dpi) -> Px {
        let gap = COMPACT_GAP.to_px(dpi);
        let bar = if self.bar { BAR[0].to_px(dpi) } else { Px(0) };
        [bar, self.percent, self.left]
            .into_iter()
            .filter(|width| *width > Px(0))
            .fold(Px(0), |sum, width| sum + gap + width)
    }
}

/// Where the parts of the entry stand. A part that has no room is `None`,
/// and every part after it too, so the entry loses its rates first, then
/// its time left, its percent and its bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    /// The whole entry, which the clicks and the tooltip belong to.
    pub(crate) entry: Rect,
    pub(crate) icon: Option<Rect>,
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
        let beside = (end - x - widths.after_activity(dpi)).max(px(ACTIVITY));
        let activity = line(x, widths.activity.min(beside).min((end - x).max(Px(0))));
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
        // The bar takes the room that the percent and the time leave. A rate
        // shows only beside a bar of its whole length, so its pieces stay long
        // enough to see.
        let mut room = [widths.percent, widths.left]
            .into_iter()
            .filter(|width| *width > Px(0))
            .fold(end - activity.right() - gap, |room, width| {
                room - width - gap
            });
        let [least, most] = BAR.map(px);
        let whole = if widths.bar { most } else { Px(0) };
        let [byte_rate, file_rate] = [widths.byte_rate, widths.file_rate].map(|width| {
            let after = room - width - gap;
            if width > Px(0) && after >= whole {
                room = after;
                width
            } else {
                Px(0)
            }
        });
        let bar = room.clamp(least, most);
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
        let byte_rate = place(byte_rate, &line);
        let file_rate = place(file_rate, &line);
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
            activity: Px(90),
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

    /// The last parts are the least needed, so a narrow bar loses the rates,
    /// then the length of its progress, and never shows half of a part.
    #[test]
    fn a_narrow_room_drops_the_rates_then_shortens_the_bar() {
        let whole = compute(600, true);
        assert_eq!(whole.progress.unwrap().width, Px(220));
        assert_eq!(whole.entry.right(), whole.file_rate.unwrap().right());

        let exact = whole.entry.width.0;
        let no_files = compute(exact - 1, true);
        assert!(no_files.byte_rate.is_some() && no_files.file_rate.is_none());
        assert_eq!(no_files.progress.unwrap().width, Px(220));

        let no_rates = compute(no_files.entry.width.0 - 1, true);
        assert!(no_rates.percent.is_some() && no_rates.byte_rate.is_none());

        let least = widths(true).least(Dpi::new(96).unwrap()).0;
        let short = compute(least, true);
        assert_eq!(short.progress.unwrap().width, Px(64));
        assert!(short.percent.is_some());

        let no_percent = compute(least - 1, true);
        assert!(no_percent.progress.is_some() && no_percent.percent.is_none());

        let only_text = compute(50, true);
        assert!(only_text.progress.is_none() && only_text.percent.is_none());
        assert!(only_text.activity.right() <= middle(50).right());
    }

    /// A long file name must not take the room of the percent, nor that of the
    /// warnings, which are the only sign of failed files.
    #[test]
    fn a_long_name_is_cut_before_the_bar_and_the_percent_go() {
        let dpi = Dpi::new(96).unwrap();
        let long = Widths {
            activity: Px(900),
            ..widths(true)
        };
        assert!(long.least(dpi) < Px(300));
        let layout = Layout::compute(middle(400), &long, dpi);
        assert_eq!(layout.progress.unwrap().width, Px(64));
        assert_eq!(layout.percent.unwrap().right(), middle(400).right());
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
