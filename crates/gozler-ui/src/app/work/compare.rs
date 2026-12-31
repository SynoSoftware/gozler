//! The compare window's worker (DESIGN.md: Compare by content): it chooses
//! the two files, reads and compares them, builds the RTF of the sides'
//! rows that changed, runs the comparison tool, saves edited files, and
//! runs Find. The window's thread never reads a file.

use crate::core::compare::rtf::{self, Font, Palette, Patch, Style, row_rtf};
use crate::core::compare::{
    self, Chosen, LINES_LIMIT, MARKS_LIMIT, Matching, Needle, SHOWN_LIMIT, Shown, ShownRows, Text,
};
use crate::core::compare_window::session::{
    AlignInput, Compared, Content, Fresh, HexFound, Request, SaveFile, Stamp, View,
};
use crate::core::compare_window::{Note, fold_text};
use crate::core::open::{Entries, compare_command};
use crate::core::panel::Side;
use crate::core::text::Strings;
use crate::core::viewer::{Encoding, HEX_ROW_BYTES, Mode, choose_mode, hex_row, offset_digits};
use crate::core::work::{Replacement, Retirement};
use crate::win::compare::{SaveFailure, exists, open_shared, save_file, stamp, stamp_of};
use crate::win::locale::{WindowsNumbers, code_page_encoded, code_page_text};
use crate::win::shell::Session;
use crate::win::wake::OpenWaker;
use crate::win::work::{OffThread, Task, spawn};
use gozler_client::CancelToken;
use std::borrow::Cow;
use std::convert::Infallible;
use std::fs::File;
use std::io::{self, Read as _};
use std::ops::Range;
use std::os::windows::fs::FileExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// The bytes that a Hex comparison reads at a time, from each side.
const HEX_CHUNK: usize = 1 << 20;

/// Which two files to compare.
pub(in crate::app) enum Source {
    Files([Vec<u16>; 2]),
    /// The panels' entries, of which Total Commander's four rules choose
    /// two: the active panel's chosen entries, whether it has a selection,
    /// the other panel's selected entries and its folder.
    Chosen {
        source: Entries,
        selected: bool,
        target: Option<Entries>,
        folder: Option<String>,
    },
}

impl Source {
    fn chosen(self, worker: &OffThread) -> Chosen {
        match self {
            Source::Files(files) => Chosen::Both(files),
            Source::Chosen {
                source,
                selected,
                target,
                folder,
            } => compare::choose_files(
                &source.resolve(),
                selected,
                &target.map(Entries::resolve).unwrap_or_default(),
                folder.as_deref(),
                &|path| exists(path, worker),
            ),
        }
    }
}

/// How the rows look: the colours, the font, and the words of the folds.
#[derive(Clone)]
pub(in crate::app) struct Look {
    pub(in crate::app) palette: Palette,
    pub(in crate::app) font: Font,
    pub(in crate::app) strings: Strings,
    pub(in crate::app) numbers: WindowsNumbers,
}

/// How the rows are built and how they look.
#[derive(Clone)]
pub(in crate::app) struct Options {
    pub(in crate::app) matching: Matching,
    /// Show only differences, with its extra lines.
    pub(in crate::app) only_differences: Option<u32>,
    pub(in crate::app) look: Look,
    /// The fingerprints of the rows that each side's control shows, which
    /// the rows built patch.
    pub(in crate::app) shown: [Arc<Vec<u64>>; 2],
}

/// How much of the two files a comparison has read.
#[derive(Default)]
pub(in crate::app) struct Progress {
    done: AtomicU64,
    total: AtomicU64,
}

impl Progress {
    /// The bytes read, and the bytes to read.
    pub(in crate::app) fn read(&self) -> (u64, u64) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }

    fn start(&self, total: u64) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
    }

    fn add(&self, bytes: usize) {
        self.done.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

pub(in crate::app) enum Job {
    /// Runs the comparison tool `command` for the two files.
    Tool {
        source: Source,
        command: String,
    },
    /// Chooses the files of a window's first comparison from the panels'
    /// selections, which the window then compares.
    Choose(Source),
    Compare(Comparison),
    /// Builds the rows again from what a comparison read, as edits, Undo,
    /// Resync from here or the options left it; `generation` is the
    /// session's, which the rows are built for.
    Align {
        generation: u64,
        input: AlignInput,
        options: Options,
    },
}

/// Two files to read and compare.
pub(in crate::app) struct Comparison {
    pub(in crate::app) request: Request,
    /// It is the window's first, which ends as [`Outcome::Identical`], and
    /// builds no rows, when the files hold the same bytes.
    pub(in crate::app) first: bool,
    pub(in crate::app) options: Options,
    pub(in crate::app) progress: Arc<Progress>,
}

/// Why a file was not read.
pub(in crate::app) enum Unread {
    /// Another program changed it since it was compared.
    Changed,
    Failed(io::Error),
}

pub(in crate::app) enum Outcome {
    ToolStarted,
    ToolFailed {
        program: String,
        error: io::Error,
    },
    /// The files that [`Job::Choose`] chose; for [`Job::Tool`], only when
    /// it found fewer than two.
    Chosen(Chosen),
    Failed {
        path: Vec<u16>,
        why: Unread,
    },
    Cancelled,
    /// The files of a window's first comparison hold the same bytes.
    Identical {
        paths: [Vec<u16>; 2],
    },
    Compared(Box<Compared>, Rendering),
    Realigned {
        generation: u64,
        view: View,
        rendering: Rendering,
    },
}

/// The sides' rows as their controls take them: each side's patch, `None`
/// when its control shows the rows already, and the fingerprints of the
/// rows that its control then shows.
pub(in crate::app) struct Rendering {
    pub(in crate::app) patches: [Option<Patch>; 2],
    pub(in crate::app) prints: [Vec<u64>; 2],
}

/// Each file that Save wrote, with its stamp when it could be read back, or
/// why it was not written.
pub(in crate::app) type Saved = Vec<(Side, Vec<u16>, Result<Option<Stamp>, Unsaved>)>;

/// Why Save did not write a file.
pub(in crate::app) enum Unsaved {
    /// Another program changed the file since the worker read or wrote it.
    Changed,
    /// The file's code page cannot hold a character of its text: the first
    /// one, with the index of its line, when a single character fails.
    Unencodable {
        encoding: Encoding,
        first: Option<(usize, char)>,
    },
    /// Another file of the same save could not be encoded, so none was
    /// written.
    Withheld,
    Write(SaveFailure),
}

/// What Find reads besides the rows that show.
pub(in crate::app) enum Searched {
    /// Each side's text, whose lines the rows show.
    Text([Arc<Text>; 2]),
    /// The files, of `sizes` bytes, whose hex rows the rows show while the
    /// files have these `stamps`.
    Hex {
        paths: [Vec<u16>; 2],
        sizes: [u64; 2],
        stamps: [Option<Stamp>; 2],
    },
}

/// Find, from `side`'s `row` at `column`, through the rows that `fresh`
/// proves to be the rows that show.
pub(in crate::app) struct Find {
    pub(in crate::app) needle: Needle,
    /// The text of `needle` as the person typed it.
    pub(in crate::app) looked_for: String,
    pub(in crate::app) backward: bool,
    pub(in crate::app) side: Side,
    pub(in crate::app) row: usize,
    pub(in crate::app) column: usize,
    pub(in crate::app) rows: Arc<ShownRows>,
    pub(in crate::app) searched: Searched,
    /// The words of the rows that Show only differences hides.
    pub(in crate::app) look: Look,
    pub(in crate::app) fresh: Fresh,
}

pub(in crate::app) enum Found {
    /// `columns` of `side`'s `row`, in the rows that `fresh` proved.
    Match {
        fresh: Fresh,
        side: Side,
        row: usize,
        columns: Range<usize>,
    },
    /// No match for this text.
    Nothing(String),
    /// A Hex file was not read for its rows.
    Failed {
        path: Vec<u16>,
        why: Unread,
    },
    Cancelled,
}

pub(in crate::app) struct Work {
    task: Task<Job, Outcome>,
    saving: Task<Vec<SaveFile>, Saved>,
    finding: Task<Find, Found>,
    /// Publishes the text that the window copies.
    pub(in crate::app) clipboard: super::clipboard::Work,
}

impl Work {
    pub(in crate::app) fn new(waker: OpenWaker) -> Work {
        Work {
            // The shell's thread starts the comparison tool.
            task: Task::shell(waker.clone(), Replacement::Cancel, run),
            // A save that started always ends.
            saving: Task::new(waker.clone(), Replacement::Finish, save),
            finding: Task::new(waker.clone(), Replacement::Cancel, search),
            clipboard: super::clipboard::Work::new(waker),
        }
    }

    /// Starts `find` in place of the Find that runs.
    pub(in crate::app) fn find(&mut self, find: Find) {
        self.finding.replace(find);
        retire(self.finding.take_retired());
    }

    pub(in crate::app) fn cancel_find(&mut self) {
        self.finding.cancel();
        retire(self.finding.take_retired());
    }

    pub(in crate::app) fn take_found(&mut self) -> Option<Found> {
        let found = self.finding.take().map(|(_, found)| found);
        retire(self.finding.take_retired());
        found
    }

    /// Starts `job` in place of the one that runs.
    pub(in crate::app) fn start(&mut self, job: Job) {
        self.task.replace(job);
        retire(self.task.take_retired());
    }

    pub(in crate::app) fn cancel(&mut self) {
        self.task.cancel();
        retire(self.task.take_retired());
    }

    pub(in crate::app) fn take(&mut self) -> Option<Outcome> {
        let outcome = self.task.take().map(|(_, outcome)| outcome);
        retire(self.task.take_retired());
        outcome
    }

    pub(in crate::app) fn save(&mut self, files: Vec<SaveFile>) {
        self.saving.submit(files, |mut earlier, mut later| {
            earlier.append(&mut later);
            earlier
        });
    }

    pub(in crate::app) fn take_saved(&mut self) -> Option<Saved> {
        self.saving.take().map(|(_, saved)| saved)
    }

    /// Ends the tasks as the window closes, and hands over an outcome
    /// that nobody took, which can hold whole files.
    pub(in crate::app) fn close(mut self) -> Retirement {
        self.task.cancel();
        self.finding.cancel();
        let mut retired = self.task.close_delivery();
        retired.append(self.saving.close_delivery());
        retired.append(self.finding.close_delivery());
        retired.append(self.clipboard.close());
        retired
    }
}

/// Drops what the tasks and the window no longer need off the window's
/// thread, because it can hold whole files.
pub(in crate::app) fn retire(retired: Retirement) {
    if !retired.is_empty() {
        spawn(move |_| drop(retired));
    }
}

fn run(job: Job, session: &Session, worker: &OffThread, cancel: &CancelToken) -> Outcome {
    match job {
        Job::Tool { source, command } => {
            let files = match source.chosen(worker) {
                Chosen::Both(files) => files,
                fewer => return Outcome::Chosen(fewer),
            };
            let [first, second] = files.map(|path| String::from_utf16_lossy(&path));
            let Some(line) = compare_command(&command, [&first, &second]) else {
                return Outcome::ToolStarted;
            };
            match session.run_command(&line.program, &line.parameters) {
                Ok(()) => Outcome::ToolStarted,
                Err(error) => Outcome::ToolFailed {
                    program: line.program,
                    error,
                },
            }
        }
        Job::Choose(source) => Outcome::Chosen(source.chosen(worker)),
        Job::Compare(comparison) => comparison.run(worker, cancel),
        Job::Align {
            generation,
            input: AlignInput::Text { texts, anchors },
            options,
        } => {
            let lines = [texts[0].lines.as_slice(), texts[1].lines.as_slice()];
            match realign(lines, &anchors, &options, cancel) {
                Some((view, rendering)) => Outcome::Realigned {
                    generation,
                    view,
                    rendering,
                },
                None => Outcome::Cancelled,
            }
        }
        Job::Align {
            generation,
            input:
                AlignInput::Hex {
                    paths,
                    sizes,
                    stamps,
                    found,
                },
            options,
        } => {
            // Only the rows that show are read again.
            let built = open_both(&paths, stamps, worker).and_then(|[left, right]| {
                hex_view([&left, &right], sizes, &found, &options, cancel)
            });
            match built {
                Ok(Some((view, rendering))) => Outcome::Realigned {
                    generation,
                    view,
                    rendering,
                },
                Ok(None) => Outcome::Cancelled,
                Err((side, why)) => Outcome::Failed {
                    path: paths[side].clone(),
                    why,
                },
            }
        }
    }
}

impl Comparison {
    fn run(&self, worker: &OffThread, cancel: &CancelToken) -> Outcome {
        let paths = &self.request.paths;
        let encodings = self.request.encodings;
        let mut files = Vec::with_capacity(2);
        for path in paths {
            match open_stamped(path, worker) {
                Ok(opened) => files.push(opened),
                Err(error) => {
                    return Outcome::Failed {
                        path: path.clone(),
                        why: Unread::Failed(error),
                    };
                }
            }
        }
        let stamps = [files[0].0, files[1].0];
        let files = [&files[0].1, &files[1].1];
        self.progress.start(stamps[0].size + stamps[1].size);
        if stamps.iter().any(|stamp| stamp.size > LINES_LIMIT) {
            return self.as_hex(files, stamps, Some(Note::LargeBytes), cancel);
        }
        let mut contents = [Vec::new(), Vec::new()];
        for side in 0..2 {
            match read_all(files[side], stamps[side].size, &self.progress, cancel) {
                Ok(Some(bytes)) => contents[side] = bytes,
                Ok(None) => return Outcome::Cancelled,
                Err(error) if error.kind() == io::ErrorKind::FileTooLarge => {
                    // The file grew, and Hex compares up to the lengths.
                    let stamps = [0, 1].map(|side| {
                        files[side]
                            .metadata()
                            .map_or(stamps[side], |meta| stamp(&meta))
                    });
                    return self.as_hex(files, stamps, Some(Note::LargeBytes), cancel);
                }
                Err(error) => {
                    return Outcome::Failed {
                        path: paths[side].clone(),
                        why: Unread::Failed(error),
                    };
                }
            }
        }
        if self.first && contents[0] == contents[1] {
            return Outcome::Identical {
                paths: paths.clone(),
            };
        }
        // A file that is not text says so also when the person chose Hex,
        // because Text could not compare it. A side whose encoding the
        // person chose is text, as in the Viewer, such as UTF-16 without a
        // byte order mark.
        if (contents.iter().zip(encodings))
            .any(|(bytes, chosen)| chosen.is_none() && choose_mode(bytes) == Mode::Hex)
        {
            return self.as_hex(files, stamps, Some(Note::NotText), cancel);
        }
        if self.request.hex {
            return self.as_hex(files, stamps, None, cancel);
        }
        let texts = [0, 1].map(|side| {
            compare::read_text(
                &contents[side],
                encodings[side],
                &code_page_text,
                &code_page_encoded,
            )
        });
        drop(contents);
        let [Some(left), Some(right)] = texts else {
            return self.as_hex(files, stamps, Some(Note::ManyLines), cancel);
        };
        let lines = [left.lines.as_slice(), right.lines.as_slice()];
        let Some((view, rendering)) = realign(lines, &[], &self.options, cancel) else {
            return Outcome::Cancelled;
        };
        let compared = Compared {
            paths: paths.clone(),
            stamps,
            content: Content::Text([Arc::new(left), Arc::new(right)]),
            view,
        };
        Outcome::Compared(Box::new(compared), rendering)
    }

    /// Compares `files` as Hex: the rows of 16 bytes at the same offsets,
    /// streamed a chunk at a time, then the rows that show read again.
    fn as_hex(
        &self,
        files: [&File; 2],
        stamps: [Stamp; 2],
        note: Option<Note>,
        cancel: &CancelToken,
    ) -> Outcome {
        let paths = &self.request.paths;
        let sizes = stamps.map(|stamp| stamp.size);
        let failed = |(side, why): ReadFailure| Outcome::Failed {
            path: paths[side].clone(),
            why,
        };
        let found = match scan_hex(files, sizes, note, &self.progress, cancel) {
            Ok(Some(found)) => found,
            Ok(None) => return Outcome::Cancelled,
            Err(failure) => return failed(failure),
        };
        // Hex compares every byte, and a longer file's rest differs.
        if self.first && found.differences == 0 {
            return Outcome::Identical {
                paths: paths.clone(),
            };
        }
        let (view, rendering) = match hex_view(files, sizes, &found, &self.options, cancel) {
            Ok(Some(built)) => built,
            Ok(None) => return Outcome::Cancelled,
            Err(failure) => return failed(failure),
        };
        let compared = Compared {
            paths: paths.clone(),
            stamps,
            content: Content::Hex(Arc::new(found)),
            view,
        };
        Outcome::Compared(Box::new(compared), rendering)
    }
}

/// Reads `file`, of `size` bytes, whole; `None` when cancelled. A file that
/// grew meanwhile is read to its end, or, past [`LINES_LIMIT`], fails with
/// [`io::ErrorKind::FileTooLarge`].
fn read_all(
    mut file: &File,
    size: u64,
    progress: &Progress,
    cancel: &CancelToken,
) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    let mut chunk = vec![0u8; HEX_CHUNK];
    loop {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let read = file.read(&mut chunk)?;
        if read == 0 {
            return Ok(Some(bytes));
        }
        if bytes.len() as u64 + read as u64 > LINES_LIMIT {
            return Err(io::Error::from(io::ErrorKind::FileTooLarge));
        }
        bytes.extend_from_slice(&chunk[..read]);
        progress.add(read);
    }
}

/// Fills `buffer` from `offset` of `file` as far as its end; the bytes
/// read.
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.seek_read(&mut buffer[filled..], offset + filled as u64) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

/// A file that was not read, as the index of its side, and why.
type ReadFailure = (usize, Unread);

fn open_stamped(path: &[u16], worker: &OffThread) -> io::Result<(Stamp, File)> {
    let file = open_shared(path, worker)?;
    Ok((stamp(&file.metadata()?), file))
}

/// The files of a comparison opened again, unless one no longer has its
/// stamp of `stamps`: what the comparison found does not describe it then.
fn open_both(
    paths: &[Vec<u16>; 2],
    stamps: [Option<Stamp>; 2],
    worker: &OffThread,
) -> Result<[File; 2], ReadFailure> {
    let open = |side: usize| -> Result<File, ReadFailure> {
        let (now, file) =
            open_stamped(&paths[side], worker).map_err(|error| (side, Unread::Failed(error)))?;
        if stamps[side] == Some(now) {
            Ok(file)
        } else {
            Err((side, Unread::Changed))
        }
    };
    Ok([open(0)?, open(1)?])
}

/// Finds the hex rows where the files differ, reading both a chunk at a
/// time; `None` when cancelled.
fn scan_hex(
    files: [&File; 2],
    sizes: [u64; 2],
    note: Option<Note>,
    progress: &Progress,
    cancel: &CancelToken,
) -> Result<Option<HexFound>, ReadFailure> {
    let row_bytes = HEX_ROW_BYTES as u64;
    progress.start(sizes[0] + sizes[1]);
    let mut differing = Vec::new();
    let mut complete = true;
    let mut differences = 0;
    let mut previous = false;
    let mut buffers = [vec![0u8; HEX_CHUNK], vec![0u8; HEX_CHUNK]];
    let end = sizes[0].max(sizes[1]);
    let mut offset = 0u64;
    while offset < end {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let mut lengths = [0usize; 2];
        for side in 0..2 {
            lengths[side] = read_at(files[side], &mut buffers[side], offset)
                .map_err(|error| (side, Unread::Failed(error)))?;
        }
        progress.add(lengths[0] + lengths[1]);
        let longest = lengths[0].max(lengths[1]);
        if longest == 0 {
            break;
        }
        for start in (0..longest).step_by(HEX_ROW_BYTES) {
            let row = |side: usize| {
                let length = lengths[side];
                &buffers[side][start.min(length)..(start + HEX_ROW_BYTES).min(length)]
            };
            let differs = row(0) != row(1);
            if differs {
                if !previous {
                    differences += 1;
                }
                if differing.len() < SHOWN_LIMIT {
                    differing.push((offset + start as u64) / row_bytes);
                } else {
                    complete = false;
                }
            }
            previous = differs;
        }
        offset += longest as u64;
    }
    Ok(Some(HexFound {
        note,
        differing,
        complete,
        differences,
    }))
}

/// The rows of a Hex comparison that `options` show of what `found` holds,
/// with their bytes read again; `None` when cancelled.
fn hex_view(
    files: [&File; 2],
    sizes: [u64; 2],
    found: &HexFound,
    options: &Options,
    cancel: &CancelToken,
) -> Result<Option<(View, Rendering)>, ReadFailure> {
    let row_bytes = HEX_ROW_BYTES as u64;
    let rows = sizes.map(|size| size.div_ceil(row_bytes));
    let shown = compare::hex_shown_rows(
        rows,
        &found.differing,
        found.complete,
        options.only_differences,
        SHOWN_LIMIT,
    );
    let mut readers = [0, 1].map(|side| RowReader::new(files[side]));
    let length = sizes[0].max(sizes[1]);
    let digits = offset_digits(length);
    let built = render_rows(shown, options, cancel, |rows, differs| {
        let mut bytes: [Option<Vec<u8>>; 2] = [None, None];
        let mut texts = [Cow::Borrowed(""), Cow::Borrowed("")];
        for (side, row) in rows.into_iter().enumerate() {
            if let Some(row) = row {
                let read =
                    (readers[side].row(row)).map_err(|error| (side, Unread::Failed(error)))?;
                texts[side] = Cow::Owned(hex_row(length, row * row_bytes, &read));
                bytes[side] = Some(read);
            }
        }
        let marks = if differs {
            compare::hex_marks(bytes[0].as_deref(), bytes[1].as_deref(), digits)
        } else {
            [Vec::new(), Vec::new()]
        };
        Ok::<_, ReadFailure>((texts, marks))
    })?;
    Ok(built.map(|(rows, rendering)| {
        let view = View {
            rows: Arc::new(rows),
            differences: found.differences,
        };
        (view, rendering)
    }))
}

/// The two sides' texts of a row, and the parts of each that are marked.
type RowTexts<'a> = ([Cow<'a, str>; 2], [Vec<Range<usize>>; 2]);

/// Builds the rows of `shown`, up to where their marks pass
/// [`MARKS_LIMIT`]; `None` when cancelled. `row` gives the texts and the
/// marks of a row from each side's line, or its hex row, and whether the two
/// differ.
fn render_rows<'a, E>(
    shown: ShownRows,
    options: &Options,
    cancel: &CancelToken,
    mut row: impl FnMut([Option<u64>; 2], bool) -> Result<RowTexts<'a>, E>,
) -> Result<Option<(ShownRows, Rendering)>, E> {
    let look = &options.look;
    let mut sides = [0, 1].map(|_| Vec::with_capacity(shown.rows.len()));
    let mut marks_built = 0;
    let mut marked = [Vec::new(), Vec::new()];
    let mut cut = None;
    for (index, each) in shown.rows.iter().enumerate() {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        match each {
            Shown::Row {
                left,
                right,
                differs,
            } => {
                let (texts, marks) = row([*left, *right], *differs)?;
                marks_built += marks[0].len() + marks[1].len();
                if marks_built > MARKS_LIMIT && index > 0 {
                    cut = Some(index);
                    break;
                }
                for side in 0..2 {
                    if !marks[side].is_empty() {
                        let row = u32::try_from(index).expect("at most SHOWN_LIMIT rows show");
                        marked[side].push(row);
                    }
                    sides[side].push(row_rtf(&texts[side], Style::Text, &marks[side]));
                }
            }
            Shown::Fold { .. } => {
                let text = fold_text(&look.strings, &look.numbers, each.hidden().unwrap_or(0));
                let row = row_rtf(&text, Style::Muted, &[]);
                sides[0].push(row.clone());
                sides[1].push(row);
            }
        }
    }
    let shown = match cut {
        Some(rows) => shown.cut(rows),
        None => shown,
    };
    Ok(Some((shown.with_marked(marked), render(&sides, options))))
}

/// The patches that turn what the sides' controls show into `sides`, the
/// RTF of each side's rows.
fn render(sides: &[Vec<String>; 2], options: &Options) -> Rendering {
    let look = &options.look;
    let [left, right] =
        [0, 1].map(|side| rtf::patch(&options.shown[side], &sides[side], &look.palette, look.font));
    Rendering {
        patches: [left.1, right.1],
        prints: [left.0, right.0],
    }
}

/// Reads hex rows of a file through a block that it keeps, because the
/// rows that show come in order and close together.
struct RowReader<'a> {
    file: &'a File,
    block: Option<u64>,
    bytes: Vec<u8>,
}

impl<'a> RowReader<'a> {
    const BLOCK: u64 = 64 << 10;

    fn new(file: &'a File) -> RowReader<'a> {
        RowReader {
            file,
            block: None,
            bytes: Vec::new(),
        }
    }

    /// The bytes of hex row `row`; fewer at the file's end.
    fn row(&mut self, row: u64) -> io::Result<Vec<u8>> {
        let offset = row.saturating_mul(HEX_ROW_BYTES as u64);
        let block = offset / Self::BLOCK;
        if self.block != Some(block) {
            self.bytes.resize(Self::BLOCK as usize, 0);
            let read = read_at(self.file, &mut self.bytes, block * Self::BLOCK)?;
            self.bytes.truncate(read);
            self.block = Some(block);
        }
        let start = ((offset % Self::BLOCK) as usize).min(self.bytes.len());
        let end = (start + HEX_ROW_BYTES).min(self.bytes.len());
        Ok(self.bytes[start..end].to_vec())
    }
}

/// Matches `lines`, with the pairs of `anchors`, and builds the rows that
/// show; `None` when cancelled.
fn realign(
    lines: [&[String]; 2],
    anchors: &[(usize, usize)],
    options: &Options,
    cancel: &CancelToken,
) -> Option<(View, Rendering)> {
    let rows = compare::match_lines(lines[0], lines[1], options.matching, anchors, &|| {
        cancel.is_cancelled()
    })?;
    let differences = compare::count_differences(rows.iter().map(|row| row.differs));
    let shown = compare::shown_rows(&rows, options.only_differences, SHOWN_LIMIT);
    drop(rows);
    let Ok(built) = render_rows(shown, options, cancel, |rows, differs| {
        let texts = [0, 1].map(|side| {
            let line = usize::try_from(rows[side]?).ok()?;
            lines[side].get(line).map(String::as_str)
        });
        let marks = if differs {
            compare::row_marks(texts, options.matching)
        } else {
            [Vec::new(), Vec::new()]
        };
        let texts = texts.map(|text| Cow::Borrowed(text.unwrap_or("")));
        Ok::<_, Infallible>((texts, marks))
    });
    let (rows, rendering) = built?;
    let view = View {
        rows: Arc::new(rows),
        differences,
    };
    Some((view, rendering))
}

/// Find's search through the rows that show, on the window's worker,
/// because a side can hold 32 MB.
fn search(find: Find, worker: &OffThread, cancel: &CancelToken) -> Found {
    let Find {
        needle,
        looked_for,
        backward,
        side,
        row,
        column,
        rows,
        searched,
        look,
        fresh,
    } = find;
    let files = match &searched {
        Searched::Hex { paths, stamps, .. } => match open_both(paths, *stamps, worker) {
            Ok(files) => Vec::from(files),
            Err((side, why)) => {
                return Found::Failed {
                    path: paths[side].clone(),
                    why,
                };
            }
        },
        Searched::Text(_) => Vec::new(),
    };
    let mut readers: Vec<RowReader<'_>> = files.iter().map(RowReader::new).collect();
    let shown = &rows.rows;
    for (each_side, each_row, at) in compare::find_order(side, row, column, backward, shown.len()) {
        if cancel.is_cancelled() {
            return Found::Cancelled;
        }
        let Some(each) = shown.get(each_row) else {
            continue;
        };
        let text: Cow<'_, str> = match (each.line(each_side), &searched) {
            (None, _) => match each.hidden() {
                Some(hidden) => Cow::Owned(fold_text(&look.strings, &look.numbers, hidden)),
                // A row that the side does not have is empty.
                None => continue,
            },
            (Some(line), Searched::Text(texts)) => {
                let lines = &texts[each_side.index()].lines;
                match usize::try_from(line).ok().and_then(|line| lines.get(line)) {
                    Some(line) => Cow::Borrowed(line.as_str()),
                    None => continue,
                }
            }
            (Some(line), Searched::Hex { paths, sizes, .. }) => {
                let index = each_side.index();
                let bytes = match readers[index].row(line) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        return Found::Failed {
                            path: paths[index].clone(),
                            why: Unread::Failed(error),
                        };
                    }
                };
                let length = sizes[0].max(sizes[1]);
                Cow::Owned(hex_row(length, line * HEX_ROW_BYTES as u64, &bytes))
            }
        };
        if let Some(columns) = needle.find(&text, at, backward) {
            return Found::Match {
                fresh,
                side: each_side,
                row: each_row,
                columns,
            };
        }
    }
    Found::Nothing(looked_for)
}

/// Encodes every file, then writes them, unless one cannot be encoded: the
/// person asked for them together. The texts are dropped before the writes,
/// because typing while the worker holds a side's text copies it on the
/// window's thread.
fn save(files: Vec<SaveFile>, worker: &OffThread, _cancel: &CancelToken) -> Saved {
    let encoded: Vec<_> = (files.into_iter())
        .map(|file| (file.side, file.path, file.expected, encode(&file.text)))
        .collect();
    let refused = encoded.iter().any(|(_, _, _, bytes)| bytes.is_err());
    encoded
        .into_iter()
        .map(|(side, path, expected, bytes)| {
            let saved = match bytes {
                Ok(_) if refused => Err(Unsaved::Withheld),
                Ok(bytes) => write(&path, expected, &bytes, worker),
                Err(unencodable) => Err(unencodable),
            };
            (side, path, saved)
        })
        .collect()
}

/// Writes `bytes` to the file at `path`, unless it is there and is not
/// `expected`; the new file's stamp, `None` when it could not be read.
fn write(
    path: &[u16],
    expected: Option<Stamp>,
    bytes: &[u8],
    worker: &OffThread,
) -> Result<Option<Stamp>, Unsaved> {
    if let Some(expected) = expected {
        match stamp_of(path, worker) {
            Ok(now) if now != expected => return Err(Unsaved::Changed),
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(Unsaved::Write(error.into()));
            }
            Ok(_) | Err(_) => {}
        }
    }
    save_file(path, bytes, worker).map_err(Unsaved::Write)?;
    // Windows gives the replaced file the new file's own write time.
    Ok(stamp_of(path, worker).ok())
}

/// The bytes that Save writes for `text`.
fn encode(text: &Text) -> Result<Vec<u8>, Unsaved> {
    compare::encoded(&text.lines, text.form, &code_page_encoded).ok_or_else(|| {
        // Only a code page can lack a character.
        let first = match text.form.encoding {
            Encoding::CodePage(page) => {
                compare::first_unencodable(&text.lines, page, &code_page_encoded)
            }
            _ => None,
        };
        Unsaved::Unencodable {
            encoding: text.form.encoding,
            first,
        }
    })
}
