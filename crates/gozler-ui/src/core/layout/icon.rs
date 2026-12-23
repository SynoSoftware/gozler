//! The sizes of the icons in Gozler's windows and the space after one, each
//! named for what it is, so an icon of one kind is as large in every window.

use super::Dip;

/// As tall as the text: the height of Windows' message font at its default
/// text size. The size of every icon that Gozler draws beside one line of
/// text (DESIGN.md: Look).
pub(crate) const TEXT_HEIGHT: Dip = Dip(12);
/// Windows' small icon. The size of an icon that stands without text, and of
/// the icons that Windows supplies for one line of text.
pub(crate) const SMALL: Dip = Dip(16);
/// Windows' large icon, about as tall as two lines of text, which it stands
/// before.
pub(crate) const LARGE: Dip = Dip(32);
/// Between an icon and the text after it, as Windows' status bar leaves it.
pub(crate) const GAP: Dip = Dip(4);
