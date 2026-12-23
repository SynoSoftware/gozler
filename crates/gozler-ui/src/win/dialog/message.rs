//! Gozler's one message box (DESIGN.md: Feedback), which [`ask`],
//! [`choose`], [`error_box`] and [`info_box`] show. It is a dialog of its
//! own template and native controls, run by [`run_modal`], so it is light or
//! dark as every other dialog is: a Windows task dialog draws its texts dark
//! blue and black in every visual style, also on a dark ground. A caller
//! gives only texts, and the box decides the rest in one place: it removes
//! each part that has no text, so the heading of a question without a body
//! stands right above the buttons; it makes the buttons, the primary first
//! and Cancel last; it focuses the default button, which `Enter` presses;
//! and it sizes itself to its texts and centres on its owner. `Esc` and the
//! close button mean Cancel.

use super::{
    DialogEnd, DialogMessage, DialogProc, Opened, end, horizontal_units, item, run_modal,
    set_default_button, vertical_units,
};
use crate::core::captions::{
    ButtonIcon, DialogCaptions, DialogItem, Guard, Question, QuestionBody,
};
use crate::core::ids::{ControlId, DialogId};
use crate::core::layout::{Px, Rect, icon};
use crate::win::controls::{Button, GlyphLabel};
use crate::win::gdi::{Font, Icon, TextMeter};
use crate::win::{Hwnd, move_children};
use std::cell::{Cell, RefCell};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Controls::LoadIconWithScaleDown;
use windows::Win32::UI::WindowsAndMessaging::{IDI_ERROR, IDI_INFORMATION, IDI_WARNING, IDOK};
use windows::core::{PCWSTR, s, w};

/// The width, in dialog units, at which sentences wrap. A dialog unit is a
/// quarter of the font's average character, so a line holds about 57 of
/// them.
const WRAP: i32 = 230;

/// Asks `question` in a message box owned by `owner`, with its confirm
/// button and Cancel, the default and the icon as its [`Guard`] says.
/// Returns whether the person chose the confirm button.
pub(crate) fn ask(owner: Hwnd, question: &Question) -> bool {
    let cancel_first = match question.guard {
        Guard::None => false,
        Guard::CancelFirst | Guard::Warning => true,
    };
    MessageBox {
        owner: Some(owner),
        title: &question.title,
        icon: (question.guard == Guard::Warning).then_some(IDI_WARNING),
        heading: &question.instruction,
        body: match &question.body {
            QuestionBody::Text(text) => Body::Text(text),
            QuestionBody::Lines(lines) => Body::Lines(lines),
        },
        footer: question.footer.as_deref(),
        choices: &[question.confirm.as_str()],
        cancel: Some(Cancel {
            caption: &question.cancel,
            is_default: cancel_first,
        }),
        shield: question.elevates,
    }
    .run()
        == Some(0)
}

/// Asks `instruction` in a message box titled `title`, owned by `owner`,
/// with a button for each of `choices`, the first the default, and `cancel`
/// last, as Notepad asks to save. Returns the index of the chosen one.
pub(crate) fn choose(
    owner: Hwnd,
    title: &str,
    instruction: &str,
    choices: &[&str],
    cancel: &str,
) -> Option<usize> {
    MessageBox {
        owner: Some(owner),
        title,
        icon: None,
        heading: instruction,
        body: Body::Text(""),
        footer: None,
        choices,
        cancel: Some(Cancel {
            caption: cancel,
            is_default: false,
        }),
        shield: false,
    }
    .run()
}

/// Shows an error message box. With no owner it blocks only the calling
/// thread, as the panic hook needs (DESIGN.md: window rule 11), and shows
/// light, because light and dark belong to the window's thread.
pub(crate) fn error_box(owner: Option<Hwnd>, text: &str, title: &str) {
    report(owner, title, text, IDI_ERROR);
}

/// Shows a message box that informs, such as the Viewer's Find that found
/// nothing.
pub(crate) fn info_box(owner: Hwnd, text: &str, title: &str) {
    report(Some(owner), title, text, IDI_INFORMATION);
}

/// A message box with `text` beside Windows' icon `icon` and one OK button.
fn report(owner: Option<Hwnd>, title: &str, text: &str, icon: PCWSTR) {
    let ok = windows_ok();
    MessageBox {
        owner,
        title,
        icon: Some(icon),
        heading: "",
        body: Body::Text(text),
        footer: None,
        choices: &[ok.as_str()],
        cancel: None,
        shield: false,
    }
    .run();
}

/// What a message box shows.
struct MessageBox<'a> {
    owner: Option<Hwnd>,
    title: &'a str,
    /// One of Windows' icons, such as `IDI_WARNING`, beside the texts.
    icon: Option<PCWSTR>,
    /// What the box asks, in the larger font; empty for none.
    heading: &'a str,
    body: Body<'a>,
    /// A line under the buttons, beside the small information icon.
    footer: Option<&'a str>,
    /// The buttons before Cancel, the primary first.
    choices: &'a [&'a str],
    cancel: Option<Cancel<'a>>,
    /// The first choice asks Windows for administrator permission, so it
    /// shows the shield.
    shield: bool,
}

enum Body<'a> {
    /// Sentences, which wrap; empty for none.
    Text(&'a str),
    /// Lines of a label and a value, whose values line up.
    Lines(&'a [(String, String)]),
}

/// The Cancel button after the choices.
struct Cancel<'a> {
    caption: &'a str,
    /// Cancel is the default button instead of the first choice, so an
    /// `Enter` pressed without reading chooses nothing.
    is_default: bool,
}

impl MessageBox<'_> {
    /// Shows the box until the person answers. Returns the index of the
    /// chosen choice; `None` for Cancel, `Esc`, the close button and a box
    /// that Windows could not create.
    fn run(&self) -> Option<usize> {
        let showing = Showing {
            message: self,
            chosen: Cell::new(None),
            icons: RefCell::new(Vec::new()),
        };
        let captions = DialogCaptions {
            title: self.title.to_owned(),
            items: Vec::new(),
            glyphs: Vec::new(),
        };
        let owner = self.owner.unwrap_or(Hwnd(HWND::default()));
        match run_modal(owner, DialogId::Message, &captions, &showing) {
            Ok(DialogEnd::Ok) => showing.chosen.get(),
            Ok(DialogEnd::Cancel) | Err(_) => None,
        }
    }

    /// The button that `Enter` presses and the focus starts on.
    fn default_button(&self) -> u16 {
        match &self.cancel {
            Some(Cancel {
                is_default: true, ..
            }) => DialogItem::Cancel.id(),
            _ => choice_id(0),
        }
    }
}

/// The ID of the button of choice `index`.
fn choice_id(index: usize) -> u16 {
    ControlId::MessageChoice.id() + index as u16
}

/// A message box while it is open: what it shows, the choice the person
/// made, and the icons its controls show, which live until it closes.
struct Showing<'a> {
    message: &'a MessageBox<'a>,
    chosen: Cell<Option<usize>>,
    icons: RefCell<Vec<Icon>>,
}

impl DialogProc for Showing<'_> {
    /// Fills the parts that have a text, removes the others and makes the
    /// buttons; [`Showing::buttons_sized`] places them.
    fn init(&self, dialog: Hwnd) -> Opened {
        let message = self.message;
        let dpi = dialog.dpi();
        let font = Font::of(dialog).ok();
        let mut fonts = Vec::new();
        if let Some(heading) = fill(dialog, ControlId::MessageHeading, message.heading)
            && let Some(larger) = font.as_ref().and_then(|font| font.instruction().ok())
        {
            heading.set_font(&larger);
            fonts.push(larger);
        }
        let body = match message.body {
            Body::Text(text) => text.to_owned(),
            Body::Lines(lines) => aligned(font.as_ref(), lines),
        };
        fill(dialog, ControlId::MessageBody, &body);
        let footer = fill(
            dialog,
            ControlId::MessageFooter,
            message.footer.unwrap_or_default(),
        );
        if footer.is_none()
            && let Some(divider) = item(dialog, ControlId::Divider.id())
        {
            divider.destroy();
        }
        self.show_icon(
            dialog,
            ControlId::MessageIcon,
            message.icon,
            icon::LARGE.to_px(dpi),
        );
        self.show_icon(
            dialog,
            ControlId::MessageFooterIcon,
            footer.map(|_| IDI_INFORMATION),
            icon::SMALL.to_px(dpi),
        );
        let captions = (message.choices.iter().enumerate())
            .map(|(index, caption)| (choice_id(index), *caption))
            .chain(
                (message.cancel.as_ref()).map(|cancel| (DialogItem::Cancel.id(), cancel.caption)),
            );
        for (id, caption) in captions {
            let Ok(button) = Button::create(dialog, id) else {
                continue;
            };
            button.hwnd().set_text(caption);
            if let Some(font) = &font {
                button.hwnd().set_font(font);
            }
        }
        self.show_shield(dialog);
        let focus = message.default_button();
        set_default_button(dialog, focus);
        fonts.extend(font);
        Opened { focus, fonts }
    }

    fn message(&self, dialog: Hwnd, message: DialogMessage) -> bool {
        let DialogMessage::Command { id } = message else {
            return false;
        };
        let Some(index) = (id.checked_sub(ControlId::MessageChoice.id()))
            .map(usize::from)
            .filter(|index| *index < self.message.choices.len())
        else {
            return false;
        };
        self.chosen.set(Some(index));
        end(dialog, DialogEnd::Ok);
        true
    }

    fn colors_changed(&self, dialog: Hwnd) {
        self.show_shield(dialog);
    }

    fn later_captions(&self) -> Vec<(String, bool)> {
        match self.message.choices.first() {
            Some(first) if self.message.shield => vec![((*first).to_owned(), true)],
            _ => Vec::new(),
        }
    }

    /// Places the parts in a column beside the icon, the buttons, `width`
    /// wide, against the right edge under them, and the footer under a
    /// divider below; then sizes the box to them and centres it on its
    /// owner. Sentences wrap at [`WRAP`]; label and value lines and the
    /// footer keep one line up to the width of the owner's monitor.
    fn buttons_sized(&self, dialog: Hwnd, width: Px) {
        let Ok(font) = Font::of(dialog) else {
            return;
        };
        let meter = TextMeter::new(&font);
        let dpi = dialog.dpi();
        let across = |units| horizontal_units(dialog, units);
        let down = |units| vertical_units(dialog, units);
        let (margin, top, related, group) = (across(7), down(7), down(4), down(7));
        let (icon_side, small, small_gap) = (
            icon::LARGE.to_px(dpi),
            icon::SMALL.to_px(dpi),
            icon::GAP.to_px(dpi),
        );
        let part = |id: ControlId| item(dialog, id.id());
        let icon = part(ControlId::MessageIcon);
        let heading = part(ControlId::MessageHeading);
        let heading_font = heading.and_then(|heading| Font::of(heading).ok());
        let heading_meter = heading_font.as_ref().map(TextMeter::new);
        let footer = part(ControlId::MessageFooter);
        let message = self.message;
        let buttons: Vec<Hwnd> = (0..message.choices.len())
            .map(choice_id)
            .chain(message.cancel.as_ref().map(|_| DialogItem::Cancel.id()))
            .filter_map(|id| item(dialog, id))
            .collect();
        let body = part(ControlId::MessageBody);
        let texts: Vec<(Hwnd, &TextMeter)> = [
            heading.zip(heading_meter.as_ref()),
            body.map(|body| (body, &meter)),
        ]
        .into_iter()
        .flatten()
        .collect();

        let indent = icon.map_or(Px(0), |_| icon_side + across(7));
        let gap = across(4);
        let count = i32::try_from(buttons.len()).unwrap_or(0);
        let row = Px(width.0 * count + gap.0 * (count - 1).max(0));
        let wrap = across(WRAP);
        let heading_width = heading
            .zip(heading_meter.as_ref())
            .map_or(Px(0), |(heading, meter)| {
                widest_line(meter, &heading.text()).min(wrap)
            });
        let body_width = body.map_or(Px(0), |body| {
            let widest = widest_line(&meter, &body.text());
            match message.body {
                Body::Text(_) => widest.min(wrap),
                Body::Lines(_) => widest,
            }
        });
        let footer_width = footer.map_or(Px(0), |footer| {
            small + small_gap + widest_line(&meter, &footer.text())
        });
        let owner = message.owner.unwrap_or(dialog);
        let area = owner.work_area();
        let outer = dialog.screen_rect();
        let client = dialog.client_size();
        let frame = (outer.width - client.width, outer.height - client.height);
        let needed = (indent + heading_width.max(body_width))
            .max(footer_width)
            .max(row);
        let content = if area.width > Px(0) {
            needed.min(area.width - frame.0 - margin - margin)
        } else {
            needed
        };

        let mut moves = Vec::new();
        let mut y = top;
        for (index, (control, meter)) in texts.iter().enumerate() {
            if index > 0 {
                y = y + related;
            }
            let width = content - indent;
            let height = meter.wrapped_height(&control.text(), width);
            moves.push((
                *control,
                Rect {
                    x: margin + indent,
                    y,
                    width,
                    height,
                },
            ));
            y = y + height;
        }
        if let Some(icon) = icon {
            moves.push((
                icon,
                Rect {
                    x: margin,
                    y: top,
                    width: icon_side,
                    height: icon_side,
                },
            ));
            y = y.max(top + icon_side);
        }
        y = y + group;
        let height = down(14);
        let mut x = margin + content - row;
        for &button in &buttons {
            moves.push((
                button,
                Rect {
                    x,
                    y,
                    width,
                    height,
                },
            ));
            x = x + width + gap;
        }
        y = y + height;
        if let Some(footer) = footer {
            y = y + group;
            if let Some(divider) = part(ControlId::Divider) {
                moves.push((
                    divider,
                    Rect {
                        x: margin,
                        y,
                        width: content,
                        height: Px(1),
                    },
                ));
            }
            y = y + Px(1) + group;
            let width = content - small - small_gap;
            let height = meter.wrapped_height(&footer.text(), width);
            if let Some(footer_icon) = part(ControlId::MessageFooterIcon) {
                moves.push((
                    footer_icon,
                    Rect {
                        x: margin,
                        y,
                        width: small,
                        height: small,
                    },
                ));
            }
            moves.push((
                footer,
                Rect {
                    x: margin + small + small_gap,
                    y,
                    width,
                    height,
                },
            ));
            y = y + height.max(small);
        }
        move_children(&moves);

        let width = content + margin + margin + frame.0;
        let height = y + top + frame.1;
        let around = message.owner.map_or(area, Hwnd::screen_rect);
        let centred = |start: Px, length: Px, size: Px, (low, high): (Px, Px)| {
            let start = start + Px((length.0 - size.0) / 2);
            if high > low {
                start.min(high - size).max(low)
            } else {
                start
            }
        };
        dialog.set_rect(Rect {
            x: centred(around.x, around.width, width, (area.x, area.right())),
            y: centred(around.y, around.height, height, (area.y, area.bottom())),
            width,
            height,
        });
    }
}

impl Showing<'_> {
    /// Gives the first choice the administrator shield, when it asks Windows
    /// for permission.
    fn show_shield(&self, dialog: Hwnd) {
        if self.message.shield
            && let Some(button) = Button::of_dialog(dialog, choice_id(0))
        {
            button.set_icon(Some(ButtonIcon::Shield));
        }
    }

    /// Shows Windows' icon `name`, `side` pixels square, in the static
    /// control `id`, or removes the control for `None`, so it takes no room.
    fn show_icon(&self, dialog: Hwnd, id: ControlId, name: Option<PCWSTR>, side: Px) {
        let Some(label) = GlyphLabel::of_dialog(dialog, id.id()) else {
            return;
        };
        let icon = name.and_then(|name| {
            // SAFETY: plain values; `name` is one of Windows' own icons,
            // which needs no module, and the icon it gives is the caller's
            // to destroy.
            let icon = unsafe { LoadIconWithScaleDown(None, name, side.0, side.0) };
            icon.ok().map(Icon)
        });
        match icon {
            Some(icon) => {
                label.show_icon(Some(&icon));
                self.icons.borrow_mut().push(icon);
            }
            None => label.hwnd().destroy(),
        }
    }
}

/// Gives the control `id` of `dialog` `text`, or removes the control when
/// `text` is empty, so a part with nothing in it takes no room.
fn fill(dialog: Hwnd, id: ControlId, text: &str) -> Option<Hwnd> {
    let control = item(dialog, id.id())?;
    if text.is_empty() {
        control.destroy();
        return None;
    }
    control.set_text(text);
    Some(control)
}

/// The width of the widest line of `text` in `meter`'s font, with `&`
/// drawn as itself, as the box's texts show it.
fn widest_line(meter: &TextMeter, text: &str) -> Px {
    (text.lines())
        .map(|line| meter.plain_width(line))
        .max()
        .unwrap_or_default()
}

/// `lines` of labels and values as one text, with spaces after each shorter
/// label, so the values start within half a space of each other in `font`,
/// which is proportional; with one space when the font is not known.
fn aligned(font: Option<&Font>, lines: &[(String, String)]) -> String {
    let Some(font) = font else {
        return lines
            .iter()
            .map(|(label, value)| format!("{label} {value}"))
            .collect::<Vec<_>>()
            .join("\n");
    };
    let meter = TextMeter::new(font);
    // Measured between letters, because a line's width leaves out a
    // trailing space.
    let space = (meter.plain_width("x x").0 - meter.plain_width("xx").0).max(1);
    let widths: Vec<i32> = lines
        .iter()
        .map(|(label, _)| meter.plain_width(label).0)
        .collect();
    let widest = widths.iter().copied().max().unwrap_or(0);
    lines
        .iter()
        .zip(widths)
        .map(|((label, value), width)| {
            let spaces = 1 + ((widest - width + space / 2) / space).max(0) as usize;
            format!("{label}{}{value}", " ".repeat(spaces))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Windows' caption of the OK button in the Windows display language, as a
/// Windows message box shows it, because an error box can show before the
/// window has its strings, as at start and from the panic hook; "OK" when
/// `user32.dll` does not give it.
fn windows_ok() -> String {
    const OK: &str = "OK";
    // SAFETY: user32.dll stays loaded while a process with windows runs.
    // `MB_GetString` takes a button's ID less one and returns a
    // NUL-terminated string that user32.dll keeps, or null.
    unsafe {
        let Ok(user32) = GetModuleHandleW(w!("user32.dll")) else {
            return OK.to_owned();
        };
        let Some(address) = GetProcAddress(user32, s!("MB_GetString")) else {
            return OK.to_owned();
        };
        let get = std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            unsafe extern "system" fn(u32) -> PCWSTR,
        >(address);
        let text = get((IDOK.0 - 1) as u32);
        if text.is_null() {
            return OK.to_owned();
        }
        text.to_string().unwrap_or_else(|_| OK.to_owned())
    }
}
