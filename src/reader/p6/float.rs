//! Ported from MPXJ 16.12.2: src/main/java/org/mpxj/cpm/
//! PrimaveraSlackCalculator.java and PrimaveraDateCalculator.java, with the
//! parts of ProjectCalendar.java (`getWork`, `getDate`) they use, the
//! options and calendars XmlProjectReader.java and XmlReaderHelper.java give
//! them, and the critical test in Task.java (`calculateCritical`, applied
//! in `reader::p6::build`). Copyright (c) Packwood Software, Jon Iles.
//! Licensed under the GNU Lesser General Public License, version 2.1 or
//! later.
//!
//! Total and free float for PMXML activities. P6 usually leaves
//! `TotalFloat` and `FreeFloat` out of a PMXML file, so they are measured
//! from the dates P6's scheduler did write:
//!
//! - Start float is `RemainingEarlyStartDate` to `RemainingLateStartDate`,
//!   finish float `RemainingEarlyFinishDate` to `RemainingLateFinishDate`,
//!   in working hours on the activity's calendar.
//! - Total float is the start float, the finish float or the smaller one,
//!   by the project's `ComputeTotalFloatType`. By default it is the
//!   smaller, or the finish float once the activity has started.
//! - Free float is the smallest gap to a successor's early date, less lag
//!   (on the project's relationship lag calendar) and never negative. With
//!   no successor it is the gap to the project's `ScheduledFinishDate`.
//! - A completed activity has no float: both are 0.
//!
//! Nothing is scheduled here. Where this differs from MPXJ:
//!
//! - A `TotalFloat` or `FreeFloat` in the file is used as it is. MPXJ does
//!   not read them.
//! - Projects that define critical by longest path use P6's own flag (see
//!   `reader::p6::build`). MPXJ marks nothing critical in them.
//! - A float whose dates or calendar are missing is left out. MPXJ does so
//!   for a missing late date, but gives 0 for a free float it has no dates
//!   for, and for any float with no calendar at all. The same goes for a
//!   calendar whose week has working periods but no time in any of them.
//! - Lag is always taken off working time. MPXJ counts it back from
//!   midnight when the successor's date is exactly 00:00 and work on the day
//!   before ends earlier. On a day of 08:00-17:00, a finish-to-start lag
//!   of 2.5 hours then stays inside the night, so the free float in MPXJ is
//!   2.5 hours more than here.

use std::collections::HashMap;

use super::build::{working_seconds, CalendarHours};
use super::*;
use crate::id_map::id_map;

/// The project's "compute total float as" option.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TotalFloatType {
    #[default]
    Smallest,
    Start,
    Finish,
}

impl TotalFloatType {
    /// Ported from `TotalSlackCalculationTypeHelper.getInstanceFromXml`.
    pub(crate) fn from_xml(value: Option<&str>) -> Self {
        match value {
            Some("Start Float = Late Start - Early Start") => TotalFloatType::Start,
            Some("Finish Float = Late Finish - Early Finish") => TotalFloatType::Finish,
            _ => TotalFloatType::Smallest,
        }
    }
}

/// The calendar relationship lag is measured on.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LagCalendar {
    #[default]
    Predecessor,
    Successor,
    ProjectDefault,
    TwentyFourHour,
}

impl LagCalendar {
    /// Ported from `RelationshipLagCalendarHelper.getInstanceFromXml`.
    pub(crate) fn from_xml(value: Option<&str>) -> Self {
        match value {
            Some("Successor Activity Calendar") => LagCalendar::Successor,
            Some("Project Default Calendar") => LagCalendar::ProjectDefault,
            Some("24 Hour Calendar") => LagCalendar::TwentyFourHour,
            _ => LagCalendar::Predecessor,
        }
    }
}

/// A day with more working periods than this has them merged first, so that
/// a calendar cannot make every measurement slow.
pub(super) const MAX_SEPARATE_RANGES: usize = 48;

const DAY_SECONDS: u32 = 24 * 3600;

/// Fill in the float of each activity that has none stored.
pub(crate) fn calculate_missing_float(data: &mut P6Data) {
    let calendars = Calendars::new(data);
    let results = {
        let calculator = Calculator::new(data, &calendars);
        (0..data.activities.len())
            .map(|i| calculator.calculate(i))
            .collect::<Vec<_>>()
    };
    for (activity, result) in data.activities.iter_mut().zip(results) {
        if activity.total_float_hr_cnt.is_none() {
            activity.calculated_float = Some(result.total);
        }
        if activity.free_float_hr_cnt.is_none() {
            activity.free_float_hr_cnt = result.free;
        }
    }
}

/// Start, finish and total float in hours, as calculated.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(crate) struct CalculatedFloat {
    pub start: Option<f64>,
    pub finish: Option<f64>,
    pub total: Option<f64>,
}

struct ActivityFloat {
    total: CalculatedFloat,
    free: Option<f64>,
}

/// The file's calendars with MPXJ's fallbacks applied, by ID.
struct Calendars {
    by_id: IdMap<P6Calendar<'static>>,
    /// The calendar flagged as the default.
    flagged: Option<i32>,
    twenty_four_hour: P6Calendar<'static>,
}

impl Calendars {
    fn new(data: &P6Data) -> Self {
        let mut by_id = id_map(data.calendars.len());
        for calendar in &data.calendars {
            by_id
                .entry(calendar.clndr_id)
                .or_insert_with(|| with_working_time(calendar));
        }
        Calendars {
            by_id,
            flagged: data
                .calendars
                .iter()
                .find(|c| c.is_default)
                .map(|c| c.clndr_id),
            twenty_four_hour: P6Calendar {
                days: std::array::from_fn(|_| P6CalendarDay {
                    present: true,
                    ranges: vec![(0, DAY_SECONDS)],
                }),
                ..P6Calendar::default()
            },
        }
    }
}

/// Copy a calendar's working time. One whose week has none at all works
/// Monday to Friday 08:00-16:00, ported from
/// `ProjectCalendarHelper.ensureWorkingTime`.
fn with_working_time(calendar: &P6Calendar) -> P6Calendar<'static> {
    let works = calendar.days.iter().any(|d| !d.ranges.is_empty());
    P6Calendar {
        clndr_id: calendar.clndr_id,
        days: std::array::from_fn(|i| P6CalendarDay {
            present: true,
            ranges: if works {
                bounded_ranges(&calendar.days[i].ranges)
            } else if (1..=5).contains(&i) {
                vec![(8 * 3600, 16 * 3600)]
            } else {
                Vec::new()
            },
        }),
        exceptions: calendar
            .exceptions
            .iter()
            .map(|e| P6CalendarException {
                date: e.date,
                ranges: bounded_ranges(&e.ranges),
            })
            .collect(),
        ..P6Calendar::default()
    }
}

pub(super) fn bounded_ranges(ranges: &[(u32, u32)]) -> Vec<(u32, u32)> {
    if ranges.len() <= MAX_SEPARATE_RANGES {
        return ranges.to_vec();
    }
    let mut sorted: Vec<_> = ranges.iter().copied().filter(|&(s, e)| s < e).collect();
    sorted.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for (start, end) in sorted {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

struct Calculator<'a> {
    data: &'a P6Data<'a>,
    calendars: IdMap<CalendarHours<'a>>,
    flagged: Option<i32>,
    twenty_four_hour: CalendarHours<'a>,
    projects: HashMap<Option<i32>, &'a P6Project<'a>>,
    /// By activity index, its successors (relation, successor index) in file
    /// order, for relations inside one project.
    successors: Vec<Vec<(&'a P6Relation<'a>, usize)>>,
}

impl<'a> Calculator<'a> {
    fn new(data: &'a P6Data<'a>, calendars: &'a Calendars) -> Self {
        let index: IdMap<usize> = data
            .activities
            .iter()
            .enumerate()
            .map(|(i, a)| (a.task_id, i))
            .collect();
        let mut successors = vec![Vec::new(); data.activities.len()];
        for relation in &data.relations {
            let (Some(&pred), Some(&succ)) = (
                index.get(&relation.pred_task_id),
                index.get(&relation.task_id),
            ) else {
                continue;
            };
            if data.activities[pred].proj_id == data.activities[succ].proj_id {
                successors[pred].push((relation, succ));
            }
        }
        Calculator {
            data,
            calendars: calendars
                .by_id
                .iter()
                .map(|(&id, c)| (id, CalendarHours::new(c)))
                .collect(),
            flagged: calendars.flagged,
            twenty_four_hour: CalendarHours::new(&calendars.twenty_four_hour),
            projects: data.projects.iter().map(|p| (p.proj_id, p)).collect(),
            successors,
        }
    }

    /// The default calendar: the one flagged as default, else the
    /// project's, in the order `XmlProjectReader` applies them.
    fn default_calendar(&self, project: Option<&P6Project>) -> Option<&CalendarHours<'a>> {
        self.flagged
            .or(project.and_then(|p| p.clndr_id))
            .and_then(|id| self.calendars.get(&id))
    }

    /// Ported from `Task.getEffectiveCalendar`.
    fn calendar(
        &self,
        activity: &P6Activity,
        project: Option<&P6Project>,
    ) -> Option<&CalendarHours<'a>> {
        activity
            .clndr_id
            .and_then(|id| self.calendars.get(&id))
            .or_else(|| self.default_calendar(project))
            // Every activity would have a float of 0, and be critical.
            .filter(|c| c.week_has_work())
    }

    fn calculate(&self, index: usize) -> ActivityFloat {
        let activity = &self.data.activities[index];
        if activity.act_end_date.is_some() {
            return ActivityFloat {
                total: CalculatedFloat {
                    start: Some(0.0),
                    finish: Some(0.0),
                    total: Some(0.0),
                },
                free: Some(0.0),
            };
        }
        let project = self.projects.get(&activity.proj_id).copied();
        let calendar = self.calendar(activity, project);
        ActivityFloat {
            total: total_float(activity, project, calendar),
            free: self.free_float(index, project, calendar),
        }
    }

    /// Ported from `PrimaveraSlackCalculator.calculateFreeSlack(Task)`.
    fn free_float(
        &self,
        index: usize,
        project: Option<&P6Project>,
        calendar: Option<&CalendarHours<'a>>,
    ) -> Option<f64> {
        let activity = &self.data.activities[index];
        let constraint = activity.cstr_type;
        if activity.expect_end_date.is_some()
            || is_level_of_effort(activity)
            || constraint == ConstraintType::MustFinishOn
        {
            return Some(0.0);
        }

        // One value per successor, however many relations lead to it.
        let mut by_successor: HashMap<usize, f64> = HashMap::new();
        for &(relation, succ) in &self.successors[index] {
            let successor = &self.data.activities[succ];
            if is_level_of_effort(successor) {
                continue;
            }
            let gap = self.relation_gap(relation, activity, successor, project)?;
            by_successor
                .entry(succ)
                .and_modify(|known| *known = merge_gaps(*known, gap))
                .or_insert(gap);
        }
        let gap = match by_successor.into_values().min_by(f64::total_cmp) {
            Some(gap) => gap,
            None if constraint == ConstraintType::MustStartOn => 0.0,
            None => working_hours(calendar?, activity.early_end_date?, project?.scd_end_date?),
        };
        // To the nearest minute, as MPXJ rounds it.
        Some(((gap.max(0.0) * 60.0) + 0.5).floor() / 60.0)
    }

    /// Working hours between the two dates a relation links, less its lag.
    /// Ported from `PrimaveraSlackCalculator.calculateFreeSlack(Relation)`.
    fn relation_gap(
        &self,
        relation: &P6Relation,
        predecessor: &P6Activity,
        successor: &P6Activity,
        project: Option<&P6Project>,
    ) -> Option<f64> {
        let mut lag = relation.lag_hr_cnt.unwrap_or(0.0);
        let relation_type = relation.relation_type;
        let (from, to) = match relation_type {
            RelationType::FinishStart => (predecessor.early_end_date, successor.early_start_date),
            RelationType::StartStart => (predecessor.early_start_date, successor.early_start_date),
            RelationType::FinishFinish => (predecessor.early_end_date, successor.early_end_date),
            RelationType::StartFinish => (predecessor.early_start_date, successor.early_end_date),
        };
        if relation_type == RelationType::StartStart && lag != 0.0 {
            // Work already done has used up that much of the lag.
            if let Some(done) = predecessor.actual_drtn_hr_cnt {
                lag = if done >= lag { 0.0 } else { lag - done };
            }
        }
        let (from, mut to) = (from?, to?);
        if lag != 0.0 {
            let calendar = match project.map(|p| p.lag_calendar).unwrap_or_default() {
                LagCalendar::Predecessor => self.calendar(predecessor, project)?,
                LagCalendar::Successor => self.calendar(successor, project)?,
                LagCalendar::ProjectDefault => self.default_calendar(project)?,
                LagCalendar::TwentyFourHour => &self.twenty_four_hour,
            };
            to = move_by_working_hours(calendar, to, -lag)?;
        }
        Some(working_hours(
            self.calendar(predecessor, project)?,
            from,
            to,
        ))
    }
}

/// Ported from `PrimaveraSlackCalculator.calculateStartSlack`,
/// `calculateFinishSlack` and `calculateTotalSlack`, for an activity that
/// is not complete.
fn total_float(
    activity: &P6Activity,
    project: Option<&P6Project>,
    calendar: Option<&CalendarHours>,
) -> CalculatedFloat {
    let between = |early: Option<MppDateTime>, late: Option<MppDateTime>| {
        Some(working_hours(calendar?, early?, late?))
    };
    let start = between(activity.early_start_date, activity.late_start_date);
    let finish = between(activity.early_end_date, activity.late_end_date);
    let total = match project.map(|p| p.total_float_type).unwrap_or_default() {
        TotalFloatType::Start => start,
        TotalFloatType::Finish => finish,
        TotalFloatType::Smallest if activity.act_start_date.is_some() => finish,
        // MPXJ gives an activity with no duration no total float.
        TotalFloatType::Smallest => activity
            .at_completion_drtn_hr_cnt
            .and(start.zip(finish))
            .map(|(start, finish)| start.min(finish)),
    };
    CalculatedFloat {
        start,
        finish,
        total,
    }
}

fn is_level_of_effort(activity: &P6Activity) -> bool {
    activity.activity_type == Some(ActivityType::LevelOfEffort)
}

/// Ported from `PrimaveraSlackCalculator.mergeFreeSlack`.
fn merge_gaps(a: f64, b: f64) -> f64 {
    if a >= 0.0 && b >= 0.0 {
        a.min(b)
    } else {
        a.max(b)
    }
}

/// Working hours from one time to another, negative when `to` is earlier.
/// Ported from `ProjectCalendar.getWork`.
fn working_hours(calendar: &CalendarHours, from: MppDateTime, to: MppDateTime) -> f64 {
    let seconds = if from <= to {
        working_seconds(calendar, from, to)
    } else {
        -working_seconds(calendar, to, from)
    };
    seconds as f64 / 3600.0
}

/// The time `hours` of work after `from` (before it, if negative), to the
/// nearest minute. `None` if there is no such time in the years a P6 date
/// may have. Ported from `PrimaveraDateCalculator.getDate` and
/// `ProjectCalendar.getDate`, but the day is found by bisection rather than
/// by walking, so a long lag costs no more than a short one.
fn move_by_working_hours(
    calendar: &CalendarHours,
    from: MppDateTime,
    hours: f64,
) -> Option<MppDateTime> {
    if !hours.is_finite() {
        return None;
    }
    let back = hours < 0.0;
    let minutes = (hours.abs() * 60.0 * 100.0).round() / 100.0;
    let wanted = (minutes * 60_000.0).round() as i64;
    if wanted == 0 {
        return Some(from);
    }

    // Milliseconds of work between `from` and the far side of the day that
    // is `days` away.
    let sign = if back { -1 } else { 1 };
    let work = |days: i64| {
        let day = from.date.plus_days(sign * days);
        let seconds = if back {
            working_seconds(calendar, at(day, 0), from)
        } else {
            working_seconds(calendar, from, at(day, DAY_SECONDS))
        };
        seconds.saturating_mul(1000)
    };

    // The first day by which enough work is done: double, then bisect.
    let mut enough = 0i64;
    while work(enough) < wanted {
        enough = enough * 2 + 1;
        if !date_in_range(from.date.plus_days(sign * enough)) {
            return None;
        }
    }
    let mut short = enough / 2;
    while short < enough {
        let middle = short + (enough - short) / 2;
        if work(middle) < wanted {
            short = middle + 1;
        } else {
            enough = middle;
        }
    }

    let day = from.date.plus_days(sign * enough);
    let mut left = wanted - if enough == 0 { 0 } else { work(enough - 1) };
    let (low, high) = match (enough, back) {
        (0, true) => (0, from.seconds_since_midnight),
        (0, false) => (from.seconds_since_midnight, DAY_SECONDS),
        _ => (0, DAY_SECONDS),
    };
    let ranges = calendar.day(day).0;
    let mut place = |&(start, end): &(u32, u32)| {
        let (start, end) = (start.max(low), end.min(high));
        let length = i64::from(end.saturating_sub(start)) * 1000;
        if length == 0 || left > length {
            left -= length;
            return None;
        }
        Some(if back {
            i64::from(end) * 1000 - left
        } else {
            i64::from(start) * 1000 + left
        })
    };
    let milliseconds = if back {
        ranges.iter().rev().find_map(&mut place)
    } else {
        ranges.iter().find_map(&mut place)
    }?;

    let seconds = milliseconds / 1000;
    let (minute, second) = (seconds / 60, seconds % 60);
    let up = if back { second > 30 } else { second >= 30 };
    Some(MppDateTime::plus_days_and_seconds(
        day,
        0,
        (minute + i64::from(up)) * 60,
    ))
}

fn at(date: MppDate, seconds_since_midnight: u32) -> MppDateTime {
    MppDateTime {
        date,
        seconds_since_midnight,
    }
}
