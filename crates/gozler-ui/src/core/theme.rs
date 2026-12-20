//! Light or dark (DESIGN.md: Look): the person's choice, what Windows says,
//! and the one rule that decides from both whether the window is dark.
//! `win::dark` reads Windows' facts and draws the result.

use serde::{Deserialize, Serialize};

/// The person's choice on Settings > General's Theme box, which `ui.json`
/// saves as `theme`. The Dark mode command sets Light or Dark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Theme {
    /// As Windows' app mode says.
    #[default]
    Windows,
    Light,
    Dark,
}

impl Theme {
    /// The choices of the Theme box, in its order.
    pub(crate) const ALL: [Theme; 3] = [Theme::Windows, Theme::Light, Theme::Dark];

    /// The catalogue key of its name in the Theme box.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Theme::Windows => "settings_general.windows_default",
            Theme::Light => "settings_general.light",
            Theme::Dark => "settings_general.dark",
        }
    }
}

/// What Windows says about dark mode now. Independent facts, because each
/// changes on its own: the visual style, high contrast and the app mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SystemTheme {
    /// Windows has dark controls: `uxtheme.dll`'s dark mode functions and a
    /// dark visual style, whole or with gaps that `win::dark` fills.
    pub(crate) dark_controls: bool,
    pub(crate) high_contrast: bool,
    /// Windows' app mode is dark.
    pub(crate) apps_dark: bool,
}

impl SystemTheme {
    /// Whether the window can be dark at all. In high contrast the system
    /// colours win, as in Windows' own programs, and without the dark
    /// controls a dark window would show light controls on a dark ground.
    pub(crate) fn allows_dark(self) -> bool {
        self.dark_controls && !self.high_contrast
    }

    /// Whether the window is dark with the choice `theme`.
    pub(crate) fn is_dark(self, theme: Theme) -> bool {
        self.allows_dark()
            && match theme {
                Theme::Windows => self.apps_dark,
                Theme::Light => false,
                Theme::Dark => true,
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Dark choice must not show dark colours in high contrast or on a
    /// Windows without the dark controls, where text would become
    /// unreadable; Windows' choice follows the app mode.
    #[test]
    fn dark_shows_only_where_windows_can_draw_it() {
        let system = |dark_controls, high_contrast, apps_dark| SystemTheme {
            dark_controls,
            high_contrast,
            apps_dark,
        };
        assert!(system(true, false, false).is_dark(Theme::Dark));
        assert!(!system(true, true, true).is_dark(Theme::Dark));
        assert!(!system(false, false, true).is_dark(Theme::Dark));
        assert!(system(true, false, true).is_dark(Theme::Windows));
        assert!(!system(true, false, false).is_dark(Theme::Windows));
        assert!(!system(true, false, true).is_dark(Theme::Light));
    }
}
