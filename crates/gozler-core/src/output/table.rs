//! The one writer of result rows, for every format but JSON: plain text, and
//! es's CSV, TSV and TXT.
//!
//! The CSV bytes are those of voidtools es.exe's `-export-csv`, with gozler
//! v0.2.0's layout: the Filename column comes last, not first, and an export
//! file starts with a UTF-8 byte order mark unless `-no-utf8-bom`. TSV and TXT
//! follow es too. Format facts, from the es source:
//!
//! - The columns follow their switches. Filename, the full path, is added
//!   last unless a Name, Path or Filename column is already there. TXT prints
//!   only the Filename column, whatever the switches ask for.
//! - CSV and TSV start with a header row of es's column names (`Name`,
//!   `Path`, `Filename`, `Extension`, `Size`, `Date Modified`, `Attributes`),
//!   never quoted; `-no-header` leaves it out. Plain text and TXT have none.
//! - Every line ends with CRLF, the last one included, except in plain text,
//!   which ends lines with LF, as goz v0.2.0 did.
//! - A CSV text column is always wrapped in `"` with interior `"` doubled;
//!   with `-no-double-quote` only when it contains `,`, `"`, CR or LF (es's
//!   `_es_should_quote`). TSV quotes a text column only when it contains a
//!   tab, `"`, CR or LF, as es does without `-double-quote`. Plain text and
//!   TXT never quote.
//! - A folder's Size is the size of the files below it. Size is empty for an
//!   unknown size, and Date Modified for an unknown date; neither is quoted.
//!   CSV and TSV print the size in bytes. Plain text separates columns with a
//!   space, as es's console does: it groups the size's digits, right-aligns
//!   the size and pads the date and the attributes to es's widths, except
//!   after the last value of a line. A name, folder, path or extension before
//!   another column is padded to the widest one so far, so the columns after
//!   it line up; a later page can only move them right. On a console the
//!   padding stops where it would make every row wrap, and a longer text moves
//!   only its own row.
//! - Attributes print as letters in plain text (`HA`) and as their
//!   `FILE_ATTRIBUTE_*` number in CSV and TSV (`34`), as es prints them;
//!   empty when the daemon did not send them.
//! - gozler's own Files and Folders columns print a folder's counts as Size
//!   prints a size: grouped and right-aligned in plain text, digits in CSV
//!   and TSV, and empty for a file and for unknown counts. Writes and
//!   Written print the same way, and Written is empty when no byte of it is
//!   known. A Written that is only the least the writes put on the disk
//!   shows `>=` before it in plain text; CSV and TSV keep its digits and put
//!   `1` in a Written At Least column after it, so a spreadsheet still sums
//!   them.
//! - A folder's full path carries no trailing backslash.

use crate::index::writes::Written;
use crate::output::format_date_local;
use crate::proto::ResultItem;
use crate::query::extension;
use crate::types::EsColumn;
use jiff::tz::TimeZone;
use std::borrow::Cow;

/// How the rows are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// The columns separated by spaces, one result per line: gozler's output
    /// when no format switch is given.
    Plain,
    Csv,
    Tsv,
    /// One full path per line.
    Txt,
}

/// What a [`TableWriter`] writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableOptions {
    pub format: Format,
    /// The columns the column switches asked for, in their order; see the
    /// module documentation for the Filename column the writer adds.
    pub columns: Vec<EsColumn>,
    /// Start with the UTF-8 byte order mark (`EF BB BF`).
    pub bom: bool,
    /// Start a CSV or TSV with the header row.
    pub header: bool,
    /// Quote every CSV text column, not only those that need quotes.
    pub double_quote: bool,
    /// The characters of a line on the console that shows plain text; `None`
    /// for text that no console wraps, such as a file or a pipe.
    pub line_width: Option<usize>,
}

/// Writes one result set, page by page, so a large export never waits for or
/// holds the whole set. The first page starts with the byte order mark and
/// the header.
pub struct TableWriter {
    format: Format,
    columns: Vec<EsColumn>,
    /// The width that plain text pads each text column to: its widest text so
    /// far, within `room`.
    widths: Vec<usize>,
    /// The characters of a line that the text columns may fill together.
    room: usize,
    /// The byte order mark and the header, which the first page writes.
    preamble: Vec<u8>,
    double_quote: bool,
    /// The time zone of the Date Modified column.
    time_zone: TimeZone,
}

/// Width of the plain-text Size column: `99,999,999,999` fits, as in es.
const PLAIN_SIZE_WIDTH: usize = 14;
/// Width of the plain-text Written column: a value that is the least the
/// writes put on the disk, as `>=99,999,999,999`, fits.
const PLAIN_WRITTEN_WIDTH: usize = 16;
/// Width of the plain-text Date Modified column, es's width for a date:
/// `2026-10-17T12:34:56` fits, so an unknown date is as wide as a known one.
const PLAIN_DATE_WIDTH: usize = 19;
/// Width of the plain-text Attributes column, es's: `RASH` fits, and more
/// letters run past it.
const PLAIN_ATTRIBUTES_WIDTH: usize = 4;
/// Width of the plain-text Files and Folders columns: `9,999,999` fits,
/// more than a 2.2 million entry volume holds, and more digits run past it.
const PLAIN_COUNT_WIDTH: usize = 9;

impl TableWriter {
    pub fn new(options: TableOptions, time_zone: TimeZone) -> Self {
        let mut columns = options.columns;
        if options.format == Format::Txt {
            columns = vec![EsColumn::FullPath];
        } else if !columns
            .iter()
            .any(|c| matches!(c, EsColumn::Name | EsColumn::Path | EsColumn::FullPath))
        {
            columns.push(EsColumn::FullPath);
        }

        let mut preamble = Vec::new();
        if options.bom {
            preamble.extend_from_slice(b"\xEF\xBB\xBF");
        }
        if options.header && matches!(options.format, Format::Csv | Format::Tsv) {
            let mut names = Vec::new();
            for &column in &columns {
                names.push(column_name(column));
                if column == EsColumn::Written {
                    names.push(WRITTEN_AT_LEAST);
                }
            }
            preamble.extend_from_slice(names.join(separator(options.format)).as_bytes());
            preamble.extend_from_slice(b"\r\n");
        }

        let others: usize = (columns.iter())
            .map(|&column| 1 + Layout::of(column).fixed())
            .sum();
        Self {
            format: options.format,
            widths: vec![0; columns.len()],
            room: (options.line_width).map_or(usize::MAX, |width| width.saturating_sub(others)),
            columns,
            preamble,
            double_quote: options.double_quote,
            time_zone,
        }
    }

    /// Appends one page of results to `out`.
    pub fn write_page(&mut self, items: &[ResultItem], out: &mut Vec<u8>) {
        out.append(&mut self.preamble);
        if self.format == Format::Plain {
            self.widen(items);
        }
        for item in items {
            self.write_row(item, out);
        }
    }

    /// Makes room for the texts of `items` in each column but the last, which
    /// is not padded.
    fn widen(&mut self, items: &[ResultItem]) {
        let Some((_, padded)) = self.columns.split_last() else {
            return;
        };
        let mut room = self.room;
        for (width, &column) in self.widths.iter_mut().zip(padded) {
            let texts = items.iter().filter_map(|item| text_cell(column, item));
            let widest = texts.map(|text| text.chars().count()).max();
            *width = (*width).max(widest.unwrap_or(0)).min(room);
            room -= *width;
        }
    }

    fn write_row(&self, item: &ResultItem, out: &mut Vec<u8>) {
        let plain = self.format == Format::Plain;
        // The spaces after a text column, written once a value follows it.
        let mut padding = 0;
        for (i, &column) in self.columns.iter().enumerate() {
            let last = i + 1 == self.columns.len();
            let cell: Cow<str> = match column {
                EsColumn::Name | EsColumn::Path | EsColumn::FullPath | EsColumn::Extension => {
                    text_cell(column, item).unwrap_or("").into()
                }
                EsColumn::Size => match item.size {
                    Some(size) if plain => grouped(size).into(),
                    Some(size) => size.to_string().into(),
                    None => "".into(),
                },
                EsColumn::DateModified => item
                    .mtime_ft
                    .map(|ft| format_date_local(ft, &self.time_zone))
                    .unwrap_or_default()
                    .into(),
                EsColumn::DateCreated => item
                    .created_ft
                    .map(|ft| format_date_local(ft, &self.time_zone))
                    .unwrap_or_default()
                    .into(),
                EsColumn::Attributes => match item.attributes {
                    Some(attributes) if plain => attributes.letters().into(),
                    Some(attributes) => attributes.bits().to_string().into(),
                    None => "".into(),
                },
                EsColumn::Files => count_cell(item.counts.map(|c| c.files), plain),
                EsColumn::Folders => count_cell(item.counts.map(|c| c.folders), plain),
                EsColumn::Writes => count_cell(item.writes.map(|w| w.writes), plain),
                EsColumn::Written => match written(item) {
                    Some(Written::Exact(bytes)) if plain => grouped(bytes).into(),
                    Some(Written::AtLeast(bytes)) if plain => {
                        format!(">={}", grouped(bytes)).into()
                    }
                    Some(Written::Exact(bytes) | Written::AtLeast(bytes)) => {
                        bytes.to_string().into()
                    }
                    Some(Written::Unknown) | None => "".into(),
                },
            };
            if i > 0 {
                // Plain text ends a line at its last value, without padding.
                if plain && last && cell.is_empty() {
                    break;
                }
                out.extend(std::iter::repeat_n(b' ', padding));
                out.extend_from_slice(separator(self.format).as_bytes());
            }
            padding = 0;
            match Layout::of(column) {
                Layout::Text => {
                    self.write_text(&cell, out);
                    if plain && !last {
                        padding = self.widths[i].saturating_sub(cell.chars().count());
                    }
                }
                Layout::Right(width) if plain => {
                    out.extend_from_slice(format!("{cell:>width$}").as_bytes());
                }
                Layout::Left(width) if plain && !last => {
                    out.extend_from_slice(format!("{cell:<width$}").as_bytes());
                }
                Layout::Right(_) | Layout::Left(_) => {
                    out.extend_from_slice(cell.as_bytes());
                    // CSV and TSV say in a column of its own whether the
                    // Written is the least.
                    if column == EsColumn::Written && !plain {
                        out.extend_from_slice(separator(self.format).as_bytes());
                        if matches!(written(item), Some(Written::AtLeast(_))) {
                            out.push(b'1');
                        }
                    }
                }
            }
        }
        out.extend_from_slice(match self.format {
            Format::Plain => b"\n",
            Format::Csv | Format::Tsv | Format::Txt => b"\r\n",
        });
    }

    /// Writes a text column, quoted as the format asks.
    fn write_text(&self, text: &str, out: &mut Vec<u8>) {
        let quoted = match self.format {
            Format::Csv => self.double_quote || needs_quoting(text, b','),
            Format::Tsv => needs_quoting(text, b'\t'),
            Format::Plain | Format::Txt => false,
        };
        if quoted {
            write_quoted(text, out);
        } else {
            out.extend_from_slice(text.as_bytes());
        }
    }
}

/// The text of `item` in one of the text columns; `None` for a column of
/// another kind and for a missing extension.
fn text_cell(column: EsColumn, item: &ResultItem) -> Option<&str> {
    let (folder, name) = item.path.rsplit_once('\\').unwrap_or(("", &item.path));
    match column {
        EsColumn::Name => Some(name),
        EsColumn::Path => Some(folder),
        EsColumn::FullPath => Some(&item.path),
        EsColumn::Extension => extension(name.as_bytes(), item.is_dir).map(|ext| {
            std::str::from_utf8(ext).expect("a split at an ASCII dot keeps UTF-8 whole")
        }),
        _ => None,
    }
}

/// How plain text shows a column.
#[derive(Clone, Copy)]
enum Layout {
    /// As wide as its texts.
    Text,
    /// Right-aligned in this width.
    Right(usize),
    /// Padded on the right to this width, except as a line's last column.
    Left(usize),
}

impl Layout {
    fn of(column: EsColumn) -> Layout {
        match column {
            EsColumn::Name | EsColumn::Path | EsColumn::FullPath | EsColumn::Extension => {
                Layout::Text
            }
            EsColumn::Size => Layout::Right(PLAIN_SIZE_WIDTH),
            EsColumn::Written => Layout::Right(PLAIN_WRITTEN_WIDTH),
            EsColumn::Files | EsColumn::Folders | EsColumn::Writes => {
                Layout::Right(PLAIN_COUNT_WIDTH)
            }
            EsColumn::DateModified | EsColumn::DateCreated => Layout::Left(PLAIN_DATE_WIDTH),
            EsColumn::Attributes => Layout::Left(PLAIN_ATTRIBUTES_WIDTH),
        }
    }

    /// The width that the text columns cannot use.
    fn fixed(self) -> usize {
        match self {
            Layout::Text => 0,
            Layout::Right(width) | Layout::Left(width) => width,
        }
    }
}

/// What separates two columns.
fn separator(format: Format) -> &'static str {
    match format {
        Format::Plain | Format::Txt => " ",
        Format::Csv => ",",
        Format::Tsv => "\t",
    }
}

/// The header of the CSV and TSV column after Written, which holds `1` when
/// the Written is the least the writes put on the disk.
const WRITTEN_AT_LEAST: &str = "Written At Least";

/// The Written of `item`; `None` when its writes are unknown or were not
/// asked for.
fn written(item: &ResultItem) -> Option<Written> {
    item.writes.map(|w| Written::of(w.written, w.marks))
}

/// es's header name for a column.
fn column_name(column: EsColumn) -> &'static str {
    match column {
        EsColumn::Name => "Name",
        EsColumn::Path => "Path",
        EsColumn::FullPath => "Filename",
        EsColumn::Extension => "Extension",
        EsColumn::Size => "Size",
        EsColumn::DateModified => "Date Modified",
        EsColumn::DateCreated => "Date Created",
        EsColumn::Attributes => "Attributes",
        EsColumn::Files => "Files",
        EsColumn::Folders => "Folders",
        EsColumn::Writes => "Writes",
        EsColumn::Written => "Written",
    }
}

/// A Files or Folders cell: `count` grouped in plain text, digits otherwise,
/// and empty for none.
fn count_cell(count: Option<u32>, plain: bool) -> Cow<'static, str> {
    match count {
        Some(count) if plain => grouped(count.into()).into(),
        Some(count) => count.to_string().into(),
        None => "".into(),
    }
}

/// es's `_es_should_quote`: quote when the field contains the separator, a
/// double quote, CR or LF.
fn needs_quoting(field: &str, separator: u8) -> bool {
    field
        .bytes()
        .any(|b| b == separator || matches!(b, b'"' | b'\r' | b'\n'))
}

/// Wraps `field` in double quotes, doubling interior `"` (RFC 4180, as es
/// does).
fn write_quoted(field: &str, out: &mut Vec<u8>) {
    out.push(b'"');
    for &b in field.as_bytes() {
        if b == b'"' {
            out.push(b'"');
        }
        out.push(b);
    }
    out.push(b'"');
}

/// `n` with a comma between each group of three digits, as `1,234,567`.
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn item(path: &str, size: Option<u64>, mtime_ft: Option<i64>, is_dir: bool) -> ResultItem {
        ResultItem {
            path: path.to_string(),
            path_u16: None,
            size,
            mtime_ft,
            created_ft: None,
            is_dir,
            attributes: None,
            counts: None,
            identity: None,
            writes: None,
        }
    }

    fn csv(columns: Vec<EsColumn>, header: bool, double_quote: bool) -> TableOptions {
        TableOptions {
            format: Format::Csv,
            columns,
            bom: true,
            header,
            double_quote,
            line_width: None,
        }
    }

    fn write(options: TableOptions, items: &[ResultItem]) -> Vec<u8> {
        let mut out = Vec::new();
        TableWriter::new(options, TimeZone::UTC).write_page(items, &mut out);
        out
    }

    #[test]
    fn zero_rows_still_write_the_mark_and_the_header() {
        let out = write(
            csv(vec![EsColumn::Size, EsColumn::DateModified], true, true),
            &[],
        );
        assert_eq!(
            out.as_slice(),
            b"\xEF\xBB\xBFSize,Date Modified,Filename\r\n"
        );
    }

    /// `--files` and `--folders` print a folder's counts as Size prints its
    /// size, in the order of their options, and leave a file's cells empty.
    /// TinyTorrent reads these columns by their header names, so a renamed
    /// header or a moved cell breaks it.
    #[test]
    fn the_files_and_folders_columns_print_a_folders_counts() {
        let folder = ResultItem {
            counts: Some(crate::index::Counts {
                files: 48_211,
                folders: 3_120,
            }),
            ..item(r"C:\Users\user\.cache", Some(9_175_986_261), None, true)
        };
        let file = item(r"C:\Users\user\a.txt", Some(1_234), None, false);
        let columns = vec![EsColumn::Size, EsColumn::Files, EsColumn::Folders];
        let options = |format, header| TableOptions {
            format,
            columns: columns.clone(),
            bom: false,
            header,
            double_quote: false,
            line_width: None,
        };
        assert_eq!(
            write(options(Format::Tsv, true), &[folder.clone(), file]),
            b"Size\tFiles\tFolders\tFilename\r\n\
              9175986261\t48211\t3120\tC:\\Users\\user\\.cache\r\n\
              1234\t\t\tC:\\Users\\user\\a.txt\r\n"
        );
        assert_eq!(
            write(options(Format::Plain, false), &[folder]),
            b" 9,175,986,261    48,211     3,120 C:\\Users\\user\\.cache\n"
        );
    }

    /// `--writes` tells an exact Written from one that is only the least the
    /// writes put on the disk, `>=` in plain text and a column of its own in
    /// CSV, and prints no number when no byte is known, so a script never
    /// reads a guess as bytes written.
    #[test]
    fn written_prints_only_what_is_known() {
        use crate::index::writes::Marks;
        use crate::proto::ItemWrites;
        let wrote = |path, written, marks| ResultItem {
            writes: Some(ItemWrites {
                writes: 412,
                written,
                marks,
            }),
            ..item(path, Some(1), None, false)
        };
        let items = [
            wrote(r"C:\a.log", 1_234_567, Marks::default()),
            wrote(r"C:\b.db", 0, Marks::AT_LEAST),
            wrote(r"C:\c.tmp", 4_096, Marks::AT_LEAST),
        ];
        let options = |format, header| TableOptions {
            format,
            columns: vec![EsColumn::Writes, EsColumn::Written],
            bom: false,
            header,
            double_quote: false,
            line_width: None,
        };
        assert_eq!(
            write(options(Format::Csv, true), &items),
            b"Writes,Written,Written At Least,Filename\r\n\
              412,1234567,,C:\\a.log\r\n\
              412,,,C:\\b.db\r\n\
              412,4096,1,C:\\c.tmp\r\n"
        );
        assert_eq!(
            write(options(Format::Plain, false), &items),
            b"      412        1,234,567 C:\\a.log\n\
              \x20     412                  C:\\b.db\n\
              \x20     412          >=4,096 C:\\c.tmp\n"
        );
    }

    /// The columns after a name line up in plain text, with no spaces after
    /// a line's last value, and a page never moves them back left.
    #[test]
    fn plain_text_lines_up_the_columns_after_a_name() {
        let options = TableOptions {
            format: Format::Plain,
            columns: vec![EsColumn::Name, EsColumn::Size],
            bom: false,
            header: false,
            double_quote: false,
            line_width: None,
        };
        let mut writer = TableWriter::new(options, TimeZone::UTC);
        let mut out = Vec::new();
        let first = [
            item(r"C:\BENCHMARKS.md", Some(31_382), None, false),
            item(r"C:\ağaç", Some(1_905), None, false),
            item(r"C:\b.db", None, None, false),
        ];
        writer.write_page(&first, &mut out);
        writer.write_page(&[item(r"C:\c", Some(7), None, false)], &mut out);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "BENCHMARKS.md         31,382\n\
             ağaç                   1,905\n\
             b.db\n\
             c                          7\n"
        );
    }

    /// One long folder does not pad the short rows past the console's edge,
    /// where every row would wrap.
    #[test]
    fn a_text_longer_than_the_console_moves_only_its_own_row() {
        let options = TableOptions {
            format: Format::Plain,
            columns: vec![EsColumn::Path, EsColumn::Size],
            bom: false,
            header: false,
            double_quote: false,
            line_width: Some(30),
        };
        let items = [
            item(r"C:\repo\a.md", Some(1_905), None, false),
            item(r"C:\repo\node_modules\left-pad\b.md", Some(7), None, false),
        ];
        assert_eq!(
            String::from_utf8(write(options, &items)).unwrap(),
            "C:\\repo                 1,905\n\
             C:\\repo\\node_modules\\left-pad              7\n"
        );
    }

    #[test]
    fn a_unicode_path_is_written_as_utf8_verbatim() {
        // "C:\ağaç\文件名.txt": ğ=C4 9F, ç=C3 A7, 文=E6 96 87, 件=E4 BB B6,
        // 名=E5 90 8D.
        let out = write(
            csv(vec![], false, true),
            &[item(
                "C:\\a\u{11F}a\u{E7}\\\u{6587}\u{4EF6}\u{540D}.txt",
                Some(1),
                None,
                false,
            )],
        );
        assert_eq!(
            out.as_slice(),
            b"\xEF\xBB\xBF\"C:\\a\xC4\x9Fa\xC3\xA7\\\xE6\x96\x87\xE4\xBB\xB6\xE5\x90\x8D.txt\"\r\n"
        );
    }

    /// Minimal RFC-4180-style reader for the parse-back property: BOM strip,
    /// CRLF records, `"`-quoting with `""` unescape. Panics on malformed
    /// input: the property is that our writer never produces any.
    fn parse_back(mut bytes: &[u8], separator: u8) -> Vec<Vec<String>> {
        if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
            bytes = rest;
        }
        let mut records = Vec::new();
        let mut fields = Vec::new();
        let mut field = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'"' if field.is_empty() => {
                    i += 1;
                    loop {
                        match bytes[i] {
                            b'"' if bytes.get(i + 1) == Some(&b'"') => {
                                field.push(b'"');
                                i += 2;
                            }
                            b'"' => {
                                i += 1;
                                break;
                            }
                            other => {
                                field.push(other);
                                i += 1;
                            }
                        }
                    }
                }
                b if b == separator => {
                    fields.push(String::from_utf8(std::mem::take(&mut field)).unwrap());
                    i += 1;
                }
                b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                    fields.push(String::from_utf8(std::mem::take(&mut field)).unwrap());
                    records.push(std::mem::take(&mut fields));
                    i += 2;
                }
                other => {
                    field.push(other);
                    i += 1;
                }
            }
        }
        assert!(field.is_empty() && fields.is_empty(), "unterminated record");
        records
    }

    proptest! {
        /// Arbitrary printable paths (quotes, commas, tabs and unicode
        /// included) and sizes survive a write → naive-reader round trip
        /// field-exactly, in CSV with both quoting modes and in TSV, with and
        /// without header and BOM.
        #[test]
        fn parse_back_recovers_exact_fields(
            rows in prop::collection::vec(
                (
                    "[ -~\tçğı文🎉]{1,40}",
                    prop::option::of(proptest::num::u64::ANY),
                    prop::option::of(proptest::num::i64::ANY),
                    proptest::bool::ANY,
                ),
                0..8,
            ),
            tsv in proptest::bool::ANY,
            double_quote in proptest::bool::ANY,
            header in proptest::bool::ANY,
            bom in proptest::bool::ANY,
        ) {
            let options = TableOptions {
                format: if tsv { Format::Tsv } else { Format::Csv },
                columns: vec![EsColumn::Size, EsColumn::DateModified],
                bom,
                header,
                double_quote,
                line_width: None,
            };
            let items: Vec<ResultItem> = rows
                .iter()
                .map(|(path, size, mtime, is_dir)| item(path, *size, *mtime, *is_dir))
                .collect();
            let out = write(options, &items);

            let mut expected: Vec<Vec<String>> = Vec::new();
            if header {
                expected.push(vec![
                    "Size".into(),
                    "Date Modified".into(),
                    "Filename".into(),
                ]);
            }
            for (path, size, mtime, _) in &rows {
                expected.push(vec![
                    size.map(|s| s.to_string()).unwrap_or_default(),
                    mtime
                        .map(|ft| format_date_local(ft, &TimeZone::UTC))
                        .unwrap_or_default(),
                    path.clone(),
                ]);
            }
            prop_assert_eq!(parse_back(&out, if tsv { b'\t' } else { b',' }), expected);
        }
    }
}
