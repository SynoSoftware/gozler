//! The date resolver: a `dm:`, `dc:` or `rc:` value turned into the UTC
//! bounds the daemon compares, from the query start and its time zone.
//!
//! Calendar periods run between local midnights, with weeks starting on the
//! user's first day of the week, so a daylight-saving change can make a day
//! last 23 or 25 hours. Day and week durations end at the query start and
//! count whole multiples of 24 hours. A comparison of a calendar period
//! compares times at the value's granularity, as es does: `>today` is after
//! today and `<=today` up to the end of today. A comparison of a duration
//! compares ages, as Everything 1.5 does: `<7days` is newer than 7 days and
//! `>7days` older. A range `lower..upper` runs from the start of `lower` to
//! the end of `upper`; a duration as `upper` ends it that long ago, so
//! `30days..7days` is 30 to 7 days ago.
//!
//! The client resolves with its own clock and time zone, and the bounds
//! travel as UTC, so the daemon never needs the client's time zone.

use super::parse::{Malformed, QueryError};
use crate::output::unix_ms_to_filetime;
use jiff::civil::{Date, Weekday};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Span, Timestamp};
use serde::{Deserialize, Serialize};

/// Which date of an entry a date function tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateField {
    /// `dm:`
    Modified,
    /// `dc:`
    Created,
    /// `rc:`
    Changed,
}

impl DateField {
    /// The function's name as a query writes it, with its colon.
    pub fn function(self) -> &'static str {
        match self {
            DateField::Modified => "dm:",
            DateField::Created => "dc:",
            DateField::Changed => "rc:",
        }
    }
}

impl std::fmt::Display for DateField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.function())
    }
}

/// The clock and regional calendar against which date values resolve.
#[derive(Clone, Debug)]
pub struct QueryStart {
    pub now: Timestamp,
    pub time_zone: TimeZone,
    pub week_start: Weekday,
}

/// An inclusive range of FILETIMEs: 100-nanosecond ticks since 1601-01-01
/// UTC, the form the index holds dates in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DateRange {
    pub min: i64,
    pub max: i64,
}

impl DateRange {
    pub fn contains(self, filetime: i64) -> bool {
        self.min <= filetime && filetime <= self.max
    }
}

/// The times from `start` up to, not including, `end`.
#[derive(Clone, Copy)]
struct Period {
    start: Timestamp,
    end: Timestamp,
    /// The period is a duration that ends at the query start, so a
    /// comparison and the end of a range read it as an age.
    age: bool,
}

/// The [`DateRange`] of a value of `field`'s function, read against `start`.
pub(crate) fn date_range(
    value: &str,
    start: &QueryStart,
    field: DateField,
) -> Result<DateRange, QueryError> {
    let value = value.trim();
    // The first tick at or after `at`, and the last tick before it.
    let from = |at: Timestamp| unix_ms_to_filetime(at.as_millisecond());
    let before = |at: Timestamp| from(at) - 1;

    if let Some((lower, upper)) = value.split_once("..") {
        let lower = (!lower.trim().is_empty())
            .then(|| period(lower, start, field))
            .transpose()?;
        let upper = (!upper.trim().is_empty())
            .then(|| period(upper, start, field))
            .transpose()?;
        if let (Some(lower), Some(upper)) = (lower, upper)
            && lower.start > upper.start
        {
            return Err(QueryError::Malformed(Malformed::ReversedDates(
                field,
                value.to_string(),
            )));
        }
        return Ok(DateRange {
            min: lower.map_or(i64::MIN, |p| from(p.start)),
            max: match upper {
                Some(p) if p.age => from(p.start),
                Some(p) => before(p.end),
                None => i64::MAX,
            },
        });
    }

    // Two-character operators before their one-character prefixes.
    for op in [">=", "<=", ">", "<"] {
        if let Some(rest) = value.strip_prefix(op) {
            let p = period(rest, start, field)?;
            if p.age {
                let at = from(p.start);
                return Ok(match op {
                    "<" => DateRange {
                        min: at.saturating_add(1),
                        max: i64::MAX,
                    },
                    "<=" => DateRange {
                        min: at,
                        max: i64::MAX,
                    },
                    ">" => DateRange {
                        min: i64::MIN,
                        max: at.saturating_sub(1),
                    },
                    // The only remaining op, `>=`.
                    _ => DateRange {
                        min: i64::MIN,
                        max: at,
                    },
                });
            }
            return Ok(match op {
                ">=" => DateRange {
                    min: from(p.start),
                    max: i64::MAX,
                },
                ">" => DateRange {
                    min: from(p.end),
                    max: i64::MAX,
                },
                "<=" => DateRange {
                    min: i64::MIN,
                    max: before(p.end),
                },
                // The only remaining op, `<`.
                _ => DateRange {
                    min: i64::MIN,
                    max: before(p.start),
                },
            });
        }
    }
    let p = period(value.strip_prefix('=').unwrap_or(value), start, field)?;
    Ok(DateRange {
        min: from(p.start),
        max: before(p.end),
    })
}

/// Calendar periods use local midnight; durations end at the query start.
fn period(value: &str, start: &QueryStart, field: DateField) -> Result<Period, QueryError> {
    let value = value.trim();
    let malformed = |reason: fn(DateField, String) -> Malformed| {
        QueryError::Malformed(reason(field, value.to_string()))
    };
    let out_of_range = |_| malformed(Malformed::DateOutOfRange);
    let today = || start.now.to_zoned(start.time_zone.clone()).date();
    let lower = value.to_ascii_lowercase();
    // A calendar word comes before the durations, which would read
    // `prev2weeks` as a count of `prev2`.
    let calendar = calendar_period(&lower, today(), start.week_start).map_err(out_of_range)?;
    let (first, end) = match (calendar, lower.as_str()) {
        (Some(period), _) => period,
        (None, "today") => (today(), today().tomorrow().map_err(out_of_range)?),
        (None, "yesterday") => (today().yesterday().map_err(out_of_range)?, today()),
        (None, "tomorrow") => {
            let first = today().tomorrow().map_err(out_of_range)?;
            (first, first.tomorrow().map_err(out_of_range)?)
        }
        // From the start of the month, quarter or year to the start of
        // today, as Everything 1.5 answers.
        (None, "mtd") => (today().first_of_month(), today()),
        (None, "qtd") => {
            let quarter = (today().month() - 1) / 3 * 3 + 1;
            let first = Date::new(today().year(), quarter, 1).map_err(out_of_range)?;
            (first, today())
        }
        (None, "ytd") => (today().first_of_year(), today()),
        (None, _) => {
            let duration = lower.strip_prefix("last").unwrap_or(&lower);
            // The units Everything 1.5 reads after a count, singular,
            // plural or abbreviated. Seconds to weeks have a fixed length;
            // months and years step back on the local calendar.
            for (unit, seconds, months) in [
                ("s", 1, 0),
                ("sec", 1, 0),
                ("secs", 1, 0),
                ("second", 1, 0),
                ("seconds", 1, 0),
                ("m", 60, 0),
                ("min", 60, 0),
                ("mins", 60, 0),
                ("minute", 60, 0),
                ("minutes", 60, 0),
                ("h", 3_600, 0),
                ("hrs", 3_600, 0),
                ("hour", 3_600, 0),
                ("hours", 3_600, 0),
                ("d", 86_400, 0),
                ("day", 86_400, 0),
                ("days", 86_400, 0),
                ("w", 604_800, 0),
                ("week", 604_800, 0),
                ("weeks", 604_800, 0),
                ("mo", 0, 1),
                ("month", 0, 1),
                ("months", 0, 1),
                ("y", 0, 12),
                ("year", 0, 12),
                ("years", 0, 12),
            ] {
                // A unit ends many words, such as `monday` or `lastmonth`,
                // so it is one only after a number.
                let Some(count) = duration.strip_suffix(unit) else {
                    continue;
                };
                if count.is_empty() || !count.bytes().all(|b| b.is_ascii_digit()) {
                    continue;
                }
                let count = count
                    .parse::<u32>()
                    .ok()
                    .filter(|&count| count > 0)
                    .ok_or_else(|| {
                        malformed(if seconds == 86_400 {
                            Malformed::Days
                        } else {
                            Malformed::Date
                        })
                    })?;
                let first = if months > 0 {
                    let back = Span::new()
                        .try_months(i64::from(count) * months)
                        .map_err(out_of_range)?;
                    let now = start.now.to_zoned(start.time_zone.clone());
                    now.checked_sub(back).map_err(out_of_range)?.timestamp()
                } else {
                    let length = SignedDuration::from_secs(i64::from(count) * seconds);
                    start.now.checked_sub(length).map_err(out_of_range)?
                };
                return Ok(Period {
                    start: first,
                    end: start.now,
                    age: true,
                });
            }
            match named(&lower, today()).map_err(out_of_range)? {
                Some(period) => period,
                None => match iso_date(value) {
                    Some(date) => (date, date.tomorrow().map_err(out_of_range)?),
                    None => year_or_month(value).ok_or_else(|| malformed(Malformed::Date))?,
                },
            }
        }
    };
    let midnight = |date: Date| -> Result<Timestamp, QueryError> {
        Ok(date
            .to_zoned(start.time_zone.clone())
            .map_err(out_of_range)?
            .timestamp())
    };
    Ok(Period {
        start: midnight(first)?,
        end: midnight(end)?,
        age: false,
    })
}

/// The calendar period a word names: `this`, `current`, `last`, `past`,
/// `prev`, `previous`, `next` or `coming` before `day`, `week`, `month` or
/// `year`. `prev`, `previous` and `next` also take a count, as Everything 1.5
/// reads them: `prev2weeks` is the two weeks before this one, and
/// `next3days` the three days after today. `last` with a count is a
/// duration, which the caller reads.
fn calendar_period(
    value: &str,
    today: Date,
    week_start: Weekday,
) -> Result<Option<(Date, Date)>, jiff::Error> {
    let Some((rest, offset, takes_count)) = [
        ("this", 0, false),
        ("current", 0, false),
        ("last", -1, false),
        ("past", -1, false),
        ("previous", -1, true),
        ("prev", -1, true),
        ("next", 1, true),
        ("coming", 1, false),
    ]
    .into_iter()
    .find_map(|(prefix, offset, takes_count)| {
        value
            .strip_prefix(prefix)
            .map(|rest| (rest, offset, takes_count))
    }) else {
        return Ok(None);
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let (count, unit) = rest.split_at(digits);
    let (count, unit) = match count {
        "" => (1, unit),
        _ if !takes_count => return Ok(None),
        count => match count.parse::<i64>() {
            Ok(count) if count > 0 => (count, unit.strip_suffix('s').unwrap_or(unit)),
            _ => return Ok(None),
        },
    };
    let (first, length) = match unit {
        "day" => (today, Span::new().days(1)),
        "week" => (
            today.checked_sub(Span::new().days(today.weekday().since(week_start)))?,
            Span::new().weeks(1),
        ),
        "month" => (today.first_of_month(), Span::new().months(1)),
        "year" => (today.first_of_year(), Span::new().years(1)),
        _ => return Ok(None),
    };
    // A count before this period reaches back by the count, and one after
    // it starts right after it.
    let first =
        first.checked_add(length.checked_mul(if offset < 0 { -count } else { offset })?)?;
    Ok(Some((
        first,
        first.checked_add(length.checked_mul(count)?)?,
    )))
}

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// The month a name or its first three letters name, 1 to 12.
fn month_named(name: &str) -> Option<i8> {
    let at = MONTHS
        .iter()
        .position(|month| name == *month || name.len() == 3 && month.starts_with(name))?;
    Some(i8::try_from(at + 1).expect("a year has 12 months"))
}

fn weekday_named(name: &str) -> Option<Weekday> {
    Some(match name {
        "mon" | "monday" => Weekday::Monday,
        "tue" | "tues" | "tuesday" => Weekday::Tuesday,
        "wed" | "wednesday" => Weekday::Wednesday,
        "thu" | "thur" | "thurs" | "thursday" => Weekday::Thursday,
        "fri" | "friday" => Weekday::Friday,
        "sat" | "saturday" => Weekday::Saturday,
        "sun" | "sunday" => Weekday::Sunday,
        _ => return None,
    })
}

/// The day a weekday name names, or the month a month name names: the most
/// recent one that has begun, today included, as Everything 1.5 answers, so
/// `nov` in November is this month and `tue` on a Tuesday is today. A month
/// name may carry a year, as `may2025`, `dec-2025` and `2026nov` do.
fn named(value: &str, today: Date) -> Result<Option<(Date, Date)>, jiff::Error> {
    if let Some(weekday) = weekday_named(value) {
        let day = today.checked_sub(Span::new().days(today.weekday().since(weekday)))?;
        return Ok(Some((day, day.tomorrow()?)));
    }
    let letters = value.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (name, year) = if letters > 0 {
        let (name, rest) = value.split_at(letters);
        (name, rest.strip_prefix('-').unwrap_or(rest))
    } else {
        let digits = value.bytes().take_while(u8::is_ascii_digit).count();
        let (year, name) = value.split_at(digits);
        (name, year)
    };
    let Some(month) = month_named(name) else {
        return Ok(None);
    };
    let year = match year {
        "" if month <= today.month() => today.year(),
        "" => today.year() - 1,
        year if year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()) => {
            year.parse().expect("four digits are a year")
        }
        _ => return Ok(None),
    };
    let first = Date::new(year, month, 1)?;
    Ok(Some((first, first.checked_add(Span::new().months(1))?)))
}

/// The date `YYYY-MM-DD` writes, when it is a real one.
fn iso_date(value: &str) -> Option<Date> {
    let bytes = value.as_bytes();
    let shaped = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
    if !shaped {
        return None;
    }
    let year = value[..4].parse().ok()?;
    let month = value[5..7].parse().ok()?;
    let day = value[8..].parse().ok()?;
    Date::new(year, month, day).ok()
}

/// The first day of the year `YYYY` or the month `YYYY-MM` writes, and the
/// first day after it.
fn year_or_month(value: &str) -> Option<(Date, Date)> {
    let digits =
        |text: &str, len: usize| text.len() == len && text.bytes().all(|b| b.is_ascii_digit());
    let (year, month) = match value.split_once('-') {
        Some((year, month)) if digits(month, 2) => (year, Some(month)),
        Some(_) => return None,
        None => (value, None),
    };
    if !digits(year, 4) {
        return None;
    }
    let year = year.parse().ok()?;
    let (first, length) = match month {
        Some(month) => (
            Date::new(year, month.parse().ok()?, 1).ok()?,
            Span::new().months(1),
        ),
        None => (Date::new(year, 1, 1).ok()?, Span::new().years(1)),
    };
    Some((first, first.checked_add(length).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `7d`, `3h` and `2w` are `7days`, `3hours` and `2weeks`; `2026` is that
    /// year and `2026-03` that month, from local midnight; a word that only
    /// ends in such a letter, such as `lastmonth`, keeps its meaning.
    #[test]
    fn short_units_a_year_and_a_month() {
        let start = start("2026-10-31T12:00:00Z", TimeZone::UTC);
        for (short, long) in [("7d", "7days"), ("3h", "3hours"), ("last2w", "2weeks")] {
            assert_eq!(range(short, &start), range(long, &start), "{short}");
        }
        assert_eq!(
            range("2026", &start),
            between("2026-01-01T00:00:00Z", "2027-01-01T00:00:00Z")
        );
        assert_eq!(
            range("2026-03", &start),
            between("2026-03-01T00:00:00Z", "2026-04-01T00:00:00Z")
        );
        assert_eq!(
            range("lastmonth", &start),
            between("2026-09-01T00:00:00Z", "2026-10-01T00:00:00Z")
        );
        for value in ["0d", "d", "2026-3", "2026-13", "26"] {
            assert!(
                date_range(value, &start, DateField::Modified).is_err(),
                "{value}"
            );
        }
    }

    /// US Eastern time as a POSIX rule, so the tests do not depend on the
    /// time zone database or the machine's zone: daylight saving from the
    /// second Sunday of March to the first Sunday of November.
    fn eastern() -> TimeZone {
        TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").expect("a valid rule")
    }

    fn start(now: &str, time_zone: TimeZone) -> QueryStart {
        QueryStart {
            week_start: jiff::civil::Weekday::Monday,
            now: now.parse().expect("an RFC 3339 instant"),
            time_zone,
        }
    }

    /// The FILETIME of an RFC 3339 instant.
    fn ft(instant: &str) -> i64 {
        let at: Timestamp = instant.parse().expect("an RFC 3339 instant");
        unix_ms_to_filetime(at.as_millisecond())
    }

    /// The range from the first tick of `from` to the last tick before
    /// `until`.
    fn between(from: &str, until: &str) -> DateRange {
        DateRange {
            min: ft(from),
            max: ft(until) - 1,
        }
    }

    fn range(value: &str, start: &QueryStart) -> DateRange {
        date_range(value, start, DateField::Modified).unwrap_or_else(|e| panic!("{value}: {e}"))
    }

    #[test]
    fn recent_minutes_and_hours_end_at_the_query_start() {
        let start = start("2026-10-31T12:00:00Z", TimeZone::UTC);
        assert_eq!(
            range("10minutes", &start),
            between("2026-10-31T11:50:00Z", "2026-10-31T12:00:00Z")
        );
        assert_eq!(
            range("last2hours", &start),
            between("2026-10-31T10:00:00Z", "2026-10-31T12:00:00Z")
        );
        for value in ["0minutes", "-1hours", "999999999999hours"] {
            assert!(
                date_range(value, &start, DateField::Modified).is_err(),
                "{value}"
            );
        }
    }

    /// A calendar day starts at local midnight, not at UTC midnight or at the
    /// query start: half an hour after midnight, a file from one tick before
    /// midnight is yesterday's.
    #[test]
    fn a_day_runs_from_local_midnight_to_the_next() {
        let start = start("2026-10-18T04:30:00Z", eastern());
        let today = range("today", &start);
        assert_eq!(
            today,
            between("2026-10-18T04:00:00Z", "2026-10-19T04:00:00Z")
        );
        assert_eq!(range("2026-10-18", &start), today);
        let midnight = ft("2026-10-18T04:00:00Z");
        assert!(today.contains(midnight));
        assert!(!today.contains(midnight - 1));
        assert!(range("yesterday", &start).contains(midnight - 1));
    }

    /// `Ndays` ends at the query start, so a timestamp in the future, which a
    /// skewed clock or an archive can give a file, is not in the last days,
    /// though it is in today and newer than 7 days.
    #[test]
    fn a_future_timestamp_is_today_but_not_in_the_last_days() {
        let start = start("2026-10-18T12:00:00Z", TimeZone::UTC);
        let future = ft("2026-10-18T18:00:00Z");
        let week = range("7days", &start);
        assert_eq!(
            week,
            between("2026-10-11T12:00:00Z", "2026-10-18T12:00:00Z")
        );
        assert!(!week.contains(future));
        assert!(range("today", &start).contains(future));
        assert!(range("<7days", &start).contains(future));
        assert!(!range(">7days", &start).contains(future));
        assert!(!range(">today", &start).contains(future));
        assert_eq!(range("last7days", &start), week);
        assert_eq!(range("1weeks", &start), week);
    }

    #[test]
    fn calendar_periods_follow_the_regional_week_start() {
        let mut start = start("2026-10-18T12:00:00Z", TimeZone::UTC);
        assert_eq!(
            range("thisweek", &start),
            between("2026-10-12T00:00:00Z", "2026-10-19T00:00:00Z")
        );
        start.week_start = Weekday::Sunday;
        assert_eq!(
            range("thisweek", &start),
            between("2026-10-18T00:00:00Z", "2026-10-25T00:00:00Z")
        );
        assert_eq!(
            range("lastweek", &start),
            between("2026-10-11T00:00:00Z", "2026-10-18T00:00:00Z")
        );
    }

    #[test]
    fn calendar_periods_cross_month_and_year_boundaries() {
        let start = start("2024-01-15T12:00:00Z", TimeZone::UTC);
        for (value, from, until) in [
            ("lastmonth", "2023-12-01T00:00:00Z", "2024-01-01T00:00:00Z"),
            ("thismonth", "2024-01-01T00:00:00Z", "2024-02-01T00:00:00Z"),
            ("nextmonth", "2024-02-01T00:00:00Z", "2024-03-01T00:00:00Z"),
            ("lastyear", "2023-01-01T00:00:00Z", "2024-01-01T00:00:00Z"),
            ("thisyear", "2024-01-01T00:00:00Z", "2025-01-01T00:00:00Z"),
        ] {
            assert_eq!(range(value, &start), between(from, until), "{value}");
        }
        assert_eq!(range("pastmonth", &start), range("lastmonth", &start));
        assert_eq!(range(">=lastmonth", &start).min, ft("2023-12-01T00:00:00Z"));
    }

    /// A day of a daylight-saving change lasts 23 or 25 hours, and the last
    /// days stay whole multiples of 24 hours across the change.
    #[test]
    fn a_daylight_saving_change_moves_midnight_but_not_the_last_days() {
        let start = start("2026-03-10T12:00:00Z", eastern());
        assert_eq!(
            range("2026-03-08", &start),
            between("2026-03-08T05:00:00Z", "2026-03-09T04:00:00Z")
        );
        assert_eq!(
            range("2026-11-01", &start),
            between("2026-11-01T04:00:00Z", "2026-11-02T05:00:00Z")
        );
        assert_eq!(range("7days", &start).min, ft("2026-03-03T12:00:00Z"));
        assert_eq!(
            range("lastweek", &start),
            between("2026-03-02T05:00:00Z", "2026-03-09T04:00:00Z")
        );
    }

    /// A comparison compares times at the value's granularity, as es does,
    /// and a range runs from the start of its lower value to the end of its
    /// upper one.
    #[test]
    fn comparisons_and_ranges_bound_by_whole_days() {
        let start = start("2026-10-18T12:00:00Z", TimeZone::UTC);
        let day = |date: &str| format!("{date}T00:00:00Z");
        assert_eq!(range(">2026-10-17", &start).min, ft(&day("2026-10-18")));
        assert_eq!(range(">=2026-10-17", &start).min, ft(&day("2026-10-17")));
        assert_eq!(range("<2026-10-17", &start).max, ft(&day("2026-10-17")) - 1);
        assert_eq!(
            range("<=2026-10-17", &start).max,
            ft(&day("2026-10-18")) - 1
        );
        assert_eq!(
            range("2026-01-01..2026-03-31", &start),
            between(&day("2026-01-01"), &day("2026-04-01"))
        );
        assert_eq!(
            range("2026-10-17..", &start),
            DateRange {
                min: ft(&day("2026-10-17")),
                max: i64::MAX,
            }
        );
    }

    /// A comparison of a duration compares ages, as Everything 1.5 answers
    /// (owner ruling): `<7days` is newer than 7 days, `>7days` older. A
    /// calendar date and `lastweek` still compare as times. Reading a
    /// duration as a time again would swap what every script asks for.
    #[test]
    fn a_compared_duration_is_an_age() {
        let start = start("2026-10-18T12:00:00Z", TimeZone::UTC);
        let (day_old, nine_days_old) = (ft("2026-10-17T12:00:00Z"), ft("2026-10-09T12:00:00Z"));
        let newer = range("<7days", &start);
        assert!(newer.contains(day_old) && !newer.contains(nine_days_old));
        let older = range(">7days", &start);
        assert!(older.contains(nine_days_old) && !older.contains(day_old));
        assert_eq!(range("<=7days", &start).min, ft("2026-10-11T12:00:00Z"));
        assert_eq!(range(">=1w", &start).max, ft("2026-10-11T12:00:00Z"));
        assert_eq!(
            range("<2026-10-17", &start).max,
            ft("2026-10-17T00:00:00Z") - 1
        );
        assert_eq!(
            range("<lastweek", &start).max,
            ft("2026-10-05T00:00:00Z") - 1
        );
    }

    /// A duration that ends a range ends it that long ago. Read as a period up
    /// to now, it would let the last 7 days through.
    #[test]
    fn a_duration_ends_a_range_that_long_ago() {
        let start = start("2026-10-18T12:00:00Z", TimeZone::UTC);
        let month_to_week = range("30days..7days", &start);
        assert!(month_to_week.contains(ft("2026-10-08T12:00:00Z")));
        assert!(!month_to_week.contains(ft("2026-10-17T12:00:00Z")));
    }

    /// A duration's unit may be singular or short, as Everything 1.5 reads
    /// it, and months and years step back on the calendar, not by a fixed
    /// length.
    #[test]
    fn a_duration_unit_is_singular_plural_or_short() {
        let start = start("2026-10-18T12:00:00Z", TimeZone::UTC);
        for (value, from) in [
            ("1week", "2026-10-11T12:00:00Z"),
            ("30s", "2026-10-18T11:59:30Z"),
            ("1mo", "2026-09-18T12:00:00Z"),
            ("2years", "2024-10-18T12:00:00Z"),
        ] {
            assert_eq!(range(value, &start).min, ft(from), "{value}");
        }
    }

    /// The calendar words of Everything 1.5: `thisday`, `mtd`, `qtd` and
    /// `ytd` up to the start of today, `prev` and `next` with a count, and a
    /// month or weekday name as the most recent one begun, today included.
    /// 2026-10-18 is a Sunday in October, so `oct` is this month and `nov`
    /// last year's.
    #[test]
    fn calendar_words_month_and_weekday_names() {
        let start = start("2026-10-18T12:00:00Z", TimeZone::UTC);
        let day = |date: &str| format!("{date}T00:00:00Z");
        for (value, from, until) in [
            ("thisday", "2026-10-18", "2026-10-19"),
            ("prevday", "2026-10-17", "2026-10-18"),
            ("mtd", "2026-10-01", "2026-10-18"),
            ("qtd", "2026-10-01", "2026-10-18"),
            ("ytd", "2026-01-01", "2026-10-18"),
            ("prev2weeks", "2026-09-28", "2026-10-12"),
            ("previousweek", "2026-10-05", "2026-10-12"),
            ("next3days", "2026-10-19", "2026-10-22"),
            ("nextmonth", "2026-11-01", "2026-12-01"),
            ("oct", "2026-10-01", "2026-11-01"),
            ("november", "2025-11-01", "2025-12-01"),
            ("may2025", "2025-05-01", "2025-06-01"),
            ("2026nov", "2026-11-01", "2026-12-01"),
            ("sun", "2026-10-18", "2026-10-19"),
            ("wednesday", "2026-10-14", "2026-10-15"),
            ("thurs", "2026-10-15", "2026-10-16"),
        ] {
            assert_eq!(
                range(value, &start),
                between(&day(from), &day(until)),
                "{value}"
            );
        }
        for value in ["prev0weeks", "thisweeks", "lastdays", "oct20", "fooday"] {
            assert!(
                date_range(value, &start, DateField::Modified).is_err(),
                "{value}"
            );
        }
    }

    /// A value that names no period is invalid input, not a test that
    /// matches nothing, and so is a range whose lower value starts after its
    /// upper one.
    #[test]
    fn a_bad_date_or_a_reversed_range_is_refused() {
        let start = start("2026-10-18T12:00:00Z", TimeZone::UTC);
        for value in [
            "2026-03-31..2026-01-01",
            "7days..30days",
            "2026-02-30",
            "0days",
            "0weeks",
            "lastdays",
            "999999999999weeks",
            "10/18/2026",
            "",
        ] {
            assert!(
                matches!(
                    date_range(value, &start, DateField::Modified),
                    Err(QueryError::Malformed(
                        Malformed::ReversedDates(..) | Malformed::Days(..) | Malformed::Date(..)
                    ))
                ),
                "{value}"
            );
        }
    }
}
