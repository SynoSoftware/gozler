//! The table layout of the reports people read, `gozler --status` and
//! `gozlerd scan`.

use std::io::{self, Write};

/// Writes `rows`, the header first, with each column as wide as its widest
/// cell. A column set in `figures` is right-aligned with its header, so
/// figures above each other line up by their digits.
///
/// # Errors
///
/// The error of writing to `out`.
pub fn write_columns<const N: usize>(
    rows: &[[String; N]],
    figures: [bool; N],
    out: &mut impl Write,
) -> io::Result<()> {
    let mut widths = [0; N];
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = cell.chars().count().max(*width);
        }
    }
    for row in rows {
        let line: String = (row.iter().zip(widths).zip(figures))
            .map(|((cell, width), figure)| {
                if figure {
                    format!("{cell:>width$}  ")
                } else {
                    format!("{cell:<width$}  ")
                }
            })
            .collect();
        writeln!(out, "{}", line.trim_end())?;
    }
    Ok(())
}
