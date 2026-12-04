//! The one writer of a result set, page by page, for `gozler`'s stdout and
//! `-export-*` files and for the window's Export, so both write the same
//! bytes for the same rows.

use super::{TableOptions, TableWriter, format_date_local};
use crate::index::writes::Written;
use crate::proto::{QueryResults, ResultItem};
use crate::query::MatchSums;
use jiff::tz::TimeZone;
use serde::Serialize;
use std::io::{self, Write};

#[cfg(test)]
mod corpus;

/// How a [`ResultWriter`] writes the rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResultFormat {
    /// Plain text, CSV, TSV or TXT, through [`TableWriter`].
    Table(TableOptions),
    /// One JSON object at the end: every page, folded with
    /// [`QueryResults::add_page`]. Its `more` says whether `limit`, the
    /// query's `-n`, left matches out.
    Json { limit: Option<u32> },
}

/// Writes one result set as its pages arrive, so a large export never waits
/// for or holds the whole set. JSON is the exception: it is one object, so it
/// is written when the last page has arrived.
pub struct ResultWriter<W: Write> {
    out: W,
    rows: Rows,
}

enum Rows {
    Table(TableWriter),
    Json {
        pages: Option<QueryResults>,
        limit: Option<u32>,
        time_zone: TimeZone,
    },
}

impl<W: Write> ResultWriter<W> {
    /// Dates are local time in `time_zone`.
    pub fn new(format: ResultFormat, time_zone: TimeZone, out: W) -> Self {
        let rows = match format {
            ResultFormat::Table(options) => Rows::Table(TableWriter::new(options, time_zone)),
            ResultFormat::Json { limit } => Rows::Json {
                pages: None,
                limit,
                time_zone,
            },
        };
        Self { out, rows }
    }

    /// Writes one page, the first with the byte order mark and the header
    /// that the format asks for.
    ///
    /// # Errors
    ///
    /// The error of writing to `out`.
    pub fn page(&mut self, page: QueryResults) -> io::Result<()> {
        match &mut self.rows {
            Rows::Table(table) => {
                let mut bytes = Vec::new();
                table.write_page(&page.items, &mut bytes);
                self.out.write_all(&bytes)
            }
            Rows::Json { pages, .. } => {
                match pages {
                    None => *pages = Some(page),
                    Some(all) => all.add_page(page),
                }
                Ok(())
            }
        }
    }

    /// Writes what the pages left to write, and flushes.
    ///
    /// # Errors
    ///
    /// The error of writing to `out`.
    pub fn finish(mut self) -> io::Result<()> {
        if let Rows::Json {
            pages: Some(all),
            limit,
            time_zone,
        } = &self.rows
        {
            let json = serde_json::to_string_pretty(&JsonResults::new(all, *limit, time_zone))
                .expect("QueryResults holds only numbers, strings and flags, which serialize");
            writeln!(self.out, "{json}")?;
        }
        self.out.flush()
    }
}

// Stdout's `more` describes omitted matches; the pipe's describes frames
// still to come. Dates are readable here without changing the wire format.
#[derive(Serialize)]
struct JsonResults<'a> {
    total: u64,
    items: Vec<JsonItem<'a>>,
    more: bool,
    volumes_incomplete: bool,
    metadata_pending: bool,
    writes_partial: bool,
    generation: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    sums: Option<&'a MatchSums>,
}

#[derive(Serialize)]
struct JsonItem<'a> {
    #[serde(flatten)]
    item: &'a ResultItem,
    #[serde(skip_serializing_if = "Option::is_none")]
    mtime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    created: Option<String>,
    #[serde(flatten)]
    written: Option<JsonWritten>,
}

/// An item's Written: `null` when no byte of it is known, and with
/// `written_at_least` when it is only the least the writes put on the disk.
#[derive(Serialize)]
struct JsonWritten {
    written: Option<u64>,
    written_at_least: bool,
}

impl JsonWritten {
    fn of(item: &ResultItem) -> Option<JsonWritten> {
        let writes = item.writes?;
        let written = Written::of(writes.written, writes.marks);
        Some(JsonWritten {
            written: written.known(),
            written_at_least: matches!(written, Written::AtLeast(_)),
        })
    }
}

impl<'a> JsonResults<'a> {
    fn new(all: &'a QueryResults, limit: Option<u32>, time_zone: &TimeZone) -> Self {
        let date = |filetime: Option<i64>| {
            filetime
                .map(|value| format_date_local(value, time_zone))
                .filter(|text| !text.is_empty())
        };
        Self {
            total: all.total,
            items: all
                .items
                .iter()
                .map(|item| JsonItem {
                    item,
                    mtime: date(item.mtime_ft),
                    created: date(item.created_ft),
                    written: JsonWritten::of(item),
                })
                .collect(),
            // From the totals, not the items: the daemon drops rows while
            // paging (a file deleted since the scan, one without a full
            // path), and a dropped row is not a match the limit left out.
            more: limit.is_some_and(|n| all.total > u64::from(n)),
            volumes_incomplete: all.volumes_incomplete,
            metadata_pending: all.metadata_pending,
            writes_partial: all.writes_partial,
            generation: all.generation,
            sums: all.sums.as_ref(),
        }
    }
}
