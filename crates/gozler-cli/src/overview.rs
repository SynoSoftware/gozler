//! The overview that bare `gozler` prints: the version, what gozler does, the
//! state of the gozler service with what starts it, and the commands to begin
//! with. Each row starts with a label in one column, so a reader finds a row
//! without reading the others.

use gozler_core::escompat::{CLI_PROGRAM, version};
use gozler_core::output::bytes;
use gozler_core::output::style::{ColorToken, paint};
use gozler_core::output::table::grouped;

use crate::failure::{problem, repair_lines, state};
use gozler_client::NotRunning;

/// What gozlerd reports about the index.
pub(crate) struct Index {
    pub(crate) volumes: usize,
    pub(crate) ready: usize,
    /// The volumes that are being indexed. One that is neither ready nor
    /// building is offline or failed, which waiting does not end.
    pub(crate) building: usize,
    pub(crate) entries: u64,
    /// The total size of the files whose size is known.
    pub(crate) size: u64,
    /// Some files' sizes are unknown, because a volume's size and date pass
    /// stopped, so `size` leaves them out.
    pub(crate) some_sizes_unknown: bool,
}

/// The state of the gozler service.
pub(crate) enum Service<'a> {
    Running(Index),
    /// Running or changing state, without its pipe yet.
    NotReady,
    NotRunning(&'a NotRunning),
}

const TAGLINE: &str = "Find any file on your NTFS and ReFS drives by name, in milliseconds.";

/// The width of the label column, so every value starts at one column.
const LABEL: usize = 11;

/// The overview text, with ANSI colors when `color` is set.
pub(crate) fn render(service: &Service, color: bool) -> String {
    let mut out = Overview {
        text: String::new(),
        color,
    };
    out.paint(ColorToken::Strong, &format!("{CLI_PROGRAM} {}", version()));
    out.text.push('\n');
    out.text.push_str(TAGLINE);
    out.text.push_str("\n\n");

    out.label("Service");
    match service {
        Service::Running(index) => {
            let found = format!("{} files and folders", grouped(index.entries));
            if index.ready < index.volumes {
                let (state, ready, so_far) = if index.building > 0 {
                    ("Indexing", "", " so far")
                } else {
                    ("Incomplete", " ready", "")
                };
                out.paint(ColorToken::Warning, state);
                let volumes = if index.volumes == 1 {
                    "volume"
                } else {
                    "volumes"
                };
                out.text.push_str(&format!(
                    " · {} of {} {volumes}{ready} · {found}{so_far}\n",
                    index.ready, index.volumes
                ));
                if index.building == 0 {
                    out.label("Details");
                    out.paint(ColorToken::Primary, &format!("{CLI_PROGRAM} --status"));
                    out.text.push_str("  shows which volumes stopped\n");
                }
            } else {
                out.paint(ColorToken::Success, "Running");
                let mut size = bytes(index.size);
                if index.some_sizes_unknown {
                    size.push_str(" known");
                }
                out.text.push_str(&format!(" · {found} · {size}\n"));
            }
        }
        Service::NotReady => {
            out.paint(ColorToken::Warning, "Not ready");
            out.text.push('\n');
            out.label("Fix");
            out.text.push_str("Try again in a few seconds.\n");
        }
        Service::NotRunning(why) => {
            out.paint(ColorToken::Danger, state(why));
            out.text.push('\n');
            match why.repair() {
                Some(repair) => {
                    let (how, lines) = repair_lines(&repair);
                    out.label("Fix");
                    out.text.push_str(how);
                    out.text.push('\n');
                    for line in &lines {
                        out.command(line);
                    }
                }
                None => {
                    out.label("");
                    out.text.push_str(&problem(why));
                    out.text.push('\n');
                }
            }
        }
    }

    out.text.push('\n');
    out.label("Search");
    out.paint(
        ColorToken::Primary,
        &format!("{:<21}", format!("{CLI_PROGRAM} readme*.txt")),
    );
    out.text
        .push_str("Find .txt files that start with readme\n");
    out.label("Help");
    out.paint(ColorToken::Primary, &format!("{CLI_PROGRAM} -h"));
    out.text.push('\n');
    out.label("More");
    out.paint(ColorToken::Primary, &format!("{CLI_PROGRAM} --help"));
    // A blank line before the shell's next prompt.
    out.text.push_str("\n\n");
    out.text
}

struct Overview {
    text: String,
    color: bool,
}

impl Overview {
    fn paint(&mut self, token: ColorToken, text: &str) {
        paint(&mut self.text, token, text, self.color);
    }

    fn label(&mut self, label: &str) {
        self.paint(
            ColorToken::Muted,
            &format!("{:<LABEL$}", format!("  {label}")),
        );
    }

    /// A command alone on its line under the value column, so that it can
    /// be copied.
    fn command(&mut self, line: &str) {
        self.text.push_str(&" ".repeat(LABEL));
        self.paint(ColorToken::Primary, line);
        self.text.push('\n');
    }
}
