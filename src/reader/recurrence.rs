//! Ported from MPXJ: src/main/java/org/mpxj/RecurringData.java, the
//! `readRecurringData` method of
//! org/mpxj/mpp/AbstractCalendarAndExceptionFactory.java, and
//! `populateExpandedExceptions` in org/mpxj/ProjectCalendar.java.
//! Copyright (c) Packwood Software, Jon Iles. Licensed under the GNU Lesser
//! General Public License, version 2.1 or later.
//!
//! Calendar exceptions that repeat, such as "the first Monday of every
//! month" or "every second Friday". An exception record holds the first and
//! last date of the repeat and how it repeats. Reading only the dates makes
//! every day between them an exception, so each repeat is expanded here into
//! the single days it falls on.

use std::collections::BTreeMap;

use crate::error::{corrupt, MppResult};
use crate::model::CalendarException;
use crate::reader::depth::TextBudget;
use crate::util::{days_in_month, get_byte, get_short, MppDate};

/// Most days that repeating exceptions may fall on in one file, counting
/// every calendar. Dates are stored as 16 bit day numbers, so one exception
/// falls on at most 65,535 days; an exception on every working day for 30
/// years falls on about 7,800.
pub(crate) const MAX_RECURRING_DAYS: usize = 1_000_000;

/// What an exception that gives one range or day counts for in the file's
/// [`TextBudget`], beside its name: about its size in the output. One that is
/// stored once in the file takes 92 bytes or more there, for which the budget
/// allows several times this, so only copies can use the budget up.
const EXCEPTION_SIZE: usize = 256;

/// How an exception repeats. Weekdays are numbered from Sunday = 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recurrence {
    /// Every `every` days, 2 or more.
    Daily { every: i32 },
    /// On each weekday in the `days` bitmap (bit 0 = Sunday), every `every`
    /// weeks.
    Weekly { days: u8, every: i32 },
    /// On day `day` of the month, every `every` months.
    MonthlyDay { day: i32, every: i32 },
    /// On the `nth` `weekday` of the month (5 = the last), every `every`
    /// months.
    MonthlyWeekday { nth: i32, weekday: i64, every: i32 },
    /// On `day` `month` every year.
    YearlyDay { month: u8, day: i32 },
    /// On the `nth` `weekday` of `month` every year.
    YearlyWeekday { month: u8, nth: i32, weekday: i64 },
}

impl Recurrence {
    /// Read the repeat from the exception record at `offset`, or `None` if
    /// the exception is one unbroken range of dates.
    ///
    /// The layout is that of `readRecurringData`: a type at 72 (1 every day,
    /// 2 and 3 yearly, 4 and 5 monthly, 6 weekly, 7 every n days) and its
    /// settings at 76 to 79. The mpp-reader crate (src/formats/mpp/
    /// calendar.rs, version 0.2.0), written separately, reads the same. A
    /// type or setting outside these is taken as one range, as before.
    pub(crate) fn read(data: &[u8], offset: usize) -> Option<Recurrence> {
        let byte = |at: usize| i32::from(get_byte(data, offset + at));
        let short = |at: usize| get_short(data, offset + at) & 0xFFFF;
        // Weekdays are stored with Sunday = 3.
        let weekday = |at: usize| {
            let day = byte(at) - 3;
            (0..7).contains(&day).then_some(i64::from(day))
        };
        let month = |at: usize| {
            let month = byte(at) + 1;
            (1..=12).contains(&month).then_some(month as u8)
        };
        match short(72) {
            2 => Some(Recurrence::YearlyDay {
                month: month(76)?,
                day: byte(77),
            }),
            3 => Some(Recurrence::YearlyWeekday {
                month: month(76)?,
                nth: byte(77) + 1,
                weekday: weekday(78)?,
            }),
            4 => Some(Recurrence::MonthlyDay {
                day: byte(76),
                every: byte(78),
            }),
            5 => Some(Recurrence::MonthlyWeekday {
                nth: byte(76) + 1,
                weekday: weekday(77)?,
                every: short(78),
            }),
            6 => Some(Recurrence::Weekly {
                days: byte(76) as u8,
                every: short(78),
            }),
            7 if short(76) > 1 => Some(Recurrence::Daily { every: short(76) }),
            _ => None,
        }
    }

    /// Order in which Project applies repeating exceptions that fall on the
    /// same day, the strongest last (`ORDERED_RECURRENCE_TYPES`).
    fn strength(&self) -> u8 {
        match self {
            Recurrence::Weekly { .. } => 0,
            Recurrence::MonthlyDay { .. } | Recurrence::MonthlyWeekday { .. } => 1,
            Recurrence::YearlyDay { .. } | Recurrence::YearlyWeekday { .. } => 2,
            Recurrence::Daily { .. } => 3,
        }
    }

    /// The days from `from` to `to`, both included, that the repeat falls
    /// on, in order. Stops once `limit` days are passed, so at most
    /// `limit + 1` are returned.
    fn days(&self, from: MppDate, to: MppDate, limit: usize) -> Vec<MppDate> {
        let mut days = Vec::new();
        // Every step moves on by at least a day, and dates are at most
        // 65,535 days apart.
        let mut add = |date: MppDate| {
            if date >= from && date <= to {
                days.push(date);
            }
            date <= to && days.len() <= limit
        };
        match *self {
            Recurrence::Daily { every } => {
                let mut date = from;
                while add(date) {
                    date = date.plus_days(i64::from(every.max(1)));
                }
            }
            Recurrence::Weekly {
                days: bitmap,
                every,
            } => {
                // Weeks start on Sunday, and the first is the one `from` is
                // in.
                let mut sunday = from.plus_days(-from.weekday());
                while sunday <= to {
                    for day in (0..7).filter(|day| bitmap & (1 << day) != 0) {
                        if !add(sunday.plus_days(day)) {
                            return days;
                        }
                    }
                    sunday = sunday.plus_days(7 * i64::from(every.max(1)));
                }
            }
            Recurrence::MonthlyDay { day, every } => {
                let mut month = first_of_month(from);
                if day < i32::from(from.day) {
                    month = plus_months(month, 1);
                }
                while add(day_of_month(month, day)) {
                    month = plus_months(month, every.max(1));
                }
            }
            Recurrence::MonthlyWeekday {
                nth,
                weekday,
                every,
            } => {
                let mut month = first_of_month(from);
                while add(nth_weekday(month, nth, weekday)) {
                    month = plus_months(month, every.max(1));
                }
            }
            Recurrence::YearlyDay { month, day } => {
                let mut month = MppDate::new(from.year, month, 1);
                while add(day_of_month(month, day)) {
                    month.year += 1;
                }
            }
            Recurrence::YearlyWeekday {
                month,
                nth,
                weekday,
            } => {
                let mut month = MppDate::new(from.year, month, 1);
                while add(nth_weekday(month, nth, weekday)) {
                    month.year += 1;
                }
            }
        }
        days
    }
}

fn first_of_month(date: MppDate) -> MppDate {
    MppDate::new(date.year, date.month, 1)
}

fn plus_months(first: MppDate, months: i32) -> MppDate {
    let total = i32::from(first.month) - 1 + months;
    MppDate::new(first.year + total / 12, (total % 12) as u8 + 1, 1)
}

/// Day `day` of a month, or its last day if it is shorter.
fn day_of_month(first: MppDate, day: i32) -> MppDate {
    let last = days_in_month(first.year, first.month) as i32;
    MppDate::new(first.year, first.month, day.clamp(1, last) as u8)
}

/// The `nth` `weekday` of a month, or the last for an `nth` over 4.
fn nth_weekday(first: MppDate, nth: i32, weekday: i64) -> MppDate {
    if nth > 4 {
        let last = day_of_month(first, 31);
        return last.plus_days(-(last.weekday() - weekday).rem_euclid(7));
    }
    let to_first = (weekday - first.weekday()).rem_euclid(7);
    first.plus_days(to_first + 7 * i64::from(nth.max(1) - 1))
}

/// Replace each repeating exception of one calendar with one exception for
/// each day it falls on.
///
/// Where several fall on one day only the one Project applies is kept, so a
/// repeat never covers a day that an unbroken range covers. The ranges come
/// first, in file order, then the single days in date order.
///
/// `budget` is what is left of [`MAX_RECURRING_DAYS`] for the file. Each day
/// gets a copy of the exception's name, which is counted in `text`, as the
/// other exceptions are.
pub(crate) fn expand(
    exceptions: Vec<(CalendarException, Option<Recurrence>)>,
    budget: &mut usize,
    text: &TextBudget,
) -> MppResult<Vec<CalendarException>> {
    let charge = |exception: &CalendarException| {
        let name = exception.name.as_ref().map_or(0, String::len);
        text.charge("calendar exception names", name)
    };
    // Calendars can share one record, and each gets a copy.
    let charge_one = |exception: &CalendarException| {
        text.charge("calendar exceptions", EXCEPTION_SIZE)?;
        charge(exception)
    };
    let mut ranges = Vec::new();
    let mut repeats = Vec::new();
    for (exception, recurrence) in exceptions {
        match (recurrence, exception.from_date, exception.to_date) {
            (Some(recurrence), Some(from), Some(to)) => {
                let days = recurrence.days(from, to, *budget);
                *budget = budget.checked_sub(days.len()).ok_or_else(|| {
                    corrupt(format!(
                        "repeating calendar exceptions fall on more than {MAX_RECURRING_DAYS} days"
                    ))
                })?;
                // As in MPXJ, a repeat that falls on one day counts as a
                // plain exception.
                if let [day] = days[..] {
                    charge_one(&exception)?;
                    ranges.push(CalendarException {
                        from_date: Some(day),
                        to_date: Some(day),
                        ..exception
                    });
                } else {
                    repeats.push((recurrence.strength(), exception, days));
                }
            }
            _ => {
                charge_one(&exception)?;
                ranges.push(exception);
            }
        }
    }
    if repeats.is_empty() {
        return Ok(ranges);
    }

    // Later entries replace earlier ones; the sort keeps file order within a
    // kind.
    repeats.sort_by_key(|(strength, _, _)| *strength);
    let mut by_day: BTreeMap<MppDate, usize> = BTreeMap::new();
    for (index, (_, _, days)) in repeats.iter().enumerate() {
        by_day.extend(days.iter().map(|&day| (day, index)));
    }
    for range in &ranges {
        if let (Some(from), Some(to)) = (range.from_date, range.to_date) {
            if from <= to {
                let covered: Vec<MppDate> = by_day.range(from..=to).map(|(&day, _)| day).collect();
                for day in covered {
                    by_day.remove(&day);
                }
            }
        }
    }
    ranges.reserve(by_day.len());
    for (day, index) in by_day {
        let exception = &repeats[index].1;
        charge(exception)?;
        ranges.push(CalendarException {
            from_date: Some(day),
            to_date: Some(day),
            ..exception.clone()
        });
    }
    Ok(ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(text: &str) -> MppDate {
        let mut parts = text.split('-').map(|p| p.parse::<i32>().unwrap());
        let (y, m, d) = (parts.next(), parts.next(), parts.next());
        MppDate::new(y.unwrap(), m.unwrap() as u8, d.unwrap() as u8)
    }

    fn days(recurrence: Recurrence, from: &str, to: &str) -> Vec<String> {
        recurrence
            .days(date(from), date(to), 1000)
            .iter()
            .map(|d| d.to_string())
            .collect()
    }

    /// An exception record with a repeat type at 72 and settings from 76.
    fn record(kind: u8, settings: [u8; 4]) -> Vec<u8> {
        let mut data = vec![0u8; 92];
        data[72] = kind;
        data[76..80].copy_from_slice(&settings);
        data
    }

    fn exception(from: &str, to: &str, name: &str) -> CalendarException {
        CalendarException {
            from_date: Some(date(from)),
            to_date: Some(date(to)),
            working: false,
            ranges: Vec::new(),
            name: Some(name.to_string()),
        }
    }

    #[test]
    fn repeat_settings_are_read_for_every_type() {
        let read = |kind, settings| Recurrence::read(&record(kind, settings), 0);
        assert_eq!(
            read(2, [11, 25, 0, 0]),
            Some(Recurrence::YearlyDay { month: 12, day: 25 })
        );
        assert_eq!(
            read(3, [2, 0, 5, 0]),
            Some(Recurrence::YearlyWeekday {
                month: 3,
                nth: 1,
                weekday: 2
            })
        );
        assert_eq!(
            read(4, [15, 0, 2, 0]),
            Some(Recurrence::MonthlyDay { day: 15, every: 2 })
        );
        assert_eq!(
            read(5, [4, 8, 6, 0]),
            Some(Recurrence::MonthlyWeekday {
                nth: 5,
                weekday: 5,
                every: 6
            })
        );
        assert_eq!(
            read(6, [0b10_0000, 0, 2, 0]),
            Some(Recurrence::Weekly {
                days: 0b10_0000,
                every: 2
            })
        );
        assert_eq!(read(7, [3, 0, 0, 0]), Some(Recurrence::Daily { every: 3 }));
    }

    #[test]
    fn unbroken_and_unknown_types_are_ranges() {
        for (kind, settings) in [
            (0, [0; 4]),
            (1, [0; 4]),
            (7, [1, 0, 0, 0]),
            (8, [1, 1, 1, 1]),
            (255, [255; 4]),
            // No such month or weekday.
            (2, [12, 1, 0, 0]),
            (5, [0, 2, 1, 0]),
            (3, [0, 0, 10, 0]),
        ] {
            assert_eq!(Recurrence::read(&record(kind, settings), 0), None);
        }
        // A record cut short.
        assert_eq!(Recurrence::read(&[6; 40], 0), None);
    }

    #[test]
    fn every_second_friday() {
        let fridays = Recurrence::Weekly {
            days: 1 << 5,
            every: 2,
        };
        // 1 Jan 2025 is a Wednesday.
        assert_eq!(
            days(fridays, "2025-1-1", "2025-2-14"),
            ["2025-01-03", "2025-01-17", "2025-01-31", "2025-02-14"]
        );
    }

    #[test]
    fn weekly_days_before_the_start_are_left_out() {
        let monday_and_friday = Recurrence::Weekly {
            days: 1 << 1 | 1 << 5,
            every: 1,
        };
        assert_eq!(
            days(monday_and_friday, "2025-1-1", "2025-1-10"),
            ["2025-01-03", "2025-01-06", "2025-01-10"]
        );
        let never = Recurrence::Weekly { days: 0, every: 1 };
        assert!(days(never, "2025-1-1", "2025-12-31").is_empty());
    }

    #[test]
    fn monthly_day_uses_the_last_day_of_a_short_month() {
        let last = Recurrence::MonthlyDay { day: 31, every: 1 };
        assert_eq!(
            days(last, "2024-1-15", "2024-4-30"),
            ["2024-01-31", "2024-02-29", "2024-03-31", "2024-04-30"]
        );
        // Starts next month when the day has already passed.
        let fifth = Recurrence::MonthlyDay { day: 5, every: 12 };
        assert_eq!(
            days(fifth, "2024-12-6", "2026-1-5"),
            ["2025-01-05", "2026-01-05"]
        );
    }

    #[test]
    fn monthly_and_yearly_weekdays() {
        let last_friday = Recurrence::MonthlyWeekday {
            nth: 5,
            weekday: 5,
            every: 1,
        };
        assert_eq!(
            days(last_friday, "2025-1-1", "2025-3-31"),
            ["2025-01-31", "2025-02-28", "2025-03-28"]
        );
        let first_monday_of_may = Recurrence::YearlyWeekday {
            month: 5,
            nth: 1,
            weekday: 1,
        };
        assert_eq!(
            days(first_monday_of_may, "2023-6-1", "2025-12-31"),
            ["2024-05-06", "2025-05-05"]
        );
        let christmas = Recurrence::YearlyDay { month: 12, day: 25 };
        assert_eq!(
            days(christmas, "2023-12-26", "2025-12-25"),
            ["2024-12-25", "2025-12-25"]
        );
    }

    #[test]
    fn a_repeat_ending_before_it_starts_has_no_days() {
        for recurrence in [
            Recurrence::Daily { every: 2 },
            Recurrence::Weekly {
                days: 0x7F,
                every: 0,
            },
            Recurrence::MonthlyDay { day: 0, every: 0 },
            Recurrence::YearlyDay { month: 1, day: 200 },
        ] {
            assert!(days(recurrence, "2025-6-2", "2025-6-1").is_empty());
        }
    }

    #[test]
    fn the_stronger_exception_wins_a_shared_day() {
        let weekly = Recurrence::Weekly {
            days: 1 << 5,
            every: 1,
        };
        let monthly = Recurrence::MonthlyDay { day: 10, every: 1 };
        let mut budget = 100;
        let result = expand(
            vec![
                (exception("2025-1-1", "2025-2-28", "monthly"), Some(monthly)),
                (exception("2025-1-1", "2025-1-24", "weekly"), Some(weekly)),
                (exception("2025-1-15", "2025-1-20", "range"), None),
            ],
            &mut budget,
            &TextBudget::for_file(0),
        )
        .unwrap();
        let found: Vec<_> = result
            .iter()
            .map(|e| format!("{} {}", e.name.as_deref().unwrap(), e.from_date.unwrap()))
            .collect();
        // 10 January is a Friday, and the range covers the 17th.
        assert_eq!(
            found,
            [
                "range 2025-01-15",
                "weekly 2025-01-03",
                "monthly 2025-01-10",
                "weekly 2025-01-24",
                "monthly 2025-02-10",
            ]
        );
        assert_eq!(budget, 94);
    }

    #[test]
    fn too_many_days_is_an_error() {
        let daily = Recurrence::Daily { every: 2 };
        let repeat = || vec![(exception("2000-1-1", "2000-1-9", "d"), Some(daily))];
        let text = TextBudget::for_file(0);
        assert_eq!(expand(repeat(), &mut 5, &text).unwrap().len(), 5);
        assert_eq!(
            expand(repeat(), &mut 4, &text).unwrap_err().kind(),
            "corrupt"
        );
    }

    /// One long name on many days would otherwise take far more memory than
    /// the file.
    #[test]
    fn names_on_repeating_days_are_limited() {
        let daily = || {
            let long = exception("2020-01-01", "2029-12-31", &"n".repeat(100_000));
            vec![(long, Some(Recurrence::Daily { every: 2 }))]
        };
        let error = expand(daily(), &mut 1_000_000, &TextBudget::for_file(100_000)).unwrap_err();
        assert_eq!(error.kind(), "output_too_large");
        // A name of 30 letters is no trouble.
        let short = exception("2020-01-01", "2029-12-31", &"n".repeat(30));
        let short = vec![(short, Some(Recurrence::Daily { every: 2 }))];
        let days = expand(short, &mut 1_000_000, &TextBudget::for_file(0)).unwrap();
        assert_eq!(days.len(), 1827);
        // Plain exceptions count as well.
        let plain = vec![(
            exception("2020-01-01", "2020-01-02", &"n".repeat(2_000_000)),
            None,
        )];
        let error = expand(plain, &mut 1, &TextBudget::for_file(0)).unwrap_err();
        assert_eq!(error.kind(), "output_too_large");
    }

    /// Calendars that share one record each get its exceptions.
    #[test]
    fn exceptions_shared_by_many_calendars_are_limited() {
        let once = Recurrence::Daily { every: 7 };
        for recurrence in [None, Some(once)] {
            let calendar = || vec![(exception("2020-01-01", "2020-01-02", ""), recurrence); 1_000];
            // 100 KB in the file, for one calendar.
            let text = TextBudget::for_file(100_000);
            let mut days = MAX_RECURRING_DAYS;
            let read = (0..1_000)
                .map(|_| expand(calendar(), &mut days, &text))
                .take_while(Result::is_ok)
                .count();
            assert_eq!(read, 10);
            let error = expand(calendar(), &mut days, &text).unwrap_err();
            assert_eq!(error.kind(), "output_too_large");
        }
    }
}
