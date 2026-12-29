//! The icons the window uses, from Windows' own icon font (DESIGN.md: Look):
//! Segoe Fluent Icons on Windows 11, or Segoe MDL2 Assets on Windows 10,
//! which draws the same code points. `win::gdi` draws them.
//!
//! Each variant is named exactly as Microsoft names its code point in
//! `docs/segoe-icons.tsv`, so the table finds it by name. Only the icons the
//! window uses are declared: a new one is one line here, picked by name from
//! that table among the rows whose Windows 10 column says "yes".

use gozler_core::alarm::Severity;

/// An icon and the colour that says how much it matters.
pub(crate) type Icon = (Glyph, Tone);

/// A list's cell: its text, and the icon before it.
pub(crate) type Cell = (Option<Icon>, String);

/// How much an icon matters, which `win::gdi` shows as its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    /// The colour of the text beside it.
    Plain,
    /// Gray, for a state that asks for nothing.
    Muted,
    Good,
    Caution,
    Critical,
}

impl From<Severity> for Tone {
    fn from(severity: Severity) -> Tone {
        match severity {
            Severity::Normal => Tone::Plain,
            Severity::Elevated => Tone::Caution,
            Severity::Critical => Tone::Critical,
        }
    }
}

/// One icon of the Windows icon fonts.
#[allow(clippy::upper_case_acronyms)] // Microsoft's own names, such as USB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Glyph {
    /// A check mark: OK.
    Accept,
    /// A plus: Add….
    Add,
    /// An arrow pointing left: the Back command.
    Back,
    /// A window coming back to the front: Show window.
    BackToWindow,
    /// A bulleted list: the Context menu page.
    BulletedList,
    /// A thin cross: Cancel, Close, Exit, a hidden item on the Context menu
    /// page, and cancels a file operation.
    Cancel,
    ChromeMaximize,
    ChromeRestore,
    Switch,
    /// An arrow head pointing down: hides the inspector, which sits at the
    /// bottom.
    ChevronDown,
    /// An arrow head pointing right: a closed group.
    ChevronRight,
    /// An arrow head pointing up: shows the inspector from the bottom.
    ChevronUp,
    /// An arrow pointing right, out of a bar at the left: shows the filter
    /// pane, which opens from the left.
    ClosePane,
    /// A console window: the Executables kind.
    CommandPrompt,
    /// A check mark in a circle: a service that runs and a drive that is up
    /// to date.
    Completed,
    /// A processor chip: the service's memory in the status bar.
    Component,
    /// Two pages: Copy, Settings > Files and the inspector's copy icons.
    Copy,
    /// Two pages with an arrow in a circle, as Move's has: Copy to folder…,
    /// and a copy in the status bar and the File operations window.
    CopyTo,
    /// Scissors: Cut.
    Cut,
    /// A waste basket: Delete, and a delete in the File operations window.
    Delete,
    /// A page with lines of text: the Documents kind.
    Document,
    /// An arrow down onto a line: Update, Downgrade and Download.
    Download,
    /// A pencil: Edit… and Modify….
    Edit,
    /// An eraser: every Clear, which empties its box, and Clear filters.
    EraseTool,
    /// A cross in a circle: a service that does not run and a drive that
    /// failed.
    Error,
    /// An arrow leaving a box: Export results.
    Export,
    /// A window with a title bar: the app's memory in the status bar.
    Favicon,
    /// A folder in a window: Explore.
    FileExplorer,
    /// A funnel: a panel's filter.
    Filter,
    /// A closed folder: Copy folder, the Folders kind and the folders of the
    /// status bar's totals.
    Folder,
    /// An open folder: Open file location.
    FolderOpen,
    /// An arrow pointing right: the Forward command.
    Forward,
    /// A hard drive: the Index page, and the file system driver's memory in
    /// the status bar.
    HardDrive,
    /// A question mark: Search syntax.
    Help,
    /// An "i" in a circle: Properties, About, and a state that asks for
    /// nothing.
    Info,
    /// A keyboard: the Keyboard page.
    KeyboardClassic,
    /// Two chain links: Copy path.
    Link,
    /// A closed padlock: what Unlock leaves in place.
    Lock,
    /// A page entering a folder: Move to folder…, and a move in the File
    /// operations window.
    MoveToFolder,
    /// Music notes: the Audio kind.
    MusicNote,
    /// A network cable: a server on the File operations page.
    Network,
    /// A folder with a star: New folder….
    NewFolder,
    /// A page with an arrow: Open.
    OpenFile,
    /// An arrow pointing left, into a bar at the left: hides the filter
    /// pane, which closes to the left.
    OpenPane,
    /// A box: the Archives kind.
    Package,
    /// A blank page: the Files kind and the files of the status bar's
    /// totals.
    Page,
    /// A clipboard: Paste.
    Paste,
    /// Two bars: pauses a file operation.
    Pause,
    /// Two people: the Visibility page.
    People,
    /// A framed picture: the Pictures kind.
    Picture,
    /// A triangle pointing right: resumes a paused file operation, and
    /// continues an interrupted one.
    Play,
    /// Gears: the Service page, and a service in the Unlock dialog.
    Processing,
    /// A crescent moon: Dark mode, in the menu bar.
    QuietHours,
    /// A clock: a file operation that waits.
    Recent,
    /// An arrow turning forward: Multi-Rename's Next step.
    Redo,
    /// A circular arrow: Refresh.
    Refresh,
    /// A minus: Remove, and Hide in the File operations window.
    Remove,
    /// A text cursor in a box: Copy name.
    Rename,
    /// A memory card, on the File operations page.
    SDCard,
    /// A diskette: Apply.
    Save,
    /// A magnifying glass: Find, Search in this folder and the Search page.
    Search,
    /// A square of dashed corners: Select all.
    SelectAll,
    /// A gear: Settings, and the General page.
    Settings,
    /// An outline shield: a button that asks for administrator permission.
    Shield,
    /// A chip with contacts: an SSD on the File operations page.
    SmartcardVirtual,
    /// Two arrows in a circle: Settings > SSD wear, and a state that is about
    /// to change.
    Sync,
    TwoPage,
    /// An arrow turning back: Reset and Reset all.
    Undo,
    /// A wide arrow pointing up: an item that shows only with Shift.
    UpArrowShiftKey,
    /// An arrow up onto a line: Run first.
    Upload,
    /// A USB stick, on the File operations page.
    USB,
    /// An open padlock: Unlock.
    Unlock,
    /// A film camera: the Videos kind.
    Video,
    /// An eye: View, a shown item on the Context menu page, and what the
    /// person sees on the Visibility page.
    View,
    /// Four squares: the All kind.
    ViewAll,
    /// A triangle with an exclamation mark: a state that needs the person,
    /// and in the Unlock dialog what can cost them work and what did not
    /// come free.
    Warning,
}

impl Glyph {
    pub(crate) const ALL: [Glyph; 76] = [
        Glyph::Accept,
        Glyph::Add,
        Glyph::Back,
        Glyph::BackToWindow,
        Glyph::BulletedList,
        Glyph::Cancel,
        Glyph::ChromeMaximize,
        Glyph::ChromeRestore,
        Glyph::Switch,
        Glyph::ChevronDown,
        Glyph::ChevronRight,
        Glyph::ChevronUp,
        Glyph::ClosePane,
        Glyph::CommandPrompt,
        Glyph::Completed,
        Glyph::Component,
        Glyph::Copy,
        Glyph::CopyTo,
        Glyph::Cut,
        Glyph::Delete,
        Glyph::Document,
        Glyph::Download,
        Glyph::Edit,
        Glyph::EraseTool,
        Glyph::Error,
        Glyph::Export,
        Glyph::Favicon,
        Glyph::FileExplorer,
        Glyph::Filter,
        Glyph::Folder,
        Glyph::FolderOpen,
        Glyph::Forward,
        Glyph::HardDrive,
        Glyph::Help,
        Glyph::Info,
        Glyph::KeyboardClassic,
        Glyph::Link,
        Glyph::Lock,
        Glyph::MoveToFolder,
        Glyph::MusicNote,
        Glyph::Network,
        Glyph::NewFolder,
        Glyph::OpenFile,
        Glyph::OpenPane,
        Glyph::Package,
        Glyph::Page,
        Glyph::Paste,
        Glyph::Pause,
        Glyph::People,
        Glyph::Picture,
        Glyph::Play,
        Glyph::Processing,
        Glyph::QuietHours,
        Glyph::Recent,
        Glyph::Redo,
        Glyph::Refresh,
        Glyph::Remove,
        Glyph::Rename,
        Glyph::SDCard,
        Glyph::Save,
        Glyph::Search,
        Glyph::SelectAll,
        Glyph::Settings,
        Glyph::Shield,
        Glyph::SmartcardVirtual,
        Glyph::Sync,
        Glyph::TwoPage,
        Glyph::Undo,
        Glyph::UpArrowShiftKey,
        Glyph::Upload,
        Glyph::USB,
        Glyph::Unlock,
        Glyph::Video,
        Glyph::View,
        Glyph::ViewAll,
        Glyph::Warning,
    ];

    /// Its character in the icon fonts.
    pub(crate) fn code_point(self) -> char {
        match self {
            Glyph::Accept => '\u{E8FB}',
            Glyph::Add => '\u{E710}',
            Glyph::Back => '\u{E72B}',
            Glyph::BackToWindow => '\u{E73F}',
            Glyph::BulletedList => '\u{E8FD}',
            Glyph::Cancel => '\u{E711}',
            Glyph::ChromeMaximize => '\u{E922}',
            Glyph::ChromeRestore => '\u{E923}',
            Glyph::Switch => '\u{E8AB}',
            Glyph::TwoPage => '\u{E89A}',
            Glyph::ChevronDown => '\u{E70D}',
            Glyph::ChevronRight => '\u{E76C}',
            Glyph::ChevronUp => '\u{E70E}',
            Glyph::ClosePane => '\u{E89F}',
            Glyph::CommandPrompt => '\u{E756}',
            Glyph::Completed => '\u{E930}',
            Glyph::Component => '\u{E950}',
            Glyph::Copy => '\u{E8C8}',
            Glyph::CopyTo => '\u{F413}',
            Glyph::Cut => '\u{E8C6}',
            Glyph::Delete => '\u{E74D}',
            Glyph::Document => '\u{E8A5}',
            Glyph::Download => '\u{E896}',
            Glyph::Edit => '\u{E70F}',
            Glyph::EraseTool => '\u{E75C}',
            Glyph::Error => '\u{E783}',
            Glyph::Export => '\u{EDE1}',
            Glyph::Favicon => '\u{E737}',
            Glyph::FileExplorer => '\u{EC50}',
            Glyph::Filter => '\u{E71C}',
            Glyph::Folder => '\u{E8B7}',
            Glyph::FolderOpen => '\u{E838}',
            Glyph::Forward => '\u{E72A}',
            Glyph::HardDrive => '\u{EDA2}',
            Glyph::Help => '\u{E897}',
            Glyph::Info => '\u{E946}',
            Glyph::KeyboardClassic => '\u{E765}',
            Glyph::Link => '\u{E71B}',
            Glyph::Lock => '\u{E72E}',
            Glyph::MoveToFolder => '\u{E8DE}',
            Glyph::MusicNote => '\u{EC4F}',
            Glyph::Network => '\u{E968}',
            Glyph::NewFolder => '\u{E8F4}',
            Glyph::OpenFile => '\u{E8E5}',
            Glyph::OpenPane => '\u{E8A0}',
            Glyph::Package => '\u{E7B8}',
            Glyph::Page => '\u{E7C3}',
            Glyph::Paste => '\u{E77F}',
            Glyph::Pause => '\u{E769}',
            Glyph::People => '\u{E716}',
            Glyph::Picture => '\u{E8B9}',
            Glyph::Play => '\u{E768}',
            Glyph::Processing => '\u{E9F5}',
            Glyph::QuietHours => '\u{E708}',
            Glyph::Recent => '\u{E823}',
            Glyph::Redo => '\u{E7A6}',
            Glyph::Refresh => '\u{E72C}',
            Glyph::Remove => '\u{E738}',
            Glyph::Rename => '\u{E8AC}',
            Glyph::SDCard => '\u{E7F1}',
            Glyph::Save => '\u{E74E}',
            Glyph::Search => '\u{E721}',
            Glyph::SelectAll => '\u{E8B3}',
            Glyph::Settings => '\u{E713}',
            Glyph::Shield => '\u{EA18}',
            Glyph::SmartcardVirtual => '\u{E964}',
            Glyph::Sync => '\u{E895}',
            Glyph::Undo => '\u{E7A7}',
            Glyph::UpArrowShiftKey => '\u{E752}',
            Glyph::Upload => '\u{E898}',
            Glyph::USB => '\u{E88E}',
            Glyph::Unlock => '\u{E785}',
            Glyph::Video => '\u{E714}',
            Glyph::View => '\u{E890}',
            Glyph::ViewAll => '\u{E8A9}',
            Glyph::Warning => '\u{E7BA}',
        }
    }

    /// The number a Windows control keeps for it as an item's data, which
    /// is never 0, so 0 means no icon.
    pub(crate) fn data(self) -> usize {
        Glyph::ALL
            .iter()
            .position(|glyph| *glyph == self)
            .expect("every glyph is in ALL")
            + 1
    }

    /// The glyph whose [`Self::data`] is `data`, if any.
    pub(crate) fn from_data(data: usize) -> Option<Glyph> {
        data.checked_sub(1).and_then(|i| Glyph::ALL.get(i)).copied()
    }
}
