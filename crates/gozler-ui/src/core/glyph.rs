//! The icons the window uses, from Windows' own icon font (DESIGN.md: Look):
//! Segoe Fluent Icons on Windows 11, or Segoe MDL2 Assets on Windows 10,
//! which draws the same code points. `win::gdi` draws them.
//!
//! Each variant is named exactly as Microsoft names its code point in
//! `docs/segoe-icons.tsv`, so the table finds it by name. Only the icons the
//! window uses are declared: a new one is its variant with the code point and
//! its line in [`Glyph::ALL`], picked by name from that table among the rows
//! whose Windows 10 column says "yes".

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

/// One icon of the Windows icon fonts, whose value is its code point there.
#[allow(clippy::upper_case_acronyms)] // Microsoft's own names, such as USB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub(crate) enum Glyph {
    /// A check mark: OK.
    Accept = 0xE8FB,
    /// A plus: Add….
    Add = 0xE710,
    /// An arrow pointing left: the Back command.
    Back = 0xE72B,
    /// A window coming back to the front: Show window.
    BackToWindow = 0xE73F,
    /// A bulleted list: the Context menu page.
    BulletedList = 0xE8FD,
    /// A thin cross: Cancel, Close, Exit, a hidden item on the Context menu
    /// page, and cancels a file operation.
    Cancel = 0xE711,
    /// An arrow head pointing down: hides the inspector, which sits at the
    /// bottom.
    ChevronDown = 0xE70D,
    /// An arrow head pointing right: a closed group.
    ChevronRight = 0xE76C,
    /// An arrow head pointing up: shows the inspector from the bottom.
    ChevronUp = 0xE70E,
    /// An arrow pointing right, out of a bar at the left: shows the filter
    /// pane, which opens from the left.
    ClosePane = 0xE89F,
    /// A console window: the Executables kind.
    CommandPrompt = 0xE756,
    /// A check mark in a circle: a service that runs and a drive that is up
    /// to date.
    Completed = 0xE930,
    /// A processor chip: the service's memory in the status bar.
    Component = 0xE950,
    /// Two pages: Copy, Settings > Files and the inspector's copy icons.
    Copy = 0xE8C8,
    /// Two pages with an arrow in a circle, as Move's has: Copy to folder…,
    /// and a copy in the status bar and the File operations window.
    CopyTo = 0xF413,
    /// Scissors: Cut.
    Cut = 0xE8C6,
    /// A waste basket: Delete, and a delete in the File operations window.
    Delete = 0xE74D,
    /// A page with lines of text: the Documents kind.
    Document = 0xE8A5,
    /// An arrow down onto a line: Update, Downgrade and Download.
    Download = 0xE896,
    /// A pencil: Edit… and Modify….
    Edit = 0xE70F,
    /// An eraser: every Clear, which empties its box, and Clear filters.
    EraseTool = 0xE75C,
    /// A cross in a circle: a service that does not run, a drive that failed,
    /// and End task, which stands beside Cancel's thin cross.
    Error = 0xE783,
    /// An arrow leaving a box: Export results.
    Export = 0xEDE1,
    /// A window with a title bar: the app's memory in the status bar.
    Favicon = 0xE737,
    /// A folder in a window: Explore.
    FileExplorer = 0xEC50,
    /// A funnel: a panel's filter.
    Filter = 0xE71C,
    /// A closed folder: Copy folder, the Folders kind and the folders of the
    /// status bar's totals.
    Folder = 0xE8B7,
    /// An open folder: Open file location.
    FolderOpen = 0xE838,
    /// An arrow pointing right: the Forward command.
    Forward = 0xE72A,
    /// A hard drive: the Index page, and the file system driver's memory in
    /// the status bar.
    HardDrive = 0xEDA2,
    /// A question mark: Search syntax.
    Help = 0xE897,
    /// An "i" in a circle: Properties, About, and a state that asks for
    /// nothing.
    Info = 0xE946,
    /// A keyboard: the Keyboard page.
    KeyboardClassic = 0xE765,
    /// Two chain links: Copy path.
    Link = 0xE71B,
    /// A closed padlock: what Unlock leaves in place.
    Lock = 0xE72E,
    /// A page entering a folder: Move to folder…, and a move in the File
    /// operations window.
    MoveToFolder = 0xE8DE,
    /// Music notes: the Audio kind.
    MusicNote = 0xEC4F,
    /// A network cable: a server on the File operations page.
    Network = 0xE968,
    /// A folder with a star: New folder….
    NewFolder = 0xE8F4,
    /// A page with an arrow: Open.
    OpenFile = 0xE8E5,
    /// An arrow pointing left, into a bar at the left: hides the filter
    /// pane, which closes to the left.
    OpenPane = 0xE8A0,
    /// A box: the Archives kind.
    Package = 0xE7B8,
    /// A blank page: the Files kind and the files of the status bar's
    /// totals.
    Page = 0xE7C3,
    /// A clipboard: Paste.
    Paste = 0xE77F,
    /// Two bars: pauses a file operation.
    Pause = 0xE769,
    /// Two people: the Visibility page.
    People = 0xE716,
    /// A framed picture: the Pictures kind.
    Picture = 0xE8B9,
    /// A triangle pointing right: resumes a paused file operation, and
    /// continues an interrupted one.
    Play = 0xE768,
    /// Gears: the Service page, and a service in the Unlock dialog.
    Processing = 0xE9F5,
    /// A crescent moon: Dark mode, in the menu bar.
    QuietHours = 0xE708,
    /// A clock: a file operation that waits.
    Recent = 0xE823,
    /// An arrow turning forward: Multi-Rename's Next step.
    Redo = 0xE7A6,
    /// A circular arrow: Refresh.
    Refresh = 0xE72C,
    /// A minus: Remove.
    Remove = 0xE738,
    /// A text cursor in a box: Copy name.
    Rename = 0xE8AC,
    /// A memory card, on the File operations page.
    SDCard = 0xE7F1,
    /// A diskette: Apply.
    Save = 0xE74E,
    /// A magnifying glass: Find, Search in this folder and the Search page.
    Search = 0xE721,
    /// A square of dashed corners: Select all.
    SelectAll = 0xE8B3,
    /// A gear: Settings, and the General page.
    Settings = 0xE713,
    /// An outline shield: a button that asks for administrator permission.
    Shield = 0xEA18,
    /// A chip with contacts: an SSD on the File operations page.
    SmartcardVirtual = 0xE964,
    /// Two arrows in opposite directions: Replace.
    Switch = 0xE8AB,
    /// Two arrows in a circle: Settings > SSD wear, and a state that is about
    /// to change.
    Sync = 0xE895,
    /// Two pages side by side: Show Commander, and Keep both.
    TwoPage = 0xE89A,
    /// An arrow turning back: Reset and Reset all, Undo, and Don't save, which
    /// drops the changes.
    Undo = 0xE7A7,
    /// A wide arrow pointing up: an item that shows only with Shift.
    UpArrowShiftKey = 0xE752,
    /// An arrow up onto a line: Run first.
    Upload = 0xE898,
    /// A USB stick, on the File operations page.
    USB = 0xE88E,
    /// An open padlock: Unlock.
    Unlock = 0xE785,
    /// A film camera: the Videos kind.
    Video = 0xE714,
    /// An eye: View, a shown item on the Context menu page, and what the
    /// person sees on the Visibility page.
    View = 0xE890,
    /// Four squares: the All kind.
    ViewAll = 0xE8A9,
    /// A triangle with an exclamation mark: a state that needs the person,
    /// and in the Unlock dialog what can cost them work and what did not
    /// come free.
    Warning = 0xE7BA,
}

impl Glyph {
    pub(crate) const ALL: [Glyph; 74] = [
        Glyph::Accept,
        Glyph::Add,
        Glyph::Back,
        Glyph::BackToWindow,
        Glyph::BulletedList,
        Glyph::Cancel,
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
        Glyph::Switch,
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
        char::from_u32(self as u32).expect("every value is a character of the icon font")
    }

    /// The number a Windows control keeps for it as an item's data, which
    /// is never 0, so 0 means no icon.
    pub(crate) fn data(self) -> usize {
        self as usize
    }

    /// The glyph whose [`Self::data`] is `data`, if any.
    pub(crate) fn from_data(data: usize) -> Option<Glyph> {
        Glyph::ALL.into_iter().find(|glyph| glyph.data() == data)
    }
}
