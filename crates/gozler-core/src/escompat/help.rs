//! The quick help and the full reference. The quick help is the examples,
//! so it fits one console screen; the full reference opens with the same
//! examples, because each option and function has its own row. It is
//! generated from the vocabulary tables: [`SWITCHES`], [`SORT_KEYS`],
//! [`SEARCH_FUNCTIONS`], the attribute [`LETTERS`] and [`ExitCode::ALL`], and
//! from this module's examples, search terms and notes, so a row added to a
//! table is a line of the full reference. [`search_syntax`] renders what of
//! it holds for the window's search box. `--diff` lists [`DEPARTURES`], the
//! one place where the help compares gozler with es and Everything.

use super::argv::{Group, HelpScreen, SORT_KEYS, SWITCHES, Spelling, match_native, match_switch};
use super::{CLI_PROGRAM, ExitCode, SERVICE_PROGRAM};
use crate::attributes::LETTERS;
use crate::output::style::{ColorToken, paint};
use crate::query::parse::SEARCH_FUNCTIONS;
use std::sync::OnceLock;
use std::time::SystemTime;

/// When the running program was linked, which its `main` records.
static LINKED: OnceLock<SystemTime> = OnceLock::new();

/// Records when the running program was linked, for [`version`]. Each
/// program's `main` calls it first, because this crate is built once for
/// every program and so cannot know when each one was linked.
pub fn set_linked(linked: SystemTime) {
    let _ = LINKED.set(linked);
}

/// gozler's version, as `-version` prints it. A release build prints the
/// Cargo version. Every other build appends the local date and time its
/// program was linked, as `0.2.1 (2026-10-18 11:51)`, so a build from a
/// working tree cannot pass for the release, and two builds of one version
/// tell apart.
pub fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let version = env!("CARGO_PKG_VERSION");
        let linked = LINKED
            .get()
            .filter(|_| !cfg!(gozler_release))
            .and_then(|&linked| jiff::Timestamp::try_from(linked).ok());
        match linked {
            Some(linked) => format!(
                "{version} ({})",
                linked
                    .to_zoned(jiff::tz::TimeZone::system())
                    .strftime("%Y-%m-%d %H:%M")
            ),
            None => version.to_owned(),
        }
    })
}

/// The help screen a [`Command::Help`](super::Command::Help) asks for, with
/// ANSI colors when `color` is set. The full reference uses `columns`, or
/// 80 columns without a console, leaving one column free to avoid auto-wrap.
pub fn help(screen: HelpScreen, color: bool, columns: Option<usize>) -> String {
    let line_width = match screen {
        HelpScreen::Quick => LINE_WIDTH,
        HelpScreen::Full | HelpScreen::Diff => {
            columns.map_or(LINE_WIDTH, |width| width.saturating_sub(1).max(1))
        }
    };
    let mut out = Writer {
        text: String::new(),
        color,
        line_width,
    };
    let title = format!("{CLI_PROGRAM} {}", version());
    if screen != HelpScreen::Quick {
        out.wrap_usage(0, &title, Usage::Styled(ColorToken::Strong));
        out.wrap(0, "Instant file search for Windows NTFS and ReFS", 0);
    } else {
        paint(&mut out.text, ColorToken::Strong, &title, color);
        out.text
            .push_str(" - Instant file search for Windows NTFS and ReFS\n");
    }
    if screen != HelpScreen::Diff {
        out.text.push_str("Usage: ");
        out.wrap_usage(
            7,
            &format!("{CLI_PROGRAM} [options] [search terms]"),
            Usage::Command,
        );
    }
    match screen {
        HelpScreen::Quick => {
            out.text.push('\n');
            let examples: Vec<Entry> = EXAMPLES
                .iter()
                .map(|example| command(example.command_line(), example.text))
                .collect();
            out.render(&examples);
            out.text.push('\n');
            out.wrap(0, QUICK_QUOTING, 0);
            quick_exit_codes(&mut out.text, color);
            out.text
                .push_str("For every option, search function and exit code, run ");
            syntax(
                &mut out.text,
                &format!("{CLI_PROGRAM} --help"),
                Usage::Command,
                color,
            );
            out.text.push_str(".\n");
        }
        HelpScreen::Full => {
            out.text.push_str("\n  ");
            out.wrap(2, INTRO, 2);
            for section in full_sections() {
                out.render_section(&section);
            }
            out.render_notes(Reader::CommandLine);
            out.render_section(&exit_codes(&ExitCode::ALL));
        }
        HelpScreen::Diff => {
            out.text.push('\n');
            out.wrap(0, DIFF_INTRO, 0);
            for departure in DEPARTURES {
                out.render_departure(departure);
            }
        }
    }
    // A blank line before the shell's next prompt.
    out.text.push('\n');
    out.text
}

/// When to quote a term for the shell, which the examples show.
const QUICK_QUOTING: &str = "Put quotes around a term that contains `|`, `<`, `>` or `;`.";

const DIFF_INTRO: &str = "Where gozler breaks compatibility with es and Everything 1.5 on \
                          purpose: what gozler does, what they do, and why.";

/// A place where gozler breaks compatibility with es or Everything on
/// purpose, as `--diff` lists it. The rest of the help describes only
/// gozler, so each comparison with another program is written here once.
struct Departure {
    /// The command line without the program's name.
    typed: &'static str,
    gozler: &'static str,
    /// What es or Everything does, named first, and how to get that from
    /// gozler where it can.
    others: &'static str,
    why: &'static str,
}

const DEPARTURES: &[Departure] = &[
    Departure {
        typed: "",
        gozler: "Shows the version, whether the service is ready, and how to search",
        others: "es: lists every file",
        why: "A list of every file answers no question and fills the console",
    },
    Departure {
        typed: "report",
        gozler: "Shows at most 20 results, and warns and exits 10 when more match; \
                 `-n all` shows every match",
        others: "es: shows every match, and refuses `-n all`",
        why: "A forgotten `-n` on millions of files floods a console or an agent's context",
    },
    Departure {
        typed: "-get-result-count -n 5 report",
        gozler: "Counts every match",
        others: "es: counts at most 5",
        why: "A count that stops at the limit tells nothing",
    },
    Departure {
        typed: "\"ext:cs report\"",
        gozler: "Two terms: the .cs files whose names contain report",
        others: "es: one phrase, which no name holds",
        why: "Scripts and agents build the whole query as one string",
    },
    Departure {
        typed: "docs/DESIGN",
        gozler: "`/` separates folders, as `\\` does",
        others: "es: `/` is text, so this finds nothing",
        why: "Agents and Unix habits write `/`",
    },
    Departure {
        typed: "foo:bar",
        gozler: "Exits 4: no search function is named foo",
        others: "es: searches for the text, which no name holds",
        why: "An empty answer would look valid",
    },
    Departure {
        typed: "-path C:\\missing report",
        gozler: "Exits 4: the folder does not exist",
        others: "es: finds nothing and exits 0",
        why: "An empty answer reads as \"no such file\" when the folder is wrong",
    },
    Departure {
        typed: "-path C:\\a -path C:\\b report",
        gozler: "Searches below both folders",
        others: "es: searches below the last one only",
        why: "A folder that replaced the one before it would hide matches",
    },
    Departure {
        typed: "-version -no-such-option",
        gozler: "Exits 6: help and version answer only a command line that parses",
        others: "es: prints its version and never reads the options after it",
        why: "A script that probes for an option would pass on an older gozler",
    },
    Departure {
        typed: "-export-csv out.csv report",
        gozler: "Filename is the last column, dates are ISO 8601, and the file starts \
                 with a UTF-8 byte order mark; `-no-utf8-bom` leaves it out",
        others: "es: Filename comes first, dates use the system's format, and no mark",
        why: "Scripts read ISO dates in any locale, and Excel reads accented names \
              only after the mark",
    },
    Departure {
        typed: "report > list.txt",
        gozler: "Each result line ends with LF; CSV, TSV and TXT lines end with CR LF",
        others: "es: every line ends with CR LF",
        why: "Git Bash and other Unix tools, where agents run gozler, read a CR as the \
              last character of each path",
    },
    Departure {
        typed: "\"regex:^(?!test)\"",
        gozler: "Refuses the pattern: regular expressions have no look-around or \
                 back references",
        others: "es and Everything: run it, in their own dialect",
        why: "gozler's patterns run in linear time, so no pattern can hang the service",
    },
    Departure {
        typed: "folder:!docs",
        gozler: "The folders without docs in their names",
        others: "Everything 1.5: every file and folder except those folders; \
                 `!folder:docs` gives that",
        why: "Every type function reads `!` this way: `file:!docs` and `audio:!live` \
              stay within their type",
    },
    Departure {
        typed: "dm:lastweek",
        gozler: "The previous calendar week",
        others: "Everything 1.5: the last 7 days; `dm:<7days` gives that",
        why: "`lastmonth` and `lastyear` are calendar periods too, so `lastweek` reads \
              the same way",
    },
];

/// Writes the exit codes a script checks after a search that ran, in short;
/// the full reference gives each one's whole meaning.
fn quick_exit_codes(out: &mut String, color: bool) {
    let code = |out: &mut String, code: ExitCode| {
        paint(out, code.token(), &code.code().to_string(), color);
    };
    out.push_str("A search exits ");
    code(out, ExitCode::Complete);
    out.push_str(" when the results are complete, ");
    code(out, ExitCode::Incomplete);
    out.push_str(" if some may be missing,\nand ");
    code(out, ExitCode::Truncated);
    out.push_str(" if the result limit left some out.\n");
}

const INTRO: &str = "Find files and folders by name, path, size, date or attribute. \
     A result matches every search term. By default a search prints one full path per line, \
     at most 20 unless `-n` says otherwise, and writes warnings and errors to stderr.";

/// One example: a complete command line and what it finds.
struct Example {
    usage: &'static str,
    text: &'static str,
    /// The same search as typed in the window's search box, for an example
    /// that uses no option; [`search_syntax`] lists it.
    search_box: Option<&'static str>,
}

const fn example(usage: &'static str, text: &'static str) -> Example {
    Example {
        usage,
        text,
        search_box: None,
    }
}

impl Example {
    /// The whole command line, as the help prints it.
    fn command_line(&self) -> String {
        format!("{CLI_PROGRAM} {}", self.usage)
    }

    /// The example, which the window also lists as `query`.
    const fn typed(self, query: &'static str) -> Example {
        Example {
            search_box: Some(query),
            ..self
        }
    }
}

/// Command lines that work as typed in cmd and in PowerShell, each without
/// the program name that [`Example::command_line`] puts first.
const EXAMPLES: &[Example] = &[
    example("report", "Find names that contain report").typed("report"),
    example("readme*.txt", "Find .txt files that start with readme").typed("readme*.txt"),
    example("report !draft", "Find names with report but not draft").typed("report !draft"),
    example(r#""ext:cs;txt""#, "Find .cs and .txt files").typed("ext:cs;txt"),
    example(r"C:\repo\ *.cs", r"Find .cs files anywhere in C:\repo").typed(r"C:\repo\ *.cs"),
    example(
        "*.log dm:7days",
        "Find .log files changed in the last 7 days",
    )
    .typed("*.log dm:7days"),
    example(r#""size:>1gb""#, "Find files and folders larger than 1 GB").typed("size:>1gb"),
    example(r#""*.jpg|*.png""#, "Find .jpg and .png files").typed("*.jpg|*.png"),
    example("*.iso -sort size -n 10", "Show the 10 largest .iso files"),
    example("-n all report", "Show every match, not just the first 20"),
    example("-i README", "Find README but not readme"),
    example(
        "-export-csv out.csv ext:cs",
        "Save the .cs files to out.csv",
    ),
    example("--status", "Check whether the index is ready"),
];

/// Search terms as the program receives them, after the shell removes its
/// quotes.
const SEARCH_TERMS: &[(&str, &str)] = &[
    ("report", "Name contains report"),
    ("*.cs", "Whole name matches a wildcard, `*` or `?`"),
    ("\"two words\"", "Name contains the phrase"),
    ("!test", "Name does not contain test"),
    (
        "a|b",
        "Either term; `a|b c` finds names with a or b that also contain c",
    ),
    (
        "<a b>|<c d>",
        "Both a and b, or both c and d; `!<a b>` excludes a group",
    ),
    (r"C:\repo\", "Everything below that folder"),
    (
        r"docs\agents",
        r"Full path contains `docs\agents`; `/` works as `\` too",
    ),
    (r"C:\repo\*.cs", ".cs files below that folder"),
    (
        r".\src\",
        r"Everything below src in the current folder; `..\` works too",
    ),
    (
        r#""C:\Program Files (x86)\Microsoft""#,
        "A quoted path keeps its spaces",
    ),
    (
        r"*\node_modules\*",
        r"A wildcard with \ matches the whole full path",
    ),
    (
        r#"path:"C:\Program Files""#,
        "Quotes keep the spaces in a function's value",
    ),
];

/// How to type in cmd and PowerShell the search terms that a shell would
/// otherwise change, each command without its program name.
const QUOTING: &[(&str, &str)] = &[
    (
        r#""a|b""#,
        "Quote a term with |, <, > or ; in cmd and PowerShell",
    ),
    (
        r#"\"two words\""#,
        "Search for a phrase in cmd or Windows PowerShell 5.1",
    ),
    (
        r#"'"two words"'"#,
        "Search for a phrase in PowerShell 7.3 or later",
    ),
];

/// Which help a note is for. A note whose text holds for both is written
/// once, so the two helps cannot drift apart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reader {
    /// The full reference.
    CommandLine,
    /// The window's [`search_syntax`].
    SearchBox,
    Both,
}

/// The notes, each topic under its own title, so a reader finds a rule by
/// its topic. Results and exit codes come last, beside the exit codes.
/// `{service}` stands for [`SERVICE_PROGRAM`], which [`Writer::render_notes`] writes.
const NOTES: &[(&str, &[(Reader, &str)])] = &[
    (
        "Notes on the command line:",
        &[
            (
                Reader::CommandLine,
                "Single-dash options also accept `/`, and dashes inside their names are \
                 optional. Write double-dash options exactly as listed. \
                 A `/` word that names an option is that option, as `/p` is \
                 `-p`, so write a relative path without a leading `/`, as in `docs/agents`.",
            ),
            (
                Reader::CommandLine,
                "A space separates terms even inside one argument, so the single argument \
                 `\"ext:cs report\"` is two terms. A `--` alone is search text, not the end \
                 of the options.",
            ),
            (
                Reader::CommandLine,
                "In `/a`, each `-` applies only to the letter after it: `/a-h-s` excludes \
                 hidden and system items, while `/a-hs` excludes hidden items and requires \
                 system ones.",
            ),
            (
                Reader::CommandLine,
                "When `--leave-out` and `--leave-in` name folders above a result, the nearest \
                 one decides. If one folder is named twice, the last one wins. They test \
                 where each result really is: a link into a left-out folder does not bring \
                 its files back, and a link inside one does not leave out what it leads to. \
                 A folder that does not exist leaves nothing out.",
            ),
        ],
    ),
    (
        "Notes on search syntax:",
        &[
            (
                Reader::SearchBox,
                "The Match list decides how a plain name term matches. The descriptions \
                 here say \"contains\", as Anywhere matches; the default, Start of words, \
                 matches only where a word of the name starts.",
            ),
            (
                Reader::Both,
                "Use `<` and `>` to group expressions, and `!` to exclude a group. \
                 Put a space after an unquoted regular expression before a closing `>`, \
                 or quote the expression, so `>` is not read as part of the pattern. \
                 A query has a limit on how deeply groups nest and on how many terms it \
                 expands to.",
            ),
            (
                Reader::CommandLine,
                r"`regex:` and `-r` use Rust regular expressions, without look-around or backreferences. A pattern matches the name; with `-p`, or when it contains `\\`, it matches the full path, whose separators are `\`, so write `\\` or `[\\/]` for a separator. `|` and `!` inside a pattern belong to the expression.",
            ),
            (
                Reader::SearchBox,
                r"With Regular expression in the Match list, the whole search box is one pattern. `regex:` and that pattern use Rust regular expressions, without look-around or backreferences. A pattern matches the name; with Match path, or when it contains `\\`, it matches the full path, whose separators are `\`, so write `\\` or `[\\/]` for a separator.",
            ),
            (
                Reader::CommandLine,
                "A search exits 4 for an unknown search function, such as `unknown:`, for an \
                 empty group, and for a `<` or `>` without its pair.",
            ),
        ],
    ),
    (
        "Notes on sizes and dates:",
        &[
            (
                Reader::Both,
                "Sizes use 1,024-based units: `size:1kb` and `size:=1kb` both mean exactly \
                 1,024 bytes. Use comparisons or a range such as `size:1kb..2kb` for other sizes.",
            ),
            (
                Reader::Both,
                "Unknown sizes and dates never match numeric or date comparisons, even \
                 after `!`. Use `size:unknown`, `dm:unknown`, `dc:unknown` or `rc:unknown` to \
                 find them. \
                 A folder whose size is only partly known also matches `size:unknown`.",
            ),
            (
                Reader::CommandLine,
                "A folder's size is the total of the known sizes of the files below it, \
                 and each name of a hard-linked file counts. `size:`, `-size` and `-sort size` \
                 use it. `-get-total-size` and `-get-folder-size` add only files, not folder \
                 sizes, so no file is counted twice.",
            ),
            (
                Reader::CommandLine,
                "Files whose size or date Windows did not report add nothing to the size \
                 totals, with no warning.",
            ),
            (
                Reader::Both,
                "Dates use local time. `today`, `yesterday` and `tomorrow` are calendar days. \
                 `this`, `last` and `next` before `week`, `month` or `year` select a calendar \
                 period; weeks start on the first day set in Windows. `current` means `this`, \
                 `past` and `prev` mean `last`, and `coming` means `next`. \
                 `7days`, `1week`, `last7days` and `1w` count back 7 times 24 hours from the \
                 start of the search, `10minutes`, `2h` and `30s` count back the same way, and \
                 `1mo` and `2years` count back on the calendar. A comparison of such a value \
                 compares ages: `dm:<30days` finds files changed in the last 30 days, and \
                 `dm:>30days` older ones.",
            ),
        ],
    ),
    (
        "Notes on output:",
        &[
            (
                Reader::CommandLine,
                "Dates print as ISO 8601 in local time, whatever the locale. Plain output \
                 groups the digits of a size with commas; CSV and TSV print plain bytes. \
                 Attributes print as letters, such as HA, and in CSV and TSV as their \
                 FILE_ATTRIBUTE_* number, such as 34.",
            ),
            (
                Reader::CommandLine,
                concat!(
                    "JSON search results include readable local `mtime` and `created` dates \
                     beside `mtime_ft` and `created_ft`. JSON leaves out an unknown date. `total` \
                     counts every match, and `more` is true when the limit left out \
                     matching rows, so `--json -n 0` counts matches without rows. Check \
                     `volumes_incomplete`, `metadata_pending`, `writes_partial` and the exit \
                     code before treating an answer as complete. Warnings and errors go to stderr, not \
                     into JSON. See ",
                    env!("CARGO_PKG_REPOSITORY"),
                    "/blob/main/docs/JSON.md for fields and script examples."
                ),
            ),
        ],
    ),
    (
        "Notes on results and exit codes:",
        &[
            (
                Reader::CommandLine,
                "SYSTEM, and the users and groups that `{service} see-every-file` lists, see \
                 every file, unless the search has `--my-permissions`. Everyone else sees only \
                 the files in folders they can open.",
            ),
            (
                Reader::CommandLine,
                "When the result limit leaves matches out, a search writes the shown and \
                 total counts to stderr and exits 10. `-export-*` writes every match unless \
                 you give `-n`, and `-get-result-count` and the size totals count every \
                 match.",
            ),
            (
                Reader::CommandLine,
                "When a volume in scope is indexing, rescanning, offline or failed, or the \
                 search on a volume stops at its time limit, a search prints the results it \
                 has, warns on stderr and exits 2. With `-path`, scope \
                 includes volumes reached through folder mounts and links. When `-path`, \
                 `-parent-path` and `-get-folder-size` name several folders, a folder that \
                 does not exist, is on no indexed volume or is not in the index is left \
                 out: the search covers the others, warns on stderr and exits 2. \
                 A search with `writes:` or `written:` also exits 2 until the service has \
                 counted writes for an hour, and so does a search with a part that an older \
                 service cannot read. When the last build of the index could not read all of a \
                 volume, some names, sizes and dates are missing, and every search that \
                 reaches the volume exits 2 until Rebuild all in Settings > Index reads it \
                 again. `--status` exits 2 \
                 when any volume is not ready or could not be read completely. \
                 With both `--status` and `--server-version`, the last report wins.",
            ),
            (
                Reader::CommandLine,
                "When several exit codes apply, the most serious wins: a failure, then 2, \
                 then 9 or 10, then 0. So a search with no matches exits 2 while a \
                 volume in scope is indexing, because matches may still appear.",
            ),
        ],
    ),
];

/// The full reference's option sections, in the order it lists them.
const GROUPS: [(Group, &str); 5] = [
    (Group::Search, "Search options:"),
    (Group::LimitAndSort, "Limit and sort:"),
    (Group::Output, "Output:"),
    (Group::Totals, "Totals:"),
    (Group::Other, "Other options:"),
];

/// A titled list of help entries, generated from one table.
struct Section {
    title: &'static str,
    entries: Vec<Entry>,
}

/// One help line: what to type, and what it does.
struct Entry {
    usage: String,
    text: &'static str,
    usage_kind: Usage,
    /// The other names of an option or search function, which follow the
    /// description, so the usage column holds one name to scan.
    aliases: Vec<String>,
}

#[derive(Clone, Copy)]
enum Usage {
    Expression,
    Command,
    Options,
    Styled(ColorToken),
}

/// The examples that use no option, the search terms, the search functions,
/// the attribute letters and the notes for a search box, without color: what
/// a search box accepts, with nothing about options, shell quoting or exit
/// codes. Its rows are the full reference's, except the notes about the
/// window's own match controls.
pub fn search_syntax() -> String {
    let examples = EXAMPLES
        .iter()
        .filter_map(|example| {
            example
                .search_box
                .map(|query| entry(query.to_string(), example.text))
        })
        .collect();
    let mut out = Writer {
        text: String::new(),
        color: false,
        line_width: LINE_WIDTH,
    };
    for section in [
        section("Examples:", examples),
        search_terms("Search terms:"),
        search_functions(),
        attribute_letters("Attribute letters:"),
    ] {
        out.render_section(&section);
    }
    out.render_notes(Reader::SearchBox);
    // Each section starts with a blank line, which the first one does not
    // need.
    out.text.remove(0);
    out.text
}

/// The full reference's sections above its notes and exit codes.
fn full_sections() -> Vec<Section> {
    let examples = EXAMPLES
        .iter()
        .map(|example| command(example.command_line(), example.text))
        .collect();
    let mut sections = vec![
        section("Examples:", examples),
        search_terms("Search syntax (after the shell removes its quotes):"),
        section(
            "Quoting in the shell:",
            QUOTING
                .iter()
                .map(|&(usage, text)| command(format!("{CLI_PROGRAM} {usage}"), text))
                .collect(),
        ),
        search_functions(),
        attribute_letters("Attribute letters (for attrib: and /a):"),
    ];
    for (group, title) in GROUPS {
        let options = SWITCHES
            .iter()
            .filter(|switch| switch.group == group)
            .map(|switch| {
                let (usage, aliases) = switch_usage(&switch.spelling);
                Entry {
                    usage_kind: Usage::Options,
                    aliases,
                    ..entry(usage, switch.help)
                }
            })
            .collect();
        sections.push(section(title, options));
        if group == Group::LimitAndSort {
            sections.push(section(
                "Sort keys (for -sort KEY and -sort-KEY):",
                SORT_KEYS
                    .iter()
                    .map(|row| entry(row.names.join(", "), row.help))
                    .collect(),
            ));
        }
    }
    sections
}

fn search_terms(title: &'static str) -> Section {
    section(title, pairs(SEARCH_TERMS))
}

fn search_functions() -> Section {
    section(
        "Search functions:",
        SEARCH_FUNCTIONS
            .iter()
            .map(|function| {
                let (first, others) = function
                    .names
                    .split_first()
                    .expect("every search function has a name");
                Entry {
                    aliases: others.iter().map(|name| format!("{name}:")).collect(),
                    ..entry(format!("{first}:{}", function.example), function.help)
                }
            })
            .collect(),
    )
}

fn attribute_letters(title: &'static str) -> Section {
    section(
        title,
        LETTERS
            .iter()
            .map(|row| entry(row.letter.to_string(), row.meaning))
            .collect(),
    )
}

/// The entries of a table of usages and their texts.
fn pairs(table: &[(&str, &'static str)]) -> Vec<Entry> {
    table
        .iter()
        .map(|&(usage, text)| entry(usage.to_string(), text))
        .collect()
}

fn exit_codes(codes: &[ExitCode]) -> Section {
    section(
        "Exit codes:",
        codes
            .iter()
            .map(|&code| Entry {
                usage_kind: Usage::Styled(code.token()),
                ..entry(code.code().to_string(), code.meaning())
            })
            .collect(),
    )
}

/// An entry whose usage is text the reader types.
fn entry(usage: String, text: &'static str) -> Entry {
    Entry {
        usage,
        text,
        usage_kind: Usage::Expression,
        aliases: Vec::new(),
    }
}

fn command(usage: String, text: &'static str) -> Entry {
    Entry {
        usage_kind: Usage::Command,
        ..entry(usage, text)
    }
}

fn section(title: &'static str, entries: Vec<Entry>) -> Section {
    Section { title, entries }
}

/// The usage of a switch the help lists, such as `-n N`, and its other
/// names, such as `-max-results`.
fn switch_usage(spelling: &Spelling) -> (String, Vec<String>) {
    match spelling {
        Spelling::Es { names, action } => {
            let param = action.param().map(|p| format!(" {p}")).unwrap_or_default();
            let (first, others) = names.split_first().expect("every switch has a name");
            let aliases = others.iter().map(|name| format!("-{name}")).collect();
            (format!("-{first}{param}"), aliases)
        }
        Spelling::Family { usage, .. } => ((*usage).to_string(), Vec::new()),
        Spelling::Native { name, action } => {
            let param = action.param().map(|p| format!(" {p}")).unwrap_or_default();
            (format!("--{name}{param}"), Vec::new())
        }
    }
}

/// The quick help, the `--status` notes and text that no console shows fit an
/// 80-column console.
pub(crate) const LINE_WIDTH: usize = 79;

/// Text for a console: what is written so far, whether to color it and the
/// width its lines wrap to.
pub(crate) struct Writer {
    pub(crate) text: String,
    pub(crate) color: bool,
    pub(crate) line_width: usize,
}

impl Writer {
    /// Writes the section's title and its entries, after a blank line.
    fn render_section(&mut self, section: &Section) {
        self.text.push('\n');
        self.wrap_usage(0, section.title, Usage::Styled(ColorToken::Strong));
        self.render(&section.entries);
    }

    /// Writes the notes for `reader` and for both helps, each topic that has
    /// any after a blank line and its title.
    fn render_notes(&mut self, reader: Reader) {
        for &(title, notes) in NOTES {
            let notes: Vec<String> = notes
                .iter()
                .filter(|(note_reader, _)| [reader, Reader::Both].contains(note_reader))
                .map(|&(_, note)| note.replace("{service}", SERVICE_PROGRAM))
                .collect();
            if notes.is_empty() {
                continue;
            }
            self.text.push('\n');
            self.wrap_usage(0, title, Usage::Styled(ColorToken::Strong));
            for note in notes {
                self.text.push_str("  - ");
                self.wrap(4, &note, 4);
            }
        }
    }

    /// Writes a departure: its command line, then what gozler does, what the
    /// others do and why, each on lines of its own.
    fn render_departure(&mut self, departure: &Departure) {
        self.text.push_str("\n  ");
        let command = format!("{CLI_PROGRAM} {}", departure.typed);
        self.wrap_usage(2, command.trim_end(), Usage::Command);
        for line in [
            format!("{CLI_PROGRAM}: {}", departure.gozler),
            departure.others.to_owned(),
            format!("Why: {}", departure.why),
        ] {
            self.text.push_str("      ");
            self.wrap(6, &line, 6);
        }
    }

    /// Uses one description column for the whole section, stacking every row
    /// when the longest usage would leave less than 24 columns for
    /// descriptions. A stacked description is indented below its usage, so
    /// the usages stand out when the reader scans the section. A row's other
    /// names follow its description on a line of their own.
    fn render(&mut self, entries: &[Entry]) {
        let width = entries.iter().map(|e| e.usage.len()).max().unwrap_or(0) + 2;
        let longest = entries
            .iter()
            .flat_map(|entry| {
                let aliases = entry.aliases.iter().map(|alias| alias.len() + 1);
                entry.text.split(' ').map(word_width).chain(aliases)
            })
            .max()
            .unwrap_or(0);
        let stacked = 2 + width + longest.max(24) > self.line_width;
        let indent = if stacked { 6 } else { 2 + width };
        for entry in entries {
            self.text.push_str("  ");
            if stacked {
                self.wrap_usage(2, &entry.usage, entry.usage_kind);
                self.text.push_str(&" ".repeat(indent));
            } else {
                syntax(&mut self.text, &entry.usage, entry.usage_kind, self.color);
                self.text.push_str(&" ".repeat(width - entry.usage.len()));
            }
            let mut description = self.plain();
            description.wrap(indent, entry.text, indent);
            if !entry.aliases.is_empty() {
                description.text.push_str(&" ".repeat(indent));
                let aliases = format!("Other names: {}", entry.aliases.join(", "));
                description.wrap(indent, &aliases, indent);
            }
            paint(
                &mut self.text,
                ColorToken::Muted,
                &description.text,
                self.color,
            );
        }
    }

    /// An empty writer of the same width without color.
    fn plain(&self) -> Writer {
        Writer {
            text: String::new(),
            color: false,
            line_width: self.line_width,
        }
    }

    fn wrap_usage(&mut self, column: usize, text: &str, usage: Usage) {
        let mut wrapped = self.plain();
        wrapped.wrap(column, text, column);
        syntax(&mut self.text, &wrapped.text, usage, self.color);
    }

    /// Appends `text` word-wrapped to the line width, starting at `column` of
    /// the current line, with every line after the first indented by `indent`
    /// spaces.
    ///
    /// Text between backticks is text the reader types, such as `` `-n` ``:
    /// the backticks are dropped, and the text is colored when the writer
    /// colors.
    pub(crate) fn wrap(&mut self, column: usize, text: &str, indent: usize) {
        let mut column = column;
        let mut at_line_start = true;
        let mut typed = false;
        for word in text.split(' ') {
            let width = word_width(word);
            if !at_line_start && column + 1 + width > self.line_width {
                self.text.push('\n');
                self.text.push_str(&" ".repeat(indent));
                column = indent;
                at_line_start = true;
            }
            if !at_line_start {
                self.text.push(' ');
                column += 1;
            }
            for (i, part) in word.split('`').enumerate() {
                if i > 0 {
                    typed = !typed;
                }
                if typed {
                    syntax(&mut self.text, part, Usage::Command, self.color);
                } else {
                    self.text.push_str(part);
                }
            }
            column += width;
            at_line_start = false;
        }
        self.text.push('\n');
    }
}

fn syntax(out: &mut String, text: &str, usage: Usage, color: bool) {
    if !color {
        out.push_str(text);
        return;
    }
    if let Usage::Styled(token) = usage {
        let code = text.trim_end_matches(char::is_whitespace);
        paint(out, token, code, color);
        out.push_str(&text[code.len()..]);
        return;
    }
    let mut parameter = None;
    let mut quote = None;
    let mut quoted_token = None;
    for part in text.split_inclusive(char::is_whitespace) {
        let word = part.trim_end_matches(char::is_whitespace);
        let bare = word.trim_end_matches(',');
        let option =
            if quote.is_none() && parameter.is_none() && !matches!(usage, Usage::Expression) {
                bare.strip_prefix("--")
                    .and_then(match_native)
                    .or_else(|| bare.strip_prefix(['-', '/']).and_then(match_switch))
            } else {
                None
            };
        let token = if quote.is_some() {
            quoted_token
        } else if parameter.is_some() {
            Some(match parameter {
                Some("DIR" | "PATH") => ColorToken::Path,
                _ => ColorToken::Value,
            })
        } else if word == CLI_PROGRAM && matches!(usage, Usage::Command) {
            Some(ColorToken::Executable)
        } else if option.is_some()
            || matches!(usage, Usage::Options) && bare.starts_with(['-', '/'])
        {
            Some(ColorToken::Primary)
        } else if crate::winpath::is_absolute(word.trim_matches(['\'', '"'])) {
            Some(ColorToken::Path)
        } else {
            None
        };
        if let Some(token) = token {
            paint(out, token, word, color);
        } else {
            out.push_str(word);
        }
        out.push_str(&part[word.len()..]);
        let mut escaped = false;
        for c in word.chars() {
            if !escaped && matches!(c, '\'' | '"') {
                if quote == Some(c) {
                    quote = None;
                    quoted_token = None;
                } else if quote.is_none() {
                    quote = Some(c);
                    quoted_token = token;
                }
            }
            escaped = c == '\\' && !escaped;
        }
        if quote.is_none() && !word.is_empty() {
            parameter = option.and_then(|action| action.param());
        }
    }
}

fn word_width(word: &str) -> usize {
    word.chars().filter(|&c| c != '`').count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::escompat::{Command, parse_argv};
    use crate::query::{ParseOptions, ParsedQuery, QueryError, QueryStart, Test, parse_query_with};

    fn argv(tokens: &[&str]) -> Vec<String> {
        tokens.iter().map(ToString::to_string).collect()
    }

    /// Splits a command line into arguments as Windows does for a program,
    /// for the quoting the examples use: `"` groups spaces and is removed,
    /// and `\"` is a literal `"`.
    fn command_line_args(line: &str) -> Vec<String> {
        let (mut args, mut arg, mut quoted) = (Vec::new(), String::new(), false);
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if chars.peek() == Some(&'"') => {
                    chars.next();
                    arg.push('"');
                }
                '"' => quoted = !quoted,
                ' ' if !quoted => {
                    if !arg.is_empty() {
                        args.push(std::mem::take(&mut arg));
                    }
                }
                c => arg.push(c),
            }
        }
        if !arg.is_empty() {
            args.push(arg);
        }
        args
    }

    /// `query` parsed in `C:\repo`, as gozler parses it, so relative paths
    /// and `dm:` values resolve.
    fn parse(query: &str) -> Result<ParsedQuery, QueryError> {
        let start = QueryStart {
            week_start: jiff::civil::Weekday::Monday,
            now: jiff::Timestamp::UNIX_EPOCH,
            time_zone: jiff::tz::TimeZone::UTC,
        };
        let options = ParseOptions {
            working_dir: Some(r"C:\repo"),
            query_start: Some(&start),
            ..ParseOptions::default()
        };
        parse_query_with(query, options)
    }

    /// The forms each row of the full reference's section whose title starts
    /// with `title` lists, joined with `, `: its usage, then each other name
    /// with the usage's value, as `-count N` beside `-n N`, or `whole:readme.txt`
    /// beside `wfn:readme.txt`.
    fn entries(title: &str) -> Vec<String> {
        full_sections()
            .into_iter()
            .find(|section| section.title.starts_with(title))
            .unwrap_or_else(|| panic!("the full reference has a {title} section"))
            .entries
            .into_iter()
            .map(|entry| {
                let mut forms = vec![entry.usage.clone()];
                for alias in &entry.aliases {
                    let form = if alias.ends_with(':') {
                        let value = entry.usage.split_once(':').map_or("", |(_, value)| value);
                        format!("{alias}{value}")
                    } else {
                        match entry.usage.split_once(' ') {
                            Some((_, param)) => format!("{alias} {param}"),
                            None => alias.clone(),
                        }
                    };
                    forms.push(form);
                }
                forms.join(", ")
            })
            .collect()
    }

    /// A search that searches no text: a listed switch the parser does not
    /// know would fail, or with `/` become search text. A switch may add a
    /// function, as `/ad` adds `folder:`.
    fn assert_switch_parses(tokens: &[&str]) {
        match parse_argv(&argv(tokens)) {
            Ok(Command::Run(plan)) => {
                let parsed = parse(&plan.query).unwrap_or_else(|e| panic!("{tokens:?}: {e}"));
                assert!(
                    parsed.is_text_empty(),
                    "{tokens:?} searches {:?}",
                    plan.query
                );
            }
            Ok(Command::Help(_) | Command::Version) => {}
            Ok(Command::Overview) => panic!("the help lists no empty command line"),
            Err(fatal) => panic!("{tokens:?}: {fatal}"),
        }
    }

    /// Every switch, sort key, search function, search term and example the
    /// full reference lists parses as the help describes it, so the help
    /// cannot list something gozler refuses or searches as text. The quick
    /// help lists a subset of the same rows.
    #[test]
    fn everything_the_help_lists_parses() {
        let sort_keys: Vec<String> = entries("Sort keys")
            .iter()
            .flat_map(|names| names.split(", ").map(str::to_string).collect::<Vec<_>>())
            .collect();
        for key in &sort_keys {
            for suffix in ["", "-ascending", "-descending"] {
                assert_switch_parses(&["-sort", &format!("{key}{suffix}")]);
                assert_switch_parses(&[&format!("-sort-{key}{suffix}")]);
            }
        }

        let options: Vec<String> = GROUPS
            .iter()
            .flat_map(|(_, title)| entries(title))
            .collect();
        assert_eq!(
            options.len(),
            SWITCHES.len(),
            "every switch is in a group the full reference lists"
        );
        let switch_forms: Vec<String> = options
            .iter()
            .flat_map(|usage| usage.split(", ").map(str::to_string).collect::<Vec<_>>())
            .collect();
        let letters = entries("Attribute letters");
        for form in &switch_forms {
            let mut tokens: Vec<&str> = form.split(' ').collect();
            match tokens.get(1).copied() {
                None if form.contains("KEY") => {
                    for key in &sort_keys {
                        assert_switch_parses(&[&form.replace("KEY", key)]);
                    }
                    continue;
                }
                None if form.contains("LETTERS") => {
                    for letter in &letters {
                        assert_switch_parses(&[&form.replace("LETTERS", letter)]);
                    }
                    continue;
                }
                None => {}
                Some("N") => tokens[1] = "5",
                Some("MS") => tokens[1] = "1000",
                Some("DIR") => tokens[1] = r"C:\repo",
                Some("PATH") => tokens[1] = r"C:\repo\x",
                Some("FILE") => tokens[1] = "out.csv",
                Some("KEY") => tokens[1] = "name",
                Some("PATTERN") => tokens[1] = r"^test\d+\.cs$",
                Some(param) => panic!("{form}: the test has no value for {param}"),
            }
            assert_switch_parses(&tokens);
        }

        let searched_as_text = |parsed: &ParsedQuery| {
            parsed
                .clauses
                .iter()
                .flat_map(|clause| &clause.terms)
                .any(|term| matches!(&term.test, Test::Name(name) if name.contains(':')))
        };
        for usage in entries("Search functions") {
            for form in usage.split(", ") {
                let parsed = parse(form).unwrap_or_else(|e| panic!("{form}: {e}"));
                assert!(
                    !searched_as_text(&parsed),
                    "{form} is searched as text, not as a function"
                );
            }
        }

        for term in entries("Search syntax") {
            let parsed = parse(&term).unwrap_or_else(|e| panic!("{term}: {e}"));
            assert!(!parsed.clauses.is_empty(), "{term} searches for nothing");
            assert!(
                !searched_as_text(&parsed),
                "{term} searches a function as text"
            );
        }

        // The window's form of an example is the query its command line
        // gives, so the two cannot drift apart.
        for example in EXAMPLES {
            let usage = example.usage;
            let args = command_line_args(&example.command_line());
            assert_eq!(args[0], "gozler", "{usage}");
            match parse_argv(&args[1..]) {
                Ok(Command::Run(plan)) => {
                    parse(&plan.query).unwrap_or_else(|e| panic!("{usage}: {e}"));
                    if let Some(query) = example.search_box {
                        assert_eq!(plan.query, query, "{usage}");
                    }
                }
                other => panic!("{usage}: {other:?}"),
            }
        }
    }

    /// Alias lists fit the console; the guide URL stays intact for copying even
    /// in a narrower console. Colors preserve text and alignment.
    #[test]
    fn color_changes_no_text_or_alignment() {
        for (screen, columns) in [
            (HelpScreen::Quick, None),
            (HelpScreen::Full, Some(30)),
            (HelpScreen::Full, Some(60)),
            (HelpScreen::Full, None),
            (HelpScreen::Full, Some(120)),
            (HelpScreen::Diff, Some(30)),
            (HelpScreen::Diff, None),
        ] {
            let plain = help(screen, false, columns);
            let colored = help(screen, true, columns);
            let line_width = columns.unwrap_or(80) - 1;
            assert!(!plain.contains('\x1b'));
            if screen == HelpScreen::Quick {
                assert!(
                    plain.lines().count() <= 23,
                    "quick help leaves room for the command and prompt"
                );
            }
            for line in plain.lines() {
                // A word longer than the line, such as the JSON guide's URL
                // or `child-folder-date-modified:`, stays whole on its own.
                let one_word = !line.trim().contains(' ');
                assert!(
                    line.chars().count() <= line_width || one_word,
                    "{screen:?} at {line_width} columns: {line}"
                );
            }
            if columns == Some(120) {
                assert!(plain.lines().any(|line| line.chars().count() > 79));
            }
            assert!(colored.starts_with("\x1b[1mgozler "));
            assert!(colored.contains("\x1b[1;94mgozler\x1b[0m report"));
            assert!(colored.contains("\x1b[36m-n\x1b[0m"));
            assert!(colored.contains("\x1b[33mout.csv\x1b[0m"));
            if screen != HelpScreen::Diff {
                assert!(colored.contains("\x1b[33m10\x1b[0m"));
                assert!(colored.contains("\x1b[32mC:\\repo\\\x1b[0m *.cs"));
                assert!(colored.contains("\x1b[32m0\x1b[0m"));
                assert!(colored.contains("\x1b[33m2\x1b[0m"));
            }
            if screen == HelpScreen::Full {
                assert!(colored.contains("\x1b[1mExamples:\x1b[0m\n"));
                assert!(colored.contains("\x1b[31m4\x1b[0m"));
            }
            let mut stripped = String::new();
            let mut in_code = false;
            for c in colored.chars() {
                match c {
                    '\x1b' => in_code = true,
                    'm' if in_code => in_code = false,
                    c if !in_code => stripped.push(c),
                    _ => {}
                }
            }
            assert!(!in_code, "every ANSI sequence is complete");
            assert_eq!(stripped, plain, "{screen:?}");
        }
    }

    #[test]
    fn descriptions_use_one_column_or_stack_the_whole_section() {
        let entries = [
            command("gozler report".into(), "Find reports"),
            command("gozler -export-csv out.csv ext:cs".into(), "Save C# files"),
        ];
        let rendered = |line_width| {
            let mut out = Writer {
                text: String::new(),
                color: false,
                line_width,
            };
            out.render(&entries);
            out.text
        };
        let wide = rendered(119);
        let lines: Vec<_> = wide.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].find("Find"), lines[1].find("Save"));

        assert_eq!(
            rendered(50),
            "  gozler report\n      Find reports\n  gozler -export-csv out.csv ext:cs\n      Save C# files\n"
        );
    }

    #[test]
    fn quoted_values_keep_their_color_without_coloring_search_expressions() {
        let mut out = String::new();
        syntax(
            &mut out,
            r#"gozler -path "C:\My Files" -r "two -n words" ext:cs"#,
            Usage::Command,
            true,
        );
        assert_eq!(
            out,
            concat!(
                "\x1b[1;94mgozler\x1b[0m \x1b[36m-path\x1b[0m ",
                "\x1b[32m\"C:\\My\x1b[0m \x1b[32mFiles\"\x1b[0m ",
                "\x1b[36m-r\x1b[0m \x1b[33m\"two\x1b[0m ",
                "\x1b[33m-n\x1b[0m \x1b[33mwords\"\x1b[0m ext:cs"
            )
        );
    }
}
