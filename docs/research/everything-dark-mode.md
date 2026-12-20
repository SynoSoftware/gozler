# Dark mode in Everything 1.5

**Result.** Everything uses the undocumented dark-mode functions of
`uxtheme.dll` only for the parts that Windows draws: the title bar, the
Windows scroll bars, the results list's theme and the context menus.
Everything paints every other part itself, from one of two colour tables,
light or dark. It solves the white menu bar by not having a Windows menu bar
at all: its menu bar is a window class of its own, `EVERYTHING_MENUBAR`.

Part 2 turns this into a specification for gozler's `win::dark` module.

## Source and method

- **Target:** `C:\Program Files\Everything\Everything.exe`, x64, 5,146,280
  bytes, dated 2026-10-14, SHA-256
  `4c994da9c376ce264fb4f0b8a46d76abad3ce160d0cb8aa85883867ebc725fd4`.
- **Strings:** ASCII and UTF-16 strings of the file, with their offsets.
- **Code:** a byte scan for the instructions that load those strings, then
  Ghidra 12.1.4 (headless, decompiler parameter ID off) to decompile the
  functions that hold them, their callers, and the import tables.
- **Settings:** the owner's `%APPDATA%\Everything\Everything.ini`.
- **Not done:** Everything was not run. Nothing below was observed at run
  time. Function names below are Ghidra's addresses; the program has no
  symbols. A statement marked *inferred* follows from the code's shape, not
  from a name or a decompiled line.

## Part 1. How Everything does it

### What the person can choose

- **Menu:** View > Theme, with "Use the system default theme.", Standard
  ("Use the standard theme.") and Dark ("Use the dark theme.").
- **Settings:** a Theme box, "Choose between a dark and standard theme."
- **Command line:** `-dark-theme` and `-standard-theme`.
- **`Everything.ini`:**
  - `theme=0|1|2`: system, standard, dark. Each window keeps its own value
    (byte `+0x8ac` of the window object), so two windows can differ.
  - `allow_dark_mode`: a policy switch. When it is off, Everything never asks
    Windows for dark mode (*inferred*: the name, and its global is the first
    test in the support check below).
  - About 50 pairs `<part>_color` and `<part>_dark_color` for the parts
    Everything paints: `scrollbar_thumb_dark_color`, `menu_bottom_dark_color`,
    `header_divider_dark_color`, `tooltip_background_dark_color` and so on.
  - The results list's colours per state, twice: `normal_foreground_color`,
    `selected_background_color`, ... and the same keys with a `dark_` prefix:
    `dark_normal_foreground_color`, ... (158 lines of the owner's file start
    with `dark_`).
  - The accent per item, twice: `accent`, `accent_color`, `dark_accent`,
    `dark_accent_color`.
  - An empty colour means "the default". The owner's file has every colour
    empty.
  - Per-part switches between Windows' visual style and Everything's own
    drawing: `header_theme`, `menu_theme`, `scrollbar_theme`,
    `statusbar_theme`, `tooltip_theme`, `explorer_theme`, `visual_styles`,
    `fix_white_flash`. Only `scrollbar_theme` and `explorer_theme` were
    traced (below).

### Loading the functions (`FUN_1401b6570`, at start)

Everything links none of the dark-mode functions. At start it loads the DLLs
by name and fills function pointers from tables. A missing function leaves
its pointer null.

| DLL | Function | How it is found | Pointer |
| --- | --- | --- | --- |
| `uxtheme.dll` | `AllowDarkModeForWindow` | ordinal 133 | `DAT_1404d4f20` |
| `uxtheme.dll` | `SetPreferredAppMode` (`AllowDarkModeForApp` on 1809) | ordinal 135 | `DAT_1404d4f28` |
| `uxtheme.dll` | `FlushMenuThemes` | ordinal 136 | `DAT_1404d4f38` |
| `uxtheme.dll` | `SetWindowTheme` and 11 other documented functions | name | `PTR_FUN_1404a1d60`, ... |
| `user32.dll` | `SetWindowCompositionAttribute` | name | `DAT_1404d4f30` |
| `dwmapi.dll` | `DwmSetWindowAttribute` | name | `DAT_1404d4f40` |

Everything does not use ordinal 132 (`ShouldAppsUseDarkMode`) or 104
(`RefreshImmersiveColorPolicyState`). It reads the registry instead.
`DwmSetWindowAttribute` is used only for the corner preference (attribute 33,
`DWMWA_WINDOW_CORNER_PREFERENCE`, `FUN_140246ce0`), never for
`DWMWA_USE_IMMERSIVE_DARK_MODE`.

### Is dark mode supported? (`FUN_1401c90f0`)

All of these must hold:

1. `allow_dark_mode` is on.
2. Windows major version is 10 or more, and the build is 17763 (1809) or
   later.
3. The pointers for ordinals 133 and 135 and for
   `SetWindowCompositionAttribute` are not null.

When the check fails, the system choice resolves to light. An explicit Dark
choice still gives dark colours in every part Everything paints. Only the
parts Windows draws stay light, and Everything then paints its own scroll
bars instead of the Windows ones (`FUN_140237e30`, below).

### Light or dark for one window (`FUN_140230840`, `FUN_1402308d0`)

- Theme 1 is light, theme 2 is dark.
- Theme 0 (system) is cached in the window object (`+0x8b0`). When the cache
  is empty, Everything computes it once: supported, and
  `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Themes\Personalize`
  `AppsUseLightTheme` reads 0. The debug log then says `theme not cached`.
- Every drawing decision asks `FUN_1402308d0` ("is this window dark?"). It
  has 52 callers.

### Applying the theme to a window (`FUN_140231f50`)

The log says `dark mode changed %d`. When dark mode is supported:

1. **The process:** `SetPreferredAppMode(1)` (allow dark) for dark, `(0)`
   for light. This turns the context menus and other popups that Windows
   draws dark.
2. **The window:** `AllowDarkModeForWindow(hwnd, TRUE/FALSE)`.
3. **The title bar:** on build 18362 (1903) or later,
   `SetWindowCompositionAttribute(hwnd, {26 = WCA_USEDARKMODECOLORS, &BOOL, 4})`.
   On 17763 to 18361, `SetPropW(hwnd, L"UseImmersiveDarkModeColors", TRUE/FALSE)`.
4. **The frame redraw:** it removes the style bits `0x00C40000`
   (`WS_CAPTION | WS_THICKFRAME`), sets the style back, and calls a helper
   that refreshes the frame (*inferred*: `SetWindowPos` with
   `SWP_FRAMECHANGED`). Without this the title bar keeps its old colour until
   the next activation.
5. **The results list:** `SetWindowTheme(child, theme, NULL)`, where theme is
   `L"DarkMode_Explorer"` for dark, `L"Explorer"` for light, or `L""` when
   `explorer_theme` is off. This darkens the Windows scroll bars and the
   selection of that control. The child is at `+0x530` of the window
   object; its class was not identified.
6. **The other parts:** four child parts are told to refresh, two tooltip
   windows (`+0x310`, `+0xb10`) are destroyed so that they are created again
   in the new theme, and the layout, fonts and brushes are rebuilt.
7. **The menus:** on build 18362 or later, `FlushMenuThemes()`.
8. It records the applied value in `+0x8b4`.

Whether or not dark mode is supported, steps 6 and 8 run, so the painted
parts always follow the theme.

When a window is created dark, Everything applies light first and then dark
(`FUN_1402085e0`). The reason is not in the code; *inferred*: the first
change from the window's initial state makes Windows repaint the frame.

Popups created later check the theme themselves: the word-completion list
(`FUN_14026cac0`) and the drop-down list (`FUN_1403263e0`) call
`SetWindowTheme(popup, L"DarkMode_Explorer", NULL)` when the window is dark
and dark mode is supported.

### Following Windows

- **`WM_SETTINGCHANGE`** (main window procedure `FUN_14020aec0`, log
  `setting changed %p %p`): Everything empties the cache for every setting
  change, without testing for `"ImmersiveColorSet"` (that string is not in
  the file). It then calls the theme setter, which applies the theme again
  only when the resolved value differs from the applied one (`+0x8b4`). So a
  switch of Windows' app mode reaches the window at once, and other setting
  changes cost one registry read.
- A second case in the same procedure also empties the cache and applies the
  theme. Its message number was not identified.
- **Commands:** View > Theme sets 0, 1 or 2 (commands `0x9d0e` to `0x9d10`).
  A toggle command (`0x9cd1`) swaps standard and dark. The Settings dialog
  applies its value to every window (`FUN_14021f5c0`).
- When the value changes between light and dark, the setter also rebuilds
  the resources that depend on it (`FUN_140230740`).

### Colours

- **Two tables.** The light table (`DAT_1404ec200`) and the dark table
  (`DAT_1404ec480`) each hold the results list's state colours.
  `FUN_140235080(window, index)` returns the colour for an index from the
  table that matches the window's theme. The settings writer saves both
  tables (`FUN_140011330`); the dark one is the `dark_`-prefixed keys.
- **Selection.** Light uses `GetSysColor(COLOR_HIGHLIGHT)` and
  `COLOR_HIGHLIGHTTEXT`. Dark calls two other functions instead
  (`FUN_140235510`, `FUN_140235540`); *inferred*: they derive the colours
  from the accent below.
- **Accent** (`FUN_1400198c0`): the item's `accent_color` or
  `dark_accent_color` when set. Otherwise `HKCU\Software\Microsoft\Windows\DWM`
  `AccentColor` (low 24 bits). Otherwise `COLOR_HIGHLIGHT`; in dark mode, if
  that colour is nearly black (R² + G² + B² < 3,072), `RGB(0, 128, 255)`.
- **Edit controls.** At least one control's procedure answers `WM_CTLCOLOR*`
  with `SetTextColor` from the palette, `SetBkColor`, and a cached brush
  (`FUN_140344090`).

### Who draws each part

| Part | Drawn by | Dark mode comes from |
| --- | --- | --- |
| Title bar and frame | Windows | `WCA_USEDARKMODECOLORS` or the `UseImmersiveDarkModeColors` property |
| Context menus, system menu | Windows | `SetPreferredAppMode`, `FlushMenuThemes` |
| Results list scroll bars, popup list scroll bars | Windows | `DarkMode_Explorer` |
| Menu bar | Everything (`EVERYTHING_MENUBAR`) | the dark colours |
| Toolbar | Everything (`EVERYTHING_TOOLBAR`) | the dark colours |
| Column header | Everything (`header_*_dark_color`) | the dark colours |
| Status bar, tabs, pane bars, find bar, dividers | Everything (`EVERYTHING_PANEBAR`, `EVERYTHING_FINDBAR`, `EVERYTHING_DIVIDER`, ...) | the dark colours |
| Tooltips | Everything (`tooltip_*_dark_color`) | the dark colours |
| Scroll bars when dark mode is not supported, or when `scrollbar_theme` says so | Everything (`EVERYTHING_SCROLLBAR`) | the dark colours |

The scroll bar rule (`FUN_140237e30`): Everything paints its own scroll bars
when `scrollbar_theme` is 1, when a custom scroll bar colour is set, or when
the window is dark and dark mode is not supported. With `scrollbar_theme` 2
it never does. (*Inferred*: the global `DAT_1404eee08` is `scrollbar_theme`;
its values match the setting's 0, 1 and 2.)

### Open questions

- The class of the results list child (`+0x530`) and whether it is a list
  view.
- The second message that empties the theme cache.
- The default dark colours: the tables are filled at run time, and the code
  that fills them was not decompiled.
- What `fix_white_flash`, `visual_styles` and the other `*_theme` switches
  do.
- Ghidra could not decompile the main window procedure (`FUN_14020aec0`); its
  two theme cases were read from the assembly.

## Part 2. Design of gozler's `win::dark`

**Result.** Windows draws almost all of a dark gozler. The owner's Windows
(build 26300) has a dark visual style for every common control that gozler
uses except two, and those two are replaced by an edit box. Every colour
that gozler chooses itself already comes from one function, so one palette
makes them dark. gozler paints one new surface: the colours of Windows' menu
bar, which stays Windows' bar, only while dark (the owner chose option 1).
One command flips light and dark at once in every window of the
process. A button, a menu item and a key run that command.

This part replaces the first draft, which accepted a light menu bar, toolbar
and status bar.

### What the owner asked for

1. Full dark mode. While dark mode is on, every window, dialog, page, popup
   and control that gozler-ui shows is dark. No white surface.
2. One button flips light and dark at any time, while the window is open,
   with no restart.

### What the owner decided

| # | Decision | Owner's answer (2026-12-01) |
| --- | --- | --- |
| D1 | Reverse "No dark mode" in `docs/DESIGN.md` | Approved. `docs/DESIGN.md` now says "Dark mode is full and flips at once" |
| D2 | May gozler paint the menu bar? | Approved: option 1, paint only while dark. Windows' bar stays, and gozler answers two paint messages for it while dark; in light mode and high contrast Windows draws the bar. Options 2 (paint in light and in dark) and 3 (a bar that gozler writes whole) were not chosen. See "Permission request 1" |
| D3 | May gozler paint the status bar's part texts, only if Windows' dark status bar shows dark text? | Approved: the owner wants true light and dark mode. Still used only if a build shows dark text. See "Permission request 2" |
| D4 | What does a Windows build without the `DarkMode_DarkTheme` visual style show? | Replaced on 2026-12-19: dark, with the gaps painted. See "Older Windows builds" |
| D5 | May the two date pickers and the hot key control become edit boxes, in light and in dark? | Left to the design: yes, as "Controls that have no dark form" says |

### Evidence on the owner's machine

`C:\Windows\Resources\Themes\aero\aero.msstyles` (1,859,728 bytes, dated
2026-08-09, Windows 10.0.26300.9974) was read for the UTF-16 strings that
hold `Dark`. It was not run. A visual style class there is named
`<application>::<class>`, and `SetWindowTheme(control, L"<application>", NULL)`
selects it.

- **`DarkMode_DarkTheme`** has `Button`, `Combobox`, `Edit`, `Header`,
  `Link`, `ListView`, `Listbox`, `Progress`, `Rebar`, `ScrollBar`, `Spin`,
  `Static`, `Status`, `Tab`, `TaskDialog`, `Toolbar`, `Tooltip` and
  `TreeView`. This is the family that makes a dark status bar, a dark
  toolbar and dark check boxes possible without painting.
- **`DarkMode_Explorer`** has `Button`, `Edit`, `ItemsView`, `ListView`,
  `Progress`, `ScrollBar`, `Spin`, `TaskDialog`, `Tooltip` and `TreeView`.
  It is the dark form of the "Explorer" style that four of gozler's lists
  and trees ask for.
- **Others:** `DarkMode_CFD` (`Combobox`, `Edit`), `DarkMode_ItemsView`
  (`Header`, `ListView`), `DarkMode::Menu`, `DarkMode::Toolbar`.
- **Missing:** the file has `DatePicker` and `MonthCal` only in their light
  form. It has no class for the hot key control, which has no visual style.

This part does not know the first Windows build that has
`DarkMode_DarkTheme`, so the support test below asks the visual style, not
the build number.

**A probe of the theme data.** A second review asked `uxtheme.dll` on the
same machine for the classes' colours, read-only, from a script
(`OpenThemeData`, `GetThemeColor`, `IsThemePartDefined`, and
`DrawThemeBackground` into a memory bitmap). No control was shown. The probe
tells what the visual style holds. It does not tell whether each control
uses it; the header is known not to use its text colour (below).

| Class | What the probe found |
| --- | --- |
| The support test | `GetThemeColor` for a check box's text gives `#ffffff` for `DarkMode_DarkTheme::Button`, and fails for plain `Button` and for a family that does not exist. So the test works |
| `DarkMode_DarkTheme::Button` | check box, radio button, group box and push button text `#ffffff` |
| `DarkMode_DarkTheme::Status` | bar `#3b3b3b`, a part `#2c2c2c`, text `#ffffff` |
| `DarkMode_DarkTheme::Toolbar` | ground `#383838`, text `#ffffff` |
| `DarkMode_DarkTheme::Header` | ground `#2c2c2c`, text `#ffffff` |
| `DarkMode_DarkTheme` grounds | `Static` `#2c2c2c`, `ListView` `#202020`, `TreeView` and `Listbox` `#262626`, `Edit` `#2d2d2d` |
| `DarkMode_DarkTheme::ListView` | defines the list item part (`LVP_LISTITEM`), which the plain `ListView` class does not |
| `TaskDialog` | `DarkMode_DarkTheme`: a light secondary panel `#f0f0f0`, black content text on `#262626`, a dark blue main instruction `#003399`. `DarkMode_Explorer`: panel `#202020`, white text on `#191919`, main instruction `#99ebff` |
| `Link` | hyperlink text `#4465a2` in every family: dark blue on a dark ground |
| `DarkMode::Menu` | a dark popup menu; bar ground `#ffffff` and bar item text `#000000`. `DarkMode_DarkTheme` has no `Menu` class. So Windows has no dark menu bar on build 26300 |
| Combo box, edit box, progress bar, scroll bar, tooltip, tree view | each has dark parts |
| Date picker | no dark class |

### The command and the button

One command, Dark mode, flips the window between light and dark. It is a row
of `core::commands`, so the menu item, the button and the key call one
implementation, and the person gives it a key on Settings > Keyboard. It has
no default key.

- **The button** is an icon-only button at the right end of the main window's
  status bar, beside Show inspector. That place shows in Search and in
  Commander mode. It is a toolbar button, as Show inspector is
  (`Controls::apply_glyphs`, `app/main_window.rs` lines 293 to 295), so
  Windows draws its hover and pressed looks. Its glyph is `QuietHours`
  (U+E708, a moon; `docs/segoe-icons.tsv` line 15). It shows checked while
  the window is dark (`Toolbar::set_checked`, `win/toolbar.rs` line 243). Its
  tooltip and its accessible name are "Dark mode". This follows
  `buttons.md`: an icon-only button has no fill and no colour at rest, and
  has a tooltip and an accessible name.
- **The menu item** is View > Dark mode, with the same glyph and a check
  mark while the window is dark.
- **Settings > General** has a Theme box with three values: Windows, Light
  and Dark. Windows means "as Windows' app mode says". The page applies it
  on OK or Apply, as it applies Show icons.
- **`ui.json`** holds the choice as `theme`: `"windows"`, `"light"` or
  `"dark"`, in `core::settings` beside `show_icons` (`core/settings.rs`
  lines 71 to 73). A missing or unknown value reads as `"windows"`, the way
  the neighbouring fields read (`or_default`).
- **What the command does:** it sets the choice to the opposite of what the
  window shows now, Light or Dark, and saves it. The Theme box is the way
  back to Windows.
- **Where dark mode cannot show** (see "When dark mode shows"), the button
  and the menu item are unavailable, not hidden, and the button's tooltip
  says why.
- The texts follow `docs/WRITING.md` and go into all four catalogues
  (`en.json`, `es.json`, `nl.json`, `tr.json`).

### When dark mode shows

`core` holds the rule as one function without Win32 types, so its test runs
on Ubuntu: the window is dark when all of these hold.

1. The choice is Dark, or the choice is Windows and Windows' app mode is
   dark.
2. Dark mode is supported (below).
3. High contrast is off. In high contrast the system colours and the plain
   visual style win, as they do in Windows' own programs
   (`win::gdi::high_contrast`, `win/gdi.rs` lines 972 to 987).

**Supported** means all of these. `win::dark` tests them at start, and again
when the visual style changes (`WM_THEMECHANGED`), because the test fails
against a high contrast style: a window that starts in high contrast must be
able to turn dark when high contrast ends.

- `uxtheme.dll` exports ordinals 133, 135 and 136 (Part 1).
- The visual style has `DarkMode_DarkTheme`. The test: open the theme class
  `DarkMode_DarkTheme::Button` and read the text colour of a check box
  (`GetThemeColor`, `BP_CHECKBOX`, `TMT_TEXTCOLOR`). A light colour means
  the family is there. A plain `OpenThemeData` test is not enough, because
  Windows answers a missing application name with the light class.

**Windows' app mode** is `AppsUseLightTheme` under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`, the key
that `win::about::transparency` already reads (`win/about.rs` lines 606 to
622).

- At start it is read before the main window is created, beside
  `win::controls::initialize()` (`app/mod.rs` line 228), where `ui.json`
  is already loaded. So the first window is created dark and never shows
  light first. This one read runs on the window's thread, although
  `transparency` takes `&OffThread`: no window exists yet, so no window can
  wait, and the thread has just read `ui.json` from the disk. Both reads
  call one function of `win::dark`.
- Later, `WM_SETTINGCHANGE` with the area `ImmersiveColorSet` reads it again
  through `app::work`, as the transparency read runs
  (`app/work/settings.rs` line 31), and flips the window when the answer
  changed. `win::window::decode` reads only the area `intl` today
  (`win/window.rs` lines 1171 to 1177).

**Every entry point runs one function,** step 1 of "A flip, step by step":
compute "dark now", and stop when it did not change. The entry points are
the command, the Theme box, the `ImmersiveColorSet` answer, and a real
`WM_SYSCOLORCHANGE` or `WM_THEMECHANGED` from Windows, which is how high
contrast turns on and off. The flip sends `WM_SYSCOLORCHANGE` to gozler's
own windows (step 4). That copy also reaches the function, finds nothing
changed and stops, so it cannot loop.

`win::dark` keeps the result, "dark now", in one cell of the window's thread,
as `win::gdi` keeps `ICONS_SHOWN` (`win/gdi.rs` lines 221 to 228). Every
paint reads it, so it cannot be computed each time.

### One palette

Almost every colour that gozler chooses comes from `GetSysColor` through
three places. In dark mode each of them asks `win::dark` instead, and gets
the dark colour for the same system colour index. Light mode and high
contrast keep `GetSysColor`, so they do not change by one pixel. The menu
bar is Windows' own in light mode, because the owner chose option 1 of
"Permission request 1".

| Place | File and lines | Dark mode |
| --- | --- | --- |
| `system_color` | `win/gdi.rs` 329 to 332 | returns the palette's colour. Its 27 calls need no change: the glyph icons of buttons, toolbars, lists, menus and the status bar, the Viewer's area, the compare marks |
| `StaticColors::on` and `StaticColors::divider` | `win/gdi.rs` 920 to 937 | take the colour and the brush from the palette. They answer `WM_CTLCOLORSTATIC` and `WM_CTLCOLOREDIT` for the main window (`app/main_window.rs` lines 5864 and 5937 to 5949) |
| The class brush | `win/window.rs` 296 to 302, `win/pane.rs` 34, `win/viewer.rs` 74 | a system colour index today. "Dark now" is known before `register_class` runs (`app/mod.rs` lines 228 to 243), so a class is registered with the palette's brush. After that one rule keeps it right: `theme(window)` sets the brush with `SetClassLongPtrW(GCLP_HBRBACKGROUND)` when the window's class is one that gozler registered and its brush differs from the palette's, and `control` does the same for a child window of such a class, as the filter pane is. That call needs a window of the class, so a flip cannot reach a class with no open window, such as the Viewer's (`app/viewer.rs` line 49), the compare window's (`app/compare.rs` line 56) and the File operations window's (`app/file_operations.rs` line 40); the next window of that class corrects the brush when it is created, before it is shown. `theme` never sets the brush of a dialog or a task dialog, whose class is Windows' shared dialog class; a dialog's ground comes from `WM_CTLCOLORDLG`. Windows erases with the brush; gozler paints nothing for it |

Four places call `GetSysColor` or `GetSysColorBrush` directly, and change to
the palette: `StaticColors::on` (`win/gdi.rs` lines 933 to 935),
`CustomDraw::text_colour` (`win/notify.rs` line 825), About's `Palette::read`
(`win/about.rs` line 574) and the Viewer's fill brush (`win/viewer.rs` line
207).

**The visual style owns the grounds.** A ground that gozler fills must match
the ground that Windows draws beside it, or a seam shows. So at each flip
`win::dark` reads the grounds and the text colour from the theme data with
`GetThemeColor`, and keeps one brush for each. The constants below are used
only when a read fails.

| Palette colour | Read from `DarkMode_DarkTheme` | Fallback |
| --- | --- | --- |
| `COLOR_WINDOW`, `COLOR_BTNFACE` (every window, dialog and page, a list's ground) | `ListView`, not `Static`'s RGB(44, 44, 44), on which a text box hardly shows; WinUI's dark dialogs have it too | RGB(32, 32, 32) |
| The status bar's ground, for the labels in it | none: `Status` draws from an image and holds no fill colour, so `GetThemeColor` fails for it | a constant between the probe's two drawn values, RGB(59, 59, 59) for the bar and RGB(44, 44, 44) for a part; the first dark screenshot settles which one lies behind the labels |
| An edit box's ground | `Edit` | RGB(45, 45, 45) |
| A list box's and a tree's ground | `Listbox`, `TreeView` | RGB(38, 38, 38) |
| `COLOR_WINDOWTEXT`, `COLOR_BTNTEXT`, `COLOR_MENUTEXT` | `Button` text | RGB(255, 255, 255) |
| `COLOR_GRAYTEXT` | none | RGB(150, 150, 150) |
| `COLOR_3DLIGHT` (dividers) | none | Fluent's divider on the ground, white at 0x15 of 0xFF: RGB(50, 50, 50) |
| `COLOR_HIGHLIGHT`, `COLOR_HIGHLIGHTTEXT` | the system's, which read well on a dark ground | |

The fallbacks are the probe's values. The two colours with no theme source
are settled on the first dark screenshots.

The surfaces that gozler already paints with the owner's permission keep
their functions and take dark colours. No function joins `allowed` in
`win/painting.rs` for them.

| Surface | Light colour in code today | Dark mode |
| --- | --- | --- |
| A selected row's fill and the focused row's fill | constants `SELECTED_FILL` and `FOCUSED_FILL`, `win/notify.rs` lines 445 and 450 | two palette colours, starting at RGB(77, 77, 77) and RGB(51, 51, 51) |
| Search's cell text | `CustomDraw::text_colour`, `win/notify.rs` lines 821 to 829, calls `GetSysColor` | calls `system_color` |
| The Viewer's area | text and row grounds from `system_color` (`win/viewer.rs` lines 208 to 288); the fill above and below the rows from `GetSysColorBrush(COLOR_WINDOW)` (line 207, used at 217) | the fill takes the palette's `COLOR_WINDOW` brush. Without it the area's empty part is white |
| About | `Palette::read`, `win/about.rs` lines 557 to 602: black on `0xf3f3f3`; `apply_theme` passes `FALSE` for the dark title bar (lines 275 to 299) | the palette's text and ground, and the title bar as every window gets it |
| The compare marks | `palette`, `win/compare.rs` lines 797 to 830: Fluent's red `C42B1C` | Fluent's dark-ground red, starting at RGB(255, 153, 164), because the light red is too dark on a dark ground |

### What Windows draws dark

`win::dark` is the only place that knows the rules below. It has one
function for a control, `control`, and one for a top-level window, `theme`.

**Each control is themed once, by one owner.** Each `SetWindowTheme` sends
`WM_THEMECHANGED` and opens the theme data again, so a control must not get
it twice at a start in dark.

- A control made in code is themed by `win::controls::child`
  (`win/controls.rs` lines 86 to 112) when it is made.
- A control from a dialog template is themed by a walk of the dialog's
  descendants (`dialog::add_descendants`, `win/dialog.rs` line 923). The
  walk runs first in `WM_INITDIALOG`, before the dialog's own handler makes
  controls in code, such as its status bar (`app/status_bar.rs` line 102),
  which `child` themes. A Settings page's walk runs in `create_page` (line
  609) the same way.
- A flip walks every top-level window of the thread and themes each
  descendant again.
- A message box is a dialog of gozler's own template (`IDD_MESSAGE`), so
  the descendant walk themes it as it themes every dialog. A Windows task
  dialog would need a fourth owner, and it cannot be made readable: see
  "Windows' own dialogs".
- `control` also keeps the class brush of a descendant whose class gozler
  registered, by the rule of "One palette": it sets the brush when it
  differs from the palette's. The filter pane is such a child. It has its
  own class brush (`win/pane.rs` line 34), and `DefWindowProcW` erases it
  with that brush (lines 113 to 118), so without this step its ground stays
  light after a flip to dark. The Viewer's area has a class of its own too
  (`win/viewer.rs` line 74); it erases nothing (line 133), so the brush
  does not show there.
- `theme(window)` itself sets only what belongs to the top-level window:
  `AllowDarkModeForWindow`, the title bar and the class brush. Then it runs
  the tooltip sweep (below).
- **The guard.** `control` and `tip` record on the window the mode they
  gave it, and return at once for a window that already has the current
  mode. So an order that this list did not foresee costs one test, not a
  second `SetWindowTheme`. This is the record that also holds the
  "Explorer" style (below).

**The family for each class.** One family for every control is too coarse:
`DarkMode_DarkTheme` draws a light 3-pixel line in a list view's columns.
So `win::dark` holds a small table from the control's class to its dark
family. In light mode the control gets its own style back.

| Control | Dark family | Why |
| --- | --- | --- |
| Button, edit box, combo box, list box, static, status bar, toolbar, progress bar, up-down control, header, link, tooltip | `DarkMode_DarkTheme` | the probe's dark grounds and white text |
| A list or tree that asks for the "Explorer" style | `DarkMode_Explorer` | the dark form of the style it has in light mode |
| Search's list and the panels' lists (`ListView::create`, `win/controls/list_view.rs` line 105) | `DarkMode_Explorer` | it needs the dark scroll bars, and its column line is a faint dark grey 2 pixels (`#414141` and `#1D2630`), not `DarkMode_DarkTheme`'s light one. See the note on its rows below |

Four places ask for "Explorer" today: `IconList` (`win/controls.rs` line
1103), `ReportList::set_columns` (line 1825), the File operations list
(`win/file_operations.rs` line 160) and the folder tree
(`win/controls/folder_tree.rs` line 64). They call `win::dark` instead of
`SetWindowTheme`, and `win::dark` records the style on the control, so a
flip finds it without a second list.

**Search's list and its rows.** The owner decided that this list keeps
Windows' default list style, without "Explorer" (`docs/DESIGN.md` line 661).
Plain `ListView` has no list item part, and `DarkMode_Explorer::ListView`
has one, so in dark mode Windows draws the rows in a themed way that light
mode never shows. gozler fills a selected or focused row only in the list
that has the focus (`win/notify.rs` lines 580 to 589); Windows draws the
selection of a list without the focus, and a hover if the theme has one.
The themed rows also end each cell's text before the column line, and a
list that was dark keeps that after a flip to light. So the column fit
leaves room for the line in both modes (`win::dark::column_line_of`), or
a value that just fits would show cut.

**Tooltips.** A tooltip is an owned popup, not a descendant, so no walk
reaches it. One function, `win::dark::tip`, themes one tooltip. Two callers
use it. gozler's own creators call it: `Tooltip::create` (`win/controls.rs`
lines 1447 to 1470) and `Balloon::create` (lines 1366 to 1396). The sweep
calls it for each window of the thread whose class is the tooltip class
(`EnumThreadWindows`); that reaches the tooltips that a list, a toolbar and
a status bar make for themselves. A status bar has no message that gives its
tooltip, so asking each control is not enough. The sweep runs at the end of
`theme(window)`, so a window or a dialog that opens while dark has dark
tips, and a start in dark has them too. The sweep covers the whole thread,
so the guard matters here: a dialog that opens themes only its own new
tips, and the main window's tips cost one test each.

**The header's text.** A header takes its ground from its theme and its text
colour from the system colour, and it sends its `NM_CUSTOMDRAW` to its
parent, which is the list view, not gozler's window. So `win::dark` puts one
subclass without state on each list view. It answers the header's
`NM_CUSTOMDRAW` with the palette's text colour and paints nothing. Search's
list already has subclasses of this kind (`win/controls/list_view.rs` lines
68 and 83); `IconList`, `ReportList` and the File operations list get their
first. The build shows whether the header on build 26300 needs it; the
subclass is planned, so that answer costs no second round.

| Surface | What makes it dark | Needs | Documented |
| --- | --- | --- | --- |
| Title bar and frame | `DwmSetWindowAttribute(DWMWA_USE_IMMERSIVE_DARK_MODE)`, attribute 20, then `SetWindowPos` with `SWP_FRAMECHANGED` | build 19041; documented from Windows 11 | yes |
| Context menus, the menu bar's menus, the system menu, an edit box's menu | `SetPreferredAppMode` (ordinal 135) with 2 for dark and 3 for light, then `FlushMenuThemes` (ordinal 136) | build 18362 | no |
| Each top-level window | `AllowDarkModeForWindow` (ordinal 133) | build 17763 | no |
| Window, pane and dialog ground | the class brush; `WM_CTLCOLORDLG` for a dialog | any | yes |
| Labels, icons, dividers | `WM_CTLCOLORSTATIC` | any | yes |
| Edit boxes, the search box | `WM_CTLCOLOREDIT`; the frame from `DarkMode_DarkTheme::Edit` | colours: any | colours: yes |
| Combo boxes | `DarkMode_DarkTheme::Combobox`; the list from `WM_CTLCOLORLISTBOX`; the drop-down list window (`GetComboBoxInfo`) is themed for its scroll bar | the theme | colours: yes |
| List boxes | `WM_CTLCOLORLISTBOX`, `DarkMode_DarkTheme::Listbox` | the theme | colours: yes |
| Push buttons, check boxes, radio buttons, group boxes | `DarkMode_DarkTheme::Button` | the theme | theme name: no |
| List views | `LVM_SETBKCOLOR`, `LVM_SETTEXTBKCOLOR`, `LVM_SETTEXTCOLOR`; scroll bars and selection from the theme | colours: any | colours: yes |
| List view headers | `DarkMode_DarkTheme::Header` for the ground; the text colour from the list view's subclass (above) | the theme | colour: yes |
| Tree views | `TVM_SETBKCOLOR`, `TVM_SETTEXTCOLOR`, `TVM_SETLINECOLOR`; `DarkMode_Explorer::TreeView` | colours: any | colours: yes |
| Toolbars | `DarkMode_DarkTheme::Toolbar`. A flat toolbar shows its parent's ground. The text colour, when the theme gives none: `clrText` with `TBCDRF_USECDCOLORS` in the toolbar's `NM_CUSTOMDRAW`, which sets a colour and paints nothing | the theme | colour: yes |
| Status bars | `DarkMode_DarkTheme::Status` | the theme | theme name: no |
| Progress bars | `DarkMode_DarkTheme::Progress` | the theme | theme name: no |
| Up-down controls | `DarkMode_DarkTheme::Spin` | the theme | theme name: no |
| The link on the Context menu page | `DarkMode_DarkTheme::Link` for the ground. Its text is dark blue in every family, so in dark mode the link item gets `LIS_DEFAULTCOLORS` (`LM_SETITEM`, documented), which draws it in the label's text colour. A flip to light clears it, or the link would be black in light mode | the theme | colour: yes |
| Tooltips and balloons, also the ones that a list, a toolbar and a status bar make | `DarkMode_DarkTheme::Tooltip`, through `win::dark::tip` (above) | the theme | theme name: no |
| Scroll bars of every control and of the filter pane and the Viewer | `ScrollBar` of the control's own theme | the theme | theme name: no |
| The compare window's text boxes (`RICHEDIT50W`, `win/compare.rs` line 182) | `EM_SETBKGNDCOLOR`, and the character colours that `palette` already gives | any | yes |
| Glyph icons in buttons, toolbars, lists, menus, the status bar | drawn again in the palette's text colour by the code that draws them today; their cache key holds the colour (`win/gdi.rs` lines 348 to 351) | any | yes |
| The menu bar | nothing in Windows. gozler paints its colours. See "Permission request 1" | | |

The `WM_CTLCOLOR*` answers set a text colour, a background colour and a
brush. They paint nothing. `win::dark` gives one answer for all of them, and
the three dialog procedures (`procedure`, `modeless_procedure` and
`page_procedure`, `win/dialog.rs` lines 354, 321 and 645) and the window
procedure (`win/window.rs` line 964) call it for a message that the window's
own code did not answer. In light mode it answers nothing, so Windows'
default stays.

Two parents stand between a control and those procedures, and today they
pass too little on. Both pass `WM_CTLCOLORMSGBOX..=WM_CTLCOLORSTATIC` to
`win::dark`'s one answer:

- **The status bar.** `status_bar_procedure`
  (`win/controls/status_bar.rs` lines 199 to 233) forwards only `WM_COMMAND`
  and `WM_NOTIFY`. Its children are labels (`app/status_bar.rs` line 109,
  `win/status_transfer.rs` lines 84 and 86). Without the answer they are
  light grey rectangles on a dark bar. They get the status bar's ground, not
  the window's.
- **The filter pane.** `win/pane.rs` line 115 forwards only
  `WM_CTLCOLORSTATIC`. The pane holds drop-down lists
  (`app/main_window/filters.rs` line 74), and their `WM_CTLCOLORLISTBOX`
  gets Windows' default: white lists.

So the answer takes the ground from the message and from the parent that
asks: a list box's ground for `WM_CTLCOLORLISTBOX`, the status bar's for a
label in the status bar, the dialog's for a label in a dialog.

The "theme name: no" rows use documented `SetWindowTheme` with a class name
that Microsoft does not document. If a later Windows drops the name, the
control falls back to its light style and still works.

### Controls that have no dark form

| Control | Where | Why Windows cannot make it dark | Design |
| --- | --- | --- | --- |
| Date picker (`SysDateTimePick32`) | Custom date, `gozler-ui.rc` lines 86 and 88 | The visual style has no dark `DatePicker`, and the control has no colour message for its field | An edit box for a typed date, in light and in dark, with the date format as its cue text. `gozler-core` already reads typed dates for a query (`query/dates.rs`) |
| Hot key control (`msctls_hotkey32`) | Shortcut, `gozler-ui.rc` line 457; `HotkeyControl`, `win/controls.rs` from line 1732 | It has no visual style and draws in the system colours. This part did not verify whether it asks its parent for colours | First try: the `WM_CTLCOLOR*` answer. If its field stays light: a read-only edit box that shows the keys the person presses, in light and in dark |
| Message box (`MessageBoxW`) and task dialog (`TaskDialogIndirect`) | `error_box`, `info_box`, `ask` and `choose` in `win::dialog` | Windows owns the dialog. A message box has a two-colour ground; a task dialog's texts stay dark (see "Windows' own dialogs") | One dialog of gozler's own template, `IDD_MESSAGE` (`win::dialog::message`), of native controls, which the dialog walk themes |
| Etched lines (`SS_ETCHEDHORZ`) | 12 in `gozler-ui.rc` | An etched line is drawn in two system colours, one of them white | If `DarkMode_DarkTheme::Static` leaves the white line: a plain static that its `WM_CTLCOLORSTATIC` brush fills, as the main window's `Divider` is (`win/controls.rs` line 494) |

One edit box for each of the first two controls, in both modes, keeps one
implementation. A date picker in light mode and an edit box in dark mode
would be two.

### Windows' own dialogs

gozler opens these, and Windows draws them. gozler can only ask.

- **Task dialogs** are not used. A task dialog's texts come from the
  visual style's `TextStyle` class, which is `#003399` for the main
  instruction and `#000000` for the content in every family,
  `DarkMode_Explorer` and `DarkMode_DarkTheme` included. Theming the
  dialog with `DarkMode_Explorer` when it is created, with
  `WM_THEMECHANGED`, or through a CBT hook on every window it makes
  darkened only its grounds and buttons: the texts stayed dark blue and
  near-black on the dark ground. So `ask`, `choose`, `error_box` and
  `info_box` show gozler's own message box (`IDD_MESSAGE`).
- **The folder and file pickers** (`IFileOpenDialog`, `win/shell.rs` lines
  547 and 641) and **Properties** (`SHObjectProperties`, line 383): they
  follow `SetPreferredAppMode`. This part does not know what they show when
  gozler is dark and Windows is light.

### A flip, step by step

A flip runs in one update of `win::present`, so every window of the process
changes in one paint pass, as a language change does (`docs/DESIGN.md`, "At
once"). Nothing is hidden, cleared or drawn twice.

**Another window is another process.** With "Allow only one window at a
time" off, a second start opens a window in its own process
(`docs/DESIGN.md` line 932). A flip in one window does not reach it. It
reads `ui.json` when it starts, it follows Windows by itself when its choice
is Windows, and it has its own Dark mode button.

1. `win::dark` computes "dark now", with the support test when the visual
   style changed. When "dark now" did not change, only the choice is saved.
2. `SetPreferredAppMode`, then `FlushMenuThemes`; the palette reads its
   colours from the theme data.
3. For each top-level window of the thread: `win::dark::theme`, and
   `win::dark::control` for each descendant.
4. Each top-level window gets `WM_SYSCOLORCHANGE`. That message already
   means "the colours behind `system_color` changed" to gozler's windows:
   the main window draws its glyph icons again (`app/main_window.rs` lines
   5962 to 5965), and so do the compare window (`app/compare.rs` line 3270),
   the Viewer (`app/viewer.rs` line 1513), the File operations window
   (`app/file_operations.rs` line 2016) and About (`win/about.rs` lines 527
   to 529).
5. Two things do not follow that message today, and the change adds them:
   - An open dialog sets its button icons again
     (`dialog::show_glyphs`, `win/dialog.rs` line 637). Settings is open
     when the person applies the Theme box.
   - The main window and the Viewer build their menu bar again, because a
     menu item's icon is a bitmap in the menu text colour, made when the
     menu is built (`Menu::icon`, `win/menu.rs` lines 402 to 409).
     `replace_menu_bar` (line 42) gives a bar whose titles did not change
     new menus and does not draw the bar again. That fits: the new menus
     hold the new icons, and the frame change of step 3 draws the bar.
6. Every window is marked for the presenter's paint pass.

A window or a dialog that opens later calls `win::dark::theme` before it is
shown, after its controls exist: a window at the end of its creation, a
dialog at the end of `WM_INITDIALOG`. Its controls are themed by their one
owner, as "Each control is themed once" says.

**The cost.** A flip sends a few messages to each control of the open
windows, a few hundred controls in all. The lists are virtual and draw only
the rows they show. This part did not measure it. `ui-slow.log` of a debug
build shows it.

### Permission request 1: the menu bar

The owner answered the first form of this request: "if we write our own
menu bar, then we should write it whole. not only dark mode".

**The premise first.** In options 1 and 2 below gozler writes no menu bar.
Windows' menu bar stays in every mode: the `HMENU`, the items and their
sizes, the keyboard, the menu loop, the menus that open, and accessibility.
gozler only answers two paint messages that Windows sends for its own bar,
and so decides the colours of the bar's pixels. The first form of the
request did not say this plainly, and the owner answered it as if gozler
would write a bar. Only option 3 writes one.

**The three options.** The owner chose option 1 on 2026-12-01.

| Option | What gozler draws | Cost and risk |
| --- | --- | --- |
| 1. Paint only while dark | While dark: the bar's ground, each top-level item's ground and text, and the line under the bar. In light mode and in high contrast gozler passes the messages on, and Windows draws its own bar | About a hundred lines. Light mode keeps Windows' own pixels. The painting code runs only in dark sessions |
| 2. Paint in light and in dark | The same, in both modes, except the line under the bar, which Windows already draws right in light mode. In high contrast gozler passes the messages on | The same code plus five light colours. It removes no code path: option 1 has one test, "not dark: pass on", and option 2 has one test, "high contrast: pass on". The light bar becomes an imitation of Windows' light bar. Its hot item is a near-transparent overlay in the visual style, so gozler's colour is matched by eye. A fault in the painting shows in every session, not only in dark ones |
| 3. A menu bar that gozler writes whole, as Everything's `EVERYTHING_MENUBAR` is (Part 1) | Everything, and gozler also handles everything | Several hundred lines that copy behavior Windows gives today. See the table "What option 3 would take over" |

**The recommendation: option 1.** "Windows draws the window" allows painting
only where Windows cannot reach. In dark mode Windows cannot reach the bar.
In light mode it reaches all of it, so option 2 paints what Windows already
draws right, and the result can only be equal or worse. Option 2 is a fair
reading of the owner's words and is sound too: it costs five colours and a
light bar that is gozler's. Option 3 is the worst under the repository's
rules, and this part recommends against it.

**What gozler draws** while it paints, in the main window (Search and
Commander mode share one bar) and in the Viewer, which are the windows with
a menu bar (`replace_menu_bar`, `win/menu.rs` lines 42 to 69, called from
`app/main_window.rs` lines 1010, 1882 and 2908 and `app/viewer.rs` line
536):

- the bar's ground;
- each top-level item's ground in its hot and open states, and its text,
  with the access key underlined when Windows says so, and grey when the
  item or the window is inactive;
- while dark only, the one-pixel line that Windows draws under the bar.
  Windows draws that line in `WM_NCPAINT` and `WM_NCACTIVATE`, and gozler
  can only fill it after. In light mode Windows' line is already right, so
  gozler leaves it alone, also in option 2, and light mode gets no risk of
  a flash from it.

The colours come from the palette: five menu bar colours (ground, hot
ground, open ground, text, grey text), for dark in option 1 and for each
mode in option 2. A flip changes only the colours. The bar's size and each
item's place stay, because Windows measures them in every mode.

**How:** Windows sends the window `WM_UAHDRAWMENU` (`0x91`) for the bar and
`WM_UAHDRAWMENUITEM` (`0x92`) for each item, with the device context, the
item and its state. gozler answers both with `FillRect` and `DrawTextW`, and
fills the line after `WM_NCPAINT` and `WM_NCACTIVATE`. The code is one
function for each, in `win/dark.rs`, called from the shared window procedure
(`win/window.rs` line 964), so the main window and the Viewer use the same
code. Those functions join `allowed` in `win/painting.rs`.

**The two messages and their structures are not documented.** Programs have
used them since Windows Vista. Two things can change, and each has its
answer:

- Windows stops sending them. Then Windows draws the bar itself, light, and
  the bar still works.
- Windows changes the structures. Then gozler would read a wrong device
  context, rectangle or item position. So each handler checks what it read
  before it draws, and passes the message to `DefWindowProcW` when a check
  fails: the menu handle in the message equals `GetMenu` of the window (as
  `Menu::of` reads it, `win/menu.rs` lines 80 to 88), and the item message's
  embedded `DRAWITEMSTRUCT` says `ODT_MENU`. The checks cannot catch every
  change; they catch a structure that moved.

**What option 3 would take over.** Each row is behavior that Windows gives
the native bar today and that gozler would have to write and keep right:

| What Windows does for the native bar | With a control of gozler's own |
| --- | --- |
| The keyboard: `Alt` and `F10` enter the bar, the arrow keys move along it and from an open menu to the next one, `Esc` goes back one level, an access key opens its menu, and from the first menu the left arrow reaches the system menu | gozler writes all of it. Moving between open menus needs a message hook, because `TrackPopupMenuEx` runs its own loop |
| The pointer: while one menu is open, moving over another title opens that one | the same hook |
| The `Alt` cues: access keys are underlined only after the keyboard was used | gozler tracks the state and draws it |
| Accessibility: the bar is a menu bar to a screen reader, with each item's name and access key | gozler writes a UI Automation provider, as it had to for the list (`win/controls/list_view/accessibility.rs`) |
| Layout: the bar is in the frame, takes no place in the client area, wraps to a second line in a narrow window, and follows the monitor's DPI and a right-to-left layout | gozler lays it out in the main window and in the Viewer, and measures the titles |
| The code that reaches the bar through Windows: `Menu::of` reads it with `GetMenu` (`win/menu.rs` lines 80 to 88), `open_menu_bar` sends `SC_KEYMENU` (`win/window.rs` lines 844 to 854), the presenter follows `WM_ENTERMENULOOP` (`win/present.rs` line 277), and `replace_menu_bar` keeps a bar whose titles did not change | each changes |

That is several hundred lines that copy behavior people know from every
Windows program, and the copy is where such bars go wrong. It is against
"established behavior first" and against "Windows draws the window", which
asks for the native control with small differences in look. Options 1 and 2
cost about a hundred lines and change no behavior. All three options paint;
only options 1 and 2 keep Windows' menu bar.

**Which native ways were considered, and why each fails:**

| Way | Why it fails |
| --- | --- |
| Windows' own dark menu bar | It does not exist on build 26300. The probe read `DarkMode::Menu`: its popup menu is dark, its bar ground is `#ffffff` and its bar item text is `#000000`. `DarkMode_DarkTheme` has no `Menu` class |
| `SetMenuInfo` with `MIM_BACKGROUND` (documented) | It sets the bar's ground only. The item text stays black, and no setting changes it |
| A toolbar in place of the menu bar (`DarkMode_DarkTheme::Toolbar`) | Windows would draw it in both modes, and gozler would paint nothing. It is the best of the ways that replace the bar, and it still fails on the table "What option 3 would take over": every row but the drawing becomes gozler's code. A screen reader would also meet a toolbar with buttons, not a menu bar |
| Owner-drawn top-level items (`MFT_OWNERDRAW`, documented) | It is painting too, and more of it: gozler would also measure each item, answer `WM_MENUCHAR` for the access keys, and give each item's name to screen readers, because Windows knows no text of an owner-drawn item. `Menu` already uses each item's data for its glyph (`win/menu.rs` lines 157 to 175) |
| No menu bar | The commands live in it (`docs/DESIGN.md`, "Menus") |

**What the owner gives up with option 2:** in light mode the bar's pixels
are gozler's, not Windows'. If a later Windows changes its light menu bar,
gozler's stays as it is until its colours are changed.

### Permission request 2, a reserve: the status bar's texts

**Asked now, so that no stage waits for the owner. Used only when** the first
dark build shows that the status bar draws dark text on its dark ground. The
probe makes that unlikely: the theme data holds a dark ground and white
text. But a header holds a white text colour too and does not use it, so
only the build shows what the status bar does.

**What gozler would draw,** only while the window is dark: each part's text
and its icon, in the palette's colours, on the part's ground
(`SBT_OWNERDRAW` and `WM_DRAWITEM`, both documented). Windows keeps the
parts, their widths, their tooltips and the size grip.

| Way considered | Why it fails |
| --- | --- |
| `DarkMode_DarkTheme::Status` | The expected way. This request is void when it works |
| `SB_SETBKCOLOR` (documented) | It works only without a visual style, and the status bar has no message for its text colour |
| Labels, icons and toolbars in place of the status bar | It replaces `app::status_bar` and its parts, part icons, part tooltips and size grip with code that gozler would own, in both modes |

### Older Windows builds

D4 first kept the window light on a build without the `DarkMode_DarkTheme`
family, because the owner was gozler's only user, on build 26300. A second
person on an older Windows then found dark mode unavailable, and on
2026-12-19 the owner approved painting the gaps. "Look" in
`docs/DESIGN.md` says what Windows draws there and what gozler paints.

**Evidence.** The theme file of Windows 11 24H2 as released (26100.1), rebuilt
from the reverse update of a later one, was read for its classes and its
stored text colours. It was not run.

| Class | In the 24H2 release |
| --- | --- |
| `DarkMode_DarkTheme` | absent |
| `DarkMode_Explorer::Button` | push button text `#ffffff`; a text colour for a check box and an option button only when disabled; none for a group box |
| `DarkMode::Toolbar` | text `#ffffff`, disabled `#6d6d6d` |
| `DarkMode_ItemsView::Header` | text `#dedede` |
| `DarkMode_CFD` | `Combobox` and `Edit`, text `#ffffff` |
| `Status`, `Progress` | no dark class |

Windows 10's theme file was not read. On the second person's Windows 11 the
main window ran dark on 2026-12-19; no build has run on Windows 10.

### What gozler takes from Everything, and what it changes

- **Taken:** the three `uxtheme` ordinals, loaded once, with light as the
  answer when one is missing; the choice of Windows, Light or Dark; the
  registry value; applying the theme again only when the answer changed;
  theming a popup when it is created.
- **Changed:** the documented title bar attribute instead of
  `WCA_USEDARKMODECOLORS`. `SetPreferredAppMode` with 2 and 3, which force
  the mode, instead of 1 and 0, which follow Windows, so that the menus are
  dark when gozler is dark and Windows is light. The values 2 and 3 come
  from public descriptions of the function, not from Part 1.
- **Not taken:** Everything's own window classes for the toolbar, the
  header, the status bar, the tooltips and the scroll bars. On build 26300
  Windows draws all of them dark.

### Work order

One implementer keeps its context through the stages. No stage waits for the
owner, and no stage compiles: the owner starts one build after stage 4.

1. **The choice and the command.** `Theme` in `core::settings`, the rule
   "When dark mode shows" in `core` with its test, the command, the menu
   item, the status bar button, the Theme box and the texts.
2. **`win::dark`.** The ordinals, the support test, "dark now" and its entry
   points, the palette and its brushes, the `WM_CTLCOLOR*` answer and the
   two parents that pass it on, `control`, `theme`, `tip`, the list views'
   subclass for the header, the flip, and the colour places of "One
   palette".
3. **The painted surfaces' colours,** and the callers of "A flip, step by
   step", step 5.
4. **The replaced controls** of "Controls that have no dark form".
5. **The menu bar's dark colours** (option 1 of request 1): the five dark
   colours in the palette, the two drawing functions with their checks, and
   the line while dark. Light mode keeps Windows' bar. No stage changes
   anything in light mode.

**One test.** The rule "When dark mode shows" gets one test in `core`. The
failure it watches: a Dark choice shows dark colours in high contrast, or on
a Windows without the dark controls, and text becomes unreadable. The
compiler cannot see that, and a simplification of the rule would bring it
back. The test `win::painting` needs no new case: its `allowed` list gets
the menu bar's functions, which the owner approved (option 1).

**Screenshots,** saved for the owner after the first dark build, each in
dark, and the first one also in light to show that light did not change: the
main window in Search and in Commander mode with a menu open and a tooltip
shown, each Settings page, Custom date, Shortcut, Multi-rename, a task
dialog, the Viewer, the compare window, the File operations window, About,
and the folder picker.

### Unverified until a build

Nothing in this part was built or run. The probe in "Evidence on the owner's
machine" answered what the theme data can answer: the support test works,
the families hold dark grounds and white text, and Windows has no dark menu
bar. A build with the screenshots above settles the rest. Each question has
its next step, so no result stops the work.

| Question | If the answer is no |
| --- | --- |
| Does each control use the white text its theme class holds: check box, radio button and group box captions, the status bar, toolbar text? | Toolbar text: a colour in its `NM_CUSTOMDRAW`, which paints nothing. Status bar: request 2. A group box: a label and a divider. A check box or radio button: report to the owner; no native way is known |
| Does the header need the list view's subclass for its text? | The subclass is planned; when the header is right without it, it is left out |
| Does Search's list, with `DarkMode_Explorer`, draw its rows as in light mode: no border around a selected row, no hover, and a readable selection in the list without the focus? | The fill that the owner approved (`fill`, `win/notify.rs`) also fills the selection of the list without the focus while dark. A hover or a border that stays is reported to the owner, because it touches the decision at `docs/DESIGN.md` line 661 |
| Does `LIS_DEFAULTCOLORS` give the link a readable colour? | Report to the owner |
| Do the grounds that gozler fills meet the grounds that Windows draws without a seam? | The palette reads another part of the same class. For the status bar's labels, which have a constant, the constant is corrected |
| Does `DrawTextW` draw the titles in the menu font at the window's DPI? It uses the font that is in the device context, and this part does not know whether Windows selected the menu font there | gozler selects the menu font from `SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS)`, as it takes the message font (`docs/DESIGN.md` line 662) |
| Does the painted bar keep Windows' behavior while it paints: the `Alt` cues, a bar that wraps to two lines, another monitor's DPI? Windows measures and places the items, so the design expects yes. No shipped language is right-to-left (`en`, `es`, `nl`, `tr`), so that layout is not checked | Report to the owner |
| While dark: is the line under the menu bar light for a moment on each activation? Windows draws it in `WM_NCPAINT` and `WM_NCACTIVATE`, and gozler fills it after. That would be a one-pixel flash, against "the window never flashes". No fix is known | Report to the owner with a recording |
| Do the `WM_UAHDRAWMENU` structures still match the public descriptions on build 26300? | The handlers' checks pass the messages on, and Windows draws the bar itself, light. A change the checks do not catch draws wrong; report either to the owner |
| Does the title bar change at once on a flip? | `SetWindowPos` with `SWP_FRAMECHANGED`, then the activation messages that Part 1 describes |
| Do `SetPreferredAppMode` values 2 and 3 force the menus' mode? | Value 1, and the menus follow Windows as Everything's do |
| Does a task dialog take the theme from its callback, and is it dark in every part, with no red button section? | Answered no: its texts stay dark. A dialog template with the same texts and buttons replaces it (`IDD_MESSAGE`) |
| Do the folder picker and Properties follow gozler when Windows is in the other mode? | Report to the owner; Windows owns them |
| Does the hot key control take colours from its parent? | The edit box of "Controls that have no dark form" |
| Do the tree's check boxes, the balloon and the editable combo box's edit follow the theme? | The tree builds its check boxes again when its check box style is set again; the rest is reported |
| Does the compare window's text box, which has no visual style, keep a light 3D edge? | `WS_BORDER` instead of `WS_EX_CLIENTEDGE` while dark |
| How long does a flip take? | Measured in `ui-slow.log`; a wait is fixed, not documented |
| The two palette colours with no theme source, the row fills and the compare red | Settled on the screenshots |

Every behavior in Part 1 was read from code, not observed.
