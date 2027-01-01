//! Ported from MPXJ: src/main/java/org/mpxj/mpp/MPP14Reader.java,
//! ProjectPropertiesReader.java, FieldMap14.java, ConstraintFactory.java,
//! AbstractCalendarFactory.java and AbstractCalendarAndExceptionFactory.java.
//! Copyright (c) Packwood Software, Jon Iles.
//! Licensed under the GNU Lesser General Public License, version 2.1 or later.
//!
//! Reads the directory layout MPXJ's `MPP14Reader` expects:
//!
//! ```text
//! /Props14                       high level document properties
//! /   114/Props                  project properties
//! /   114/TBkndCal/...           calendars
//! /   114/TBkndTask/...          tasks
//! /   114/TBkndCons/...          task relations ("constraints")
//! /   114/TBkndRsc/...           resources
//! /   114/TBkndAssn/...          assignments
//! ```
//!
//! Field offsets below are transcribed from `FieldMap14`'s
//! `getDefaultTaskData`/`getDefaultResourceData`/`getDefaultAssignmentData`
//! static tables and from the `MppBitFlag` tables in `MPP14Reader`, cited
//! inline. Only fields in zaf-mpp's documented scope are read: enterprise
//! custom fields, hyperlinks, recurring tasks and subprojects are
//! intentionally not ported (out of scope, see README). Task custom fields
//! are read by `reader::custom_fields`.

use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use super::custom_fields::TaskCustomFields;
use super::field_map::{
    FieldMap, ASSIGNMENT_FIELD_MAP, ASSIGNMENT_FIELD_MAP2, RESOURCE_FIELD_MAP, RESOURCE_FIELD_MAP2,
    TASK_FIELD_MAP, TASK_FIELD_MAP2,
};
use crate::container::fixed_data::FixedData;
use crate::container::fixed_meta::FixedMeta;
use crate::container::props::Props;
use crate::container::var2_data::Var2Data;
use crate::container::var_meta::VarMeta;
use crate::container::SliceContainer;
use crate::error::{MppError, MppResult};
use crate::model::{
    Assignment, Baseline, BaselineSource, Calendar, CalendarException, ConstraintType, DayHours,
    Project, ProjectProperties, Relation, RelationType, Resource, ResourceType, Task, TaskMode,
    TimeRange, Unread,
};
use crate::reader::depth::{charge_wbs_text, TextBudget, MAX_OUTLINE_DEPTH};
use crate::reader::recurrence::{expand, Recurrence, MAX_RECURRING_DAYS};
use crate::util::{
    get_date, get_double, get_duration_millis, get_duration_time_units, get_guid, get_int,
    get_short, get_time_seconds, get_timestamp, get_unicode_string, latin1_text, DurationScale,
    MppDuration, TimeUnit,
};

const PROJECT_DIR: &str = "/   114";

// PropsKey values, from src/main/java/org/mpxj/mpp/PropsKey.java.
mod props_key {
    pub const PASSWORD_FLAG: i32 = 893386752;
    pub const PROTECTION_PASSWORD_HASH: i32 = 893386756;
    pub const GUID: i32 = 37748777;
    pub const PROJECT_START_DATE: i32 = 37748738;
    pub const PROJECT_FINISH_DATE: i32 = 37748739;
    pub const START_TIME: i32 = 37748764;
    pub const END_TIME: i32 = 37748769;
    pub const STATUS_DATE: i32 = 37748805;
    pub const MINUTES_PER_DAY: i32 = 37748765;
    pub const MINUTES_PER_WEEK: i32 = 37748766;
    pub const CURRENCY_DIGITS: i32 = 37748754;
    pub const CURRENCY_SYMBOL: i32 = 37748752;
    pub const CURRENCY_CODE: i32 = 37753787;
    pub const WEEK_START_DAY: i32 = 37748773;
    pub const DAYS_PER_MONTH: i32 = 37753743;
    pub const HONOR_CONSTRAINTS: i32 = 37748794;
    pub const DEFAULT_CALENDAR_HOURS: i32 = 37753736;
    pub const DEFAULT_CALENDAR_NAME: i32 = 37748750;
    pub const TITLE: i32 = 37748744;
    pub const CRITICAL_SLACK_LIMIT: i32 = 37748756;
}

pub fn read(
    container: &mut SliceContainer<'_>,
    application_version: Option<u32>,
) -> MppResult<Project> {
    let root_props_bytes = container.stream("/Props14")?;
    let root_props = Props::from_vec(root_props_bytes.into_owned());

    let password_flag = root_props.byte(props_key::PASSWORD_FLAG);
    let password_required_to_read = password_flag & 0x1 != 0;
    let encryption_xml_present = root_props
        .byte_array(props_key::PROTECTION_PASSWORD_HASH)
        .is_some();
    if password_required_to_read && encryption_xml_present {
        return Err(MppError::PasswordProtected);
    }

    let project_props_bytes = container.stream(&format!("{PROJECT_DIR}/Props"))?;
    let project_props = Props::from_vec(project_props_bytes.into_owned());

    let text = Rc::new(TextBudget::for_file(container.len()));
    let mut counts = UnreadCounts::default();
    let mut properties = read_properties(&project_props, application_version);

    let mut resource_calendar_map: BTreeMap<i32, i32> = BTreeMap::new();
    let app_version = application_version.unwrap_or(14);
    let calendars = read_calendars(
        container,
        &project_props,
        app_version,
        &mut resource_calendar_map,
        &mut counts,
        &text,
    )?;

    let scale = DurationScale::new(
        properties.minutes_per_day,
        properties.minutes_per_week,
        properties.days_per_month,
    );
    let mut tasks = read_tasks(
        container,
        &project_props,
        app_version,
        &scale,
        properties.critical_slack_limit_days,
        &mut counts,
        text,
    )?;
    read_relations(container, &mut tasks, app_version, &scale)?;
    link_hierarchy(&mut tasks);
    generate_auto_wbs(&mut tasks)?;

    let resources = read_resources(
        container,
        &project_props,
        app_version,
        &resource_calendar_map,
    )?;
    let assignments = read_assignments(container, &project_props, &tasks, &resources)?;

    // A task with no baseline can still have a baseline duration of 0.
    let has_baseline = |t: &Task| t.baseline.start.is_some() || t.baseline.finish.is_some();
    if tasks.iter().any(has_baseline) {
        properties.baseline_source = Some(BaselineSource::Baseline);
    }

    Ok(Project {
        properties,
        calendars,
        tasks,
        resources,
        assignments,
        other_projects: Vec::new(),
        external_links: Vec::new(),
        unread: counts.list(),
    })
}

/// What was seen in the file and not read. See [`Project::unread`].
#[derive(Default)]
struct UnreadCounts {
    subprojects: usize,
    external_tasks: usize,
    work_weeks: usize,
}

impl UnreadCounts {
    fn list(&self) -> Vec<Unread> {
        [
            ("subprojects", self.subprojects),
            ("external tasks", self.external_tasks),
            ("work weeks", self.work_weeks),
        ]
        .into_iter()
        .filter(|&(_, count)| count > 0)
        .map(|(what, count)| Unread {
            what: what.to_string(),
            count,
        })
        .collect()
    }
}

/// Ported from `ProjectPropertiesReader.process`, restricted to fields
/// actually stored in the MPP14 `Props` block.
fn read_properties(props: &Props, application_version: Option<u32>) -> ProjectProperties {
    ProjectProperties {
        guid: props
            .byte_array(props_key::GUID)
            .and_then(|v| get_guid(v, 0)),
        start_date: props.timestamp(props_key::PROJECT_START_DATE),
        finish_date: props.timestamp(props_key::PROJECT_FINISH_DATE),
        status_date: props.timestamp(props_key::STATUS_DATE),
        default_start_time_seconds: props
            .byte_array(props_key::START_TIME)
            .map(|v| get_time_seconds(v, 0)),
        default_end_time_seconds: props
            .byte_array(props_key::END_TIME)
            .map(|v| get_time_seconds(v, 0)),
        minutes_per_day: props.int(props_key::MINUTES_PER_DAY),
        minutes_per_week: props.int(props_key::MINUTES_PER_WEEK),
        days_per_month: props.short(props_key::DAYS_PER_MONTH),
        currency_symbol: props.unicode_string(props_key::CURRENCY_SYMBOL),
        currency_code: props.unicode_string(props_key::CURRENCY_CODE),
        currency_digits: props.short(props_key::CURRENCY_DIGITS),
        week_start_day: props.short(props_key::WEEK_START_DAY),
        default_calendar_name: props.unicode_string(props_key::DEFAULT_CALENDAR_NAME),
        honor_constraints: !props.boolean(props_key::HONOR_CONSTRAINTS),
        title: props.unicode_string(props_key::TITLE),
        critical_slack_limit_days: props.int(props_key::CRITICAL_SLACK_LIMIT),
        application_version,
        must_finish_by: None,
        baseline_source: None,
        progress_mode: None,
        lag_calendar: None,
        start_to_start_lag_from: None,
    }
}

// ---------------------------------------------------------------------
// Calendars. Ported from AbstractCalendarFactory / AbstractCalendarAndExceptionFactory
// / MPP14CalendarFactory.
// ---------------------------------------------------------------------

/// Where a calendar record keeps its three IDs.
struct CalendarOffsets {
    calendar: usize,
    base: usize,
    resource: usize,
}

/// Ported from `MPP14CalendarFactory`: Project 2013 and later write the
/// base calendar, then the resource, then the calendar itself. Project 2010
/// writes the calendar first. The mpp-reader crate (src/formats/mpp/
/// calendar.rs, version 0.2.0) has the same two orders.
fn calendar_offsets(application_version: u32) -> CalendarOffsets {
    if application_version > 14 {
        CalendarOffsets {
            calendar: 8,
            base: 0,
            resource: 4,
        }
    } else {
        CalendarOffsets {
            calendar: 0,
            base: 4,
            resource: 8,
        }
    }
}

fn read_calendars(
    container: &mut SliceContainer<'_>,
    project_props: &Props,
    application_version: u32,
    resource_calendar_map: &mut BTreeMap<i32, i32>,
    counts: &mut UnreadCounts,
    text: &TextBudget,
) -> MppResult<Vec<Calendar>> {
    let dir = format!("{PROJECT_DIR}/TBkndCal");
    if !container.storage_exists(&dir) {
        return Ok(Vec::new());
    }

    let var_meta_bytes = container.stream(&format!("{dir}/VarMeta"))?;
    let var_meta = VarMeta::parse(&var_meta_bytes)?;
    let var_data_bytes = container.stream(&format!("{dir}/Var2Data"))?;
    let var_data = Var2Data::parse(&var_meta, &var_data_bytes);

    let fixed_meta_bytes = container.stream(&format!("{dir}/FixedMeta"))?;
    let fixed_meta = FixedMeta::parse(&fixed_meta_bytes, 10)?;
    let fixed_data_bytes = container.stream(&format!("{dir}/FixedData"))?;
    let fixed_data = FixedData::parse_with_meta(&fixed_meta, &fixed_data_bytes, 12);

    const CALENDAR_NAME_TYPE: i32 = 1;
    const CALENDAR_DATA_TYPE: i32 = 8;

    let default_calendar_data = project_props.byte_array(props_key::DEFAULT_CALENDAR_HOURS);
    let default_calendar_days = default_calendar_data.map(parse_calendar_day_hours);

    let mut calendars: Vec<Calendar> = Vec::new();
    let mut seen: BTreeMap<i32, usize> = BTreeMap::new();
    let mut base_links: Vec<(usize, i32)> = Vec::new();

    let offsets = calendar_offsets(application_version);
    let mut recurring_days = MAX_RECURRING_DAYS;

    let items = fixed_data.item_count();
    for loop_idx in 0..items {
        let Some(record) = fixed_data.byte_array(loop_idx) else {
            continue;
        };
        if record.len() < 8 {
            continue;
        }

        let mut offset = 0usize;
        while offset + 12 <= record.len() {
            let calendar_id = get_int(record, offset + offsets.calendar);
            let base_calendar_id = get_int(record, offset + offsets.base);
            let resource_id = get_int(record, offset + offsets.resource);

            if calendar_id > 0 && !seen.contains_key(&calendar_id) {
                let calendar_data = var_data.byte_array(calendar_id, CALENDAR_DATA_TYPE);
                let name = var_data.unicode_string(calendar_id, CALENDAR_NAME_TYPE);

                let is_base = base_calendar_id <= 0 || base_calendar_id == calendar_id;
                let days = match (calendar_data, default_calendar_days.as_ref()) {
                    (Some(data), _) => parse_calendar_day_hours(data),
                    (None, _) if is_base => vec![None; 7],
                    (None, Some(default_days)) => default_days.clone(),
                    (None, None) => vec![None; 7],
                };
                let (exceptions, end) = calendar_data
                    .map(parse_calendar_exceptions)
                    .unwrap_or_default();
                let exceptions = expand(exceptions, &mut recurring_days, text)?;
                if let Some(end) = end {
                    counts.work_weeks += count_work_weeks(calendar_data.unwrap_or(&[]), end);
                }

                let index = calendars.len();
                calendars.push(Calendar {
                    unique_id: calendar_id,
                    name,
                    base_calendar_unique_id: if is_base {
                        None
                    } else {
                        Some(base_calendar_id)
                    },
                    days,
                    exceptions,
                });
                seen.insert(calendar_id, index);

                if !is_base {
                    base_links.push((index, base_calendar_id));
                }

                // A base calendar should not name a resource, but some do:
                // it counts only if the resource has no calendar yet.
                if resource_id > 0 {
                    if is_base {
                        resource_calendar_map
                            .entry(resource_id)
                            .or_insert(calendar_id);
                    } else {
                        resource_calendar_map.insert(resource_id, calendar_id);
                    }
                }
            }

            offset += 12;
        }
    }

    // Resolve derived calendars whose base calendar was defined later in
    // the file than the derived calendar itself.
    for (index, base_id) in base_links {
        if let Some(&base_index) = seen.get(&base_id) {
            if base_index != index {
                calendars[index].base_calendar_unique_id = Some(base_id);
            }
        }
    }

    Ok(calendars)
}

/// Working periods per day hours block and per exception record: both
/// layouts hold six start times followed by six durations (day hours at
/// offsets 8..20 and 20..44, exceptions at 20..32 and 32..56).
const MAX_PERIODS: usize = 6;

/// Ported from `AbstractCalendarFactory.processCalendarHours`. Returns
/// working hours for each of the 7 days (Sunday = index 0), where a "1"
/// default flag day is represented as `None` here (inherits from the base
/// calendar) rather than resolving the inheritance itself, which zaf-mpp
/// leaves to the caller.
fn parse_calendar_day_hours(data: &[u8]) -> Vec<Option<DayHours>> {
    (0..7)
        .map(|index| {
            let offset = 60 * index;
            if offset + 4 > data.len() {
                return None;
            }
            let default_flag = get_short(data, offset);
            if default_flag == 1 {
                return None;
            }

            let period_count = (get_short(data, offset + 2).max(0) as usize).min(MAX_PERIODS);
            let mut ranges = Vec::with_capacity(period_count);
            for period_index in 0..period_count {
                let start_offset = offset + 8 + period_index * 2;
                let duration_offset = offset + 20 + period_index * 4;
                if duration_offset + 4 > data.len() || start_offset + 2 > data.len() {
                    break;
                }
                let start = get_time_seconds(data, start_offset);
                let duration_ms = get_duration_millis(data, duration_offset);
                let end = range_end_seconds(start, duration_ms);
                ranges.push(TimeRange {
                    start_seconds: start,
                    end_seconds: end,
                });
            }

            Some(DayHours {
                working: !ranges.is_empty(),
                ranges,
            })
        })
        .collect()
}

/// Ported from `AbstractCalendarAndExceptionFactory.processCalendarExceptions`.
/// An exception that repeats comes with how it does; its dates are then the
/// first and last of the repeat (see `reader::recurrence`).
///
/// Also returns where the exceptions end, if they were all read.
fn parse_calendar_exceptions(data: &[u8]) -> (Vec<ReadException>, Option<usize>) {
    let mut exceptions = Vec::new();
    if data.len() <= 420 {
        return (exceptions, None);
    }

    let mut offset = 420usize;
    let exception_count = get_short(data, offset).max(0) as usize;
    offset += 4;

    for _ in 0..exception_count {
        if offset.checked_add(92).is_none_or(|end| end > data.len()) {
            return (exceptions, None);
        }

        let from_date = get_date(data, offset);
        let to_date = get_date(data, offset + 2);
        let period_count = (get_short(data, offset + 14).max(0) as usize).min(MAX_PERIODS);

        let mut ranges = Vec::with_capacity(period_count);
        for period_index in 0..period_count {
            let start_offset = offset + 20 + period_index * 2;
            let duration_offset = offset + 32 + period_index * 4;
            if duration_offset + 4 > data.len() || start_offset + 2 > data.len() {
                break;
            }
            let start = get_time_seconds(data, start_offset);
            let duration_ms = get_duration_millis(data, duration_offset);
            ranges.push(TimeRange {
                start_seconds: start,
                end_seconds: range_end_seconds(start, duration_ms),
            });
        }

        let mut exception = CalendarException {
            from_date,
            to_date,
            working: !ranges.is_empty(),
            ranges,
            name: None,
        };
        let recurrence = Recurrence::read(data, offset);

        // As in MPXJ commit b7ae1a2de: a negative name length makes no
        // sense, so keep this exception without a name and stop reading.
        // The rounding to a 4 byte boundary and the move to the next
        // exception use checked arithmetic so that no length can overflow;
        // a length that runs past the data ends the loop as before.
        let Ok(raw_name_len) = usize::try_from(get_int(data, offset + 88)) else {
            exceptions.push((exception, recurrence));
            return (exceptions, None);
        };
        let name_len = raw_name_len.checked_next_multiple_of(4);
        if raw_name_len != 0 {
            // Read the name within its stated length. The loop check above
            // guarantees `offset + 92 <= data.len()`.
            let start = offset + 92;
            let end = start.saturating_add(raw_name_len).min(data.len());
            exception.name = Some(get_unicode_string(&data[..end], start));
        }
        exceptions.push((exception, recurrence));

        match name_len.and_then(|len| offset.checked_add(92)?.checked_add(len)) {
            Some(next) => offset = next,
            None => return (exceptions, None),
        }
    }

    (exceptions, Some(offset))
}

/// An exception, and how it repeats if it does.
type ReadException = (CalendarException, Option<Recurrence>);

/// How many work weeks (weeks with hours of their own, set for a range of
/// dates) follow the exceptions at `offset`.
///
/// Ported from `AbstractCalendarAndExceptionFactory.processWorkWeeks`: a 4
/// byte header, then for each week 7 days of 60 bytes, two dates, 8 unknown
/// bytes, and a name with its length. The mpp-reader crate (src/formats/mpp/
/// calendar.rs, version 0.2.0) reads the header as the number of weeks, so
/// no more than that are counted.
fn count_work_weeks(data: &[u8], offset: usize) -> usize {
    const WEEK: usize = 7 * 60 + 2 + 2 + 8 + 4;
    let stated = usize::try_from(get_int(data, offset)).unwrap_or(0);
    let mut at = offset.saturating_add(4);
    let mut count = 0;
    while count < stated && at.saturating_add(WEEK) <= data.len() {
        count += 1;
        let name_length = usize::try_from(get_int(data, at + WEEK - 4)).unwrap_or(usize::MAX);
        let name_length = name_length.checked_next_multiple_of(4);
        at = at
            .saturating_add(WEEK)
            .saturating_add(name_length.unwrap_or(usize::MAX));
    }
    count
}

/// End of a working time range: `start` plus a duration in milliseconds.
/// Durations are read as signed values here (MPXJ reads them unsigned); a
/// duration with the sign bit set is treated as zero length.
fn range_end_seconds(start: u32, duration_ms: i64) -> u32 {
    let seconds = u32::try_from(duration_ms.max(0) / 1000).unwrap_or(u32::MAX);
    start.saturating_add(seconds)
}

#[cfg(test)]
mod calendar_exception_tests {
    use super::*;

    const EXCEPTION_SIZE: usize = 92;

    /// One 92 byte exception record: from and to dates, one working period
    /// of `duration` tenths of a minute from 08:00, and `name_len` at
    /// offset 88, followed by `name` as nul-terminated UTF-16LE padded to
    /// `padded` bytes.
    fn exception(day: u16, duration: i16, name_len: i32, name: &str, padded: usize) -> Vec<u8> {
        let mut record = vec![0u8; EXCEPTION_SIZE];
        record[0..2].copy_from_slice(&day.to_le_bytes());
        record[2..4].copy_from_slice(&day.to_le_bytes());
        record[14..16].copy_from_slice(&1i16.to_le_bytes());
        record[20..22].copy_from_slice(&4800i16.to_le_bytes());
        record[32..34].copy_from_slice(&duration.to_le_bytes());
        record[88..92].copy_from_slice(&name_len.to_le_bytes());
        let mut text = Vec::new();
        for unit in name.encode_utf16() {
            text.extend_from_slice(&unit.to_le_bytes());
        }
        text.resize(padded, 0);
        record.extend_from_slice(&text);
        record
    }

    /// Calendar data: 420 bytes of day hours, the exception count, then the
    /// given exception records.
    fn calendar(records: &[Vec<u8>]) -> Vec<u8> {
        let mut data = vec![0u8; 420];
        data.extend_from_slice(&(records.len() as i32).to_le_bytes());
        for record in records {
            data.extend_from_slice(record);
        }
        data
    }

    fn exceptions_of(data: &[u8]) -> Vec<CalendarException> {
        let (read, _) = parse_calendar_exceptions(data);
        assert!(read.iter().all(|(_, recurrence)| recurrence.is_none()));
        read.into_iter().map(|(exception, _)| exception).collect()
    }

    fn names(exceptions: &[CalendarException]) -> Vec<Option<&str>> {
        exceptions.iter().map(|e| e.name.as_deref()).collect()
    }

    #[test]
    fn calendar_exception_valid_names_are_read() {
        let data = calendar(&[
            exception(100, 600, 8, "Hol", 8),
            exception(101, 600, 0, "", 0),
            exception(102, 600, 4, "X", 4),
        ]);
        let exceptions = exceptions_of(&data);
        assert_eq!(names(&exceptions), [Some("Hol"), None, Some("X")]);
        assert_eq!(exceptions[2].from_date, get_date(&data, 424 + 92 + 8 + 92));
    }

    #[test]
    fn calendar_exception_negative_name_length_stops_reading() {
        let data = calendar(&[
            exception(100, 600, -4, "Hol", 8),
            exception(101, 600, 4, "X", 4),
        ]);
        let exceptions = exceptions_of(&data);
        assert_eq!(exceptions.len(), 1);
        assert_eq!(exceptions[0].name, None);
        assert_eq!(exceptions[0].from_date, get_date(&data, 424));
        assert_eq!(exceptions[0].ranges.len(), 1);
        assert!(exceptions[0].working);
    }

    #[test]
    fn calendar_exception_most_negative_name_length_stops_reading() {
        let data = calendar(&[
            exception(100, 600, i32::MIN, "", 0),
            exception(101, 600, 0, "", 0),
        ]);
        assert_eq!(names(&exceptions_of(&data)), [None]);
    }

    #[test]
    fn calendar_exception_name_length_near_i32_max_does_not_overflow() {
        for name_len in [i32::MAX, i32::MAX - 1, i32::MAX - 3] {
            let data = calendar(&[
                exception(100, 600, name_len, "Hol", 8),
                exception(101, 600, 0, "", 0),
            ]);
            // The name is read; the next exception would start past the
            // end of the data, so reading stops there.
            assert_eq!(names(&exceptions_of(&data)), [Some("Hol")]);
        }
    }

    #[test]
    fn calendar_exception_name_length_past_end_of_data_stops_reading() {
        // 96 bytes of name claimed, 8 present: the second record is never
        // reached.
        let data = calendar(&[
            exception(100, 600, 96, "Hol", 8),
            exception(101, 600, 0, "", 0),
        ]);
        assert_eq!(names(&exceptions_of(&data)), [Some("Hol")]);
    }

    #[test]
    fn calendar_exception_odd_name_length_rounds_to_four_bytes() {
        // Name lengths 1, 3 and 5 are rounded up to 4, 4 and 8 bytes.
        let data = calendar(&[
            exception(100, 600, 1, "", 4),
            exception(101, 600, 3, "A", 4),
            exception(102, 600, 5, "BC", 8),
            exception(103, 600, 0, "", 0),
        ]);
        let exceptions = exceptions_of(&data);
        assert_eq!(names(&exceptions), [Some(""), Some("A"), Some("BC"), None]);
        assert_eq!(
            exceptions[3].from_date,
            get_date(&data, 424 + 92 + 4 + 92 + 4 + 92 + 8)
        );
    }

    #[test]
    fn work_weeks_after_the_exceptions_are_counted() {
        /// One work week: 420 bytes of days, two dates, 8 bytes and a name.
        fn week(name_length: i32, padded: usize) -> Vec<u8> {
            let mut record = vec![0u8; 436];
            record[432..436].copy_from_slice(&name_length.to_le_bytes());
            record.resize(436 + padded, 0);
            record
        }
        let count = |stated: i32, weeks: &[Vec<u8>]| {
            let mut data = calendar(&[exception(100, 600, 4, "X", 4)]);
            data.extend(stated.to_le_bytes());
            data.extend(weeks.concat());
            let (_, end) = parse_calendar_exceptions(&data);
            count_work_weeks(&data, end.expect("all read"))
        };
        assert_eq!(count(0, &[]), 0);
        assert_eq!(count(2, &[week(6, 8), week(0, 0)]), 2);
        // Never more than the file says or has room for.
        assert_eq!(count(1, &[week(0, 0), week(0, 0)]), 1);
        assert_eq!(count(i32::MAX, &[week(0, 0)]), 1);
        assert_eq!(count(-1, &[week(0, 0)]), 0);
        assert_eq!(count(2, &[week(i32::MAX, 0), week(0, 0)]), 1);
        assert_eq!(count(2, &[week(-4, 0), week(0, 0)]), 1);
    }

    #[test]
    fn negative_duration_does_not_overflow() {
        // Exception periods.
        let data = calendar(&[exception(100, -600, 0, "", 0)]);
        let exceptions = exceptions_of(&data);
        assert_eq!(exceptions.len(), 1);
        let range = &exceptions[0].ranges[0];
        assert_eq!(range.start_seconds, 8 * 3600);
        assert_eq!(range.end_seconds, range.start_seconds);

        // Day hours: Monday with one period of -60 minutes from 08:00.
        let mut days = vec![0u8; 420];
        let monday = 60;
        days[monday + 2..monday + 4].copy_from_slice(&1i16.to_le_bytes());
        days[monday + 8..monday + 10].copy_from_slice(&4800i16.to_le_bytes());
        days[monday + 20..monday + 22].copy_from_slice(&(-600i16).to_le_bytes());
        let hours = parse_calendar_day_hours(&days);
        let range = &hours[1].as_ref().expect("monday hours").ranges[0];
        assert_eq!(range.start_seconds, 8 * 3600);
        assert_eq!(range.end_seconds, range.start_seconds);
    }

    #[test]
    fn range_end_seconds_clamps_and_saturates() {
        assert_eq!(range_end_seconds(100, 60_000), 160);
        assert_eq!(range_end_seconds(100, -1), 100);
        assert_eq!(range_end_seconds(100, i64::MIN), 100);
        assert_eq!(range_end_seconds(u32::MAX - 1, 60_000), u32::MAX);
        assert_eq!(range_end_seconds(0, i64::MAX), u32::MAX);
    }

    #[test]
    fn period_count_is_bounded_to_record_layout() {
        // Exception periods: a stored count above six reads six periods,
        // and the following record is still read at the right offset.
        let mut first = exception(100, 600, 4, "A", 4);
        first[14..16].copy_from_slice(&100i16.to_le_bytes());
        let data = calendar(&[first, exception(101, 600, 4, "X", 4)]);
        let exceptions = exceptions_of(&data);
        assert_eq!(exceptions.len(), 2);
        assert_eq!(exceptions[0].ranges.len(), MAX_PERIODS);
        assert_eq!(exceptions[1].from_date, get_date(&data, 424 + 92 + 4));
        assert_eq!(exceptions[1].name.as_deref(), Some("X"));
        assert_eq!(exceptions[1].ranges.len(), 1);

        // Day hours: Monday with a stored count above six reads six
        // periods; Tuesday is read as before.
        let mut days = vec![0u8; 420];
        let (monday, tuesday) = (60, 120);
        days[monday + 2..monday + 4].copy_from_slice(&100i16.to_le_bytes());
        days[tuesday + 2..tuesday + 4].copy_from_slice(&1i16.to_le_bytes());
        days[tuesday + 8..tuesday + 10].copy_from_slice(&4800i16.to_le_bytes());
        days[tuesday + 20..tuesday + 22].copy_from_slice(&600i16.to_le_bytes());
        let hours = parse_calendar_day_hours(&days);
        assert_eq!(hours.len(), 7);
        let monday_hours = hours[1].as_ref().expect("monday hours");
        assert_eq!(monday_hours.ranges.len(), MAX_PERIODS);
        let tuesday_hours = hours[2].as_ref().expect("tuesday hours");
        assert_eq!(tuesday_hours.ranges.len(), 1);
        assert_eq!(tuesday_hours.ranges[0].start_seconds, 8 * 3600);
        assert_eq!(tuesday_hours.ranges[0].end_seconds, 9 * 3600);
    }

    #[test]
    fn exception_name_is_read_within_stated_length() {
        // Neither name has a terminator inside its stated length, and each
        // is followed directly by the next record.
        let data = calendar(&[
            exception(100, 600, 2, "Ho", 4),
            exception(101, 600, 4, "AB", 4),
            exception(102, 600, 4, "X", 4),
        ]);
        let exceptions = exceptions_of(&data);
        assert_eq!(names(&exceptions), [Some("H"), Some("AB"), Some("X")]);
        assert_eq!(
            exceptions[2].from_date,
            get_date(&data, 424 + 92 + 4 + 92 + 4)
        );
    }
}

// ---------------------------------------------------------------------
// Tasks. Ported from MPP14Reader.processTaskData / createTaskMap and
// FieldMap14.getDefaultTaskData.
// ---------------------------------------------------------------------

const NULL_TASK_BLOCK_SIZE: usize = 16;

/// Legacy field IDs used both as the fifth argument throughout
/// `FieldMap14.getDefaultTaskData` and as the field identifier in the
/// on-disk field map (see `field_map`). MPXJ's own `FieldMap` class reads
/// META_DATA (boolean flag) locations from a hardcoded table rather than
/// the on-disk map (its authors note in `FieldMap.FieldItem.read` that
/// they haven't worked out how to derive a byte/bit location from that
/// data), so MILESTONE and TASK_MODE are deliberately not looked up here;
/// see `task_bit_flags`.
mod task_field {
    pub const UNIQUE_ID: i32 = 86;
    pub const ID: i32 = 23;
    pub const PARENT_TASK_UNIQUE_ID: i32 = 160;
    pub const OUTLINE_LEVEL: i32 = 249;
    pub const SCHEDULED_DURATION: i32 = 29;
    pub const ACTUAL_DURATION_UNITS: i32 = 181;
    pub const ACTUAL_DURATION: i32 = 28;
    pub const CONSTRAINT_TYPE: i32 = 17;
    pub const CONSTRAINT_DATE: i32 = 18;
    pub const SCHEDULED_START: i32 = 35;
    pub const SCHEDULED_FINISH: i32 = 36;
    pub const ACTUAL_START: i32 = 41;
    pub const ACTUAL_FINISH: i32 = 42;
    pub const PERCENT_COMPLETE: i32 = 32;
    pub const REMAINING_DURATION: i32 = 31;
    pub const PHYSICAL_PERCENT_COMPLETE: i32 = 1119;
    pub const DEADLINE: i32 = 437;
    pub const SUBPROJECT_TASKS_UNIQUE_ID_OFFSET: i32 = 458;
    pub const SUBPROJECT_TASK_ID: i32 = 255;
    pub const CALENDAR_UNIQUE_ID: i32 = 401;
    pub const WORK: i32 = 0;
    pub const ACTUAL_WORK: i32 = 2;
    pub const COST: i32 = 5;
    pub const ACTUAL_COST: i32 = 7;
    pub const EARLY_FINISH: i32 = 38;
    pub const LATE_START: i32 = 39;
    pub const EARLY_START: i32 = 37;
    pub const LATE_FINISH: i32 = 40;
    pub const FREE_SLACK: i32 = 21;
    pub const START_SLACK: i32 = 438;
    pub const FINISH_SLACK: i32 = 439;
    pub const START: i32 = 1283;
    pub const FINISH: i32 = 1284;
    pub const MANUAL_DURATION: i32 = 1288;
    pub const NAME: i32 = 14;
    pub const WBS: i32 = 16;
    pub const NOTES: i32 = 15;
    pub const BASELINE_START: i32 = 1299;
    pub const BASELINE_FINISH: i32 = 1300;
    pub const BASELINE_DURATION: i32 = 1301;
    pub const BASELINE_WORK: i32 = 1;
    pub const BASELINE_COST: i32 = 6;
    // (start, finish, duration, work, cost) per baseline 1-10.
    pub const BASELINE_N: [(i32, i32, i32, i32, i32); 10] = [
        (1302, 1303, 1304, 485, 484),
        (1305, 1306, 1307, 496, 495),
        (1308, 1309, 1310, 507, 506),
        (1311, 1312, 1313, 518, 517),
        (1314, 1315, 1316, 529, 528),
        (1317, 1318, 1319, 547, 546),
        (1320, 1321, 1322, 558, 557),
        (1323, 1324, 1325, 569, 568),
        (1326, 1327, 1328, 580, 579),
        (1329, 1330, 1331, 591, 590),
    ];

    // "Estimated" baseline fields: MS Project writes these instead of the
    // plain BASELINE_START/FINISH/DURATION fields above whenever the
    // baseline was captured from a task that didn't have hard dates set
    // (e.g. an auto-scheduled task with no manual baseline override).
    // MPXJ's MPPReader.copyEstimatedBaselineFields falls back to these
    // (TASK_ESTIMATED_BASELINE_FIELDS in MPPReader.java) whenever the
    // plain field is absent; see FieldMap14.java for these key values.
    pub const BASELINE_ESTIMATED_START: i32 = 43;
    pub const BASELINE_ESTIMATED_FINISH: i32 = 44;
    pub const BASELINE_ESTIMATED_DURATION: i32 = 27;
    // (estimated start, estimated finish, estimated duration) per baseline 1-10.
    pub const BASELINE_N_ESTIMATED: [(i32, i32, i32); 10] = [
        (482, 483, 487),
        (493, 494, 498),
        (504, 505, 509),
        (515, 516, 520),
        (526, 527, 531),
        (544, 545, 549),
        (555, 556, 560),
        (566, 567, 571),
        (577, 578, 582),
        (588, 589, 593),
    ];

    /// Every legacy ID `read_tasks` looks up in the field map.
    pub fn wanted() -> Vec<i32> {
        let mut ids = vec![
            UNIQUE_ID,
            ID,
            PARENT_TASK_UNIQUE_ID,
            OUTLINE_LEVEL,
            SCHEDULED_DURATION,
            ACTUAL_DURATION_UNITS,
            ACTUAL_DURATION,
            CONSTRAINT_TYPE,
            CONSTRAINT_DATE,
            SCHEDULED_START,
            SCHEDULED_FINISH,
            ACTUAL_START,
            ACTUAL_FINISH,
            PERCENT_COMPLETE,
            REMAINING_DURATION,
            PHYSICAL_PERCENT_COMPLETE,
            DEADLINE,
            SUBPROJECT_TASKS_UNIQUE_ID_OFFSET,
            SUBPROJECT_TASK_ID,
            CALENDAR_UNIQUE_ID,
            WORK,
            ACTUAL_WORK,
            COST,
            ACTUAL_COST,
            EARLY_FINISH,
            LATE_START,
            EARLY_START,
            LATE_FINISH,
            FREE_SLACK,
            START_SLACK,
            FINISH_SLACK,
            START,
            FINISH,
            MANUAL_DURATION,
            NAME,
            WBS,
            NOTES,
            BASELINE_START,
            BASELINE_FINISH,
            BASELINE_DURATION,
            BASELINE_WORK,
            BASELINE_COST,
            BASELINE_ESTIMATED_START,
            BASELINE_ESTIMATED_FINISH,
            BASELINE_ESTIMATED_DURATION,
        ];
        for (s, f, d, w, c) in BASELINE_N {
            ids.extend([s, f, d, w, c]);
        }
        for (s, f, d) in BASELINE_N_ESTIMATED {
            ids.extend([s, f, d]);
        }
        ids.extend(crate::reader::custom_fields::wanted());
        ids
    }
}

/// Pick block 0 (`data`) or block 1 (`data2`) as resolved by the field map.
fn pick<'a>(data: &'a [u8], data2: &'a [u8], block: usize) -> &'a [u8] {
    if block == 0 {
        data
    } else {
        data2
    }
}

struct TaskBitFlags {
    milestone_meta_offset: usize,
    milestone_mask: i32,
    task_mode_meta2_offset: usize,
    task_mode_mask: i32,
    active_mask: i32,
}

/// Bit flag locations vary by MS Project product year. Project 2010 uses
/// one layout; 2013 and 2016-365 share field positions that differ from
/// 2010 (they don't fully match each other, but the fields zaf-mpp reads,
/// MILESTONE, TASK_MODE and ACTIVE, happen to share the same offsets for
/// both). ACTIVE is in the same place as TASK_MODE, with its own mask. See `MPP14Reader.PROJECT2010_TASK_META_DATA_BIT_FLAGS` and
/// siblings.
fn task_bit_flags(application_version: u32) -> TaskBitFlags {
    if application_version <= 14 {
        TaskBitFlags {
            milestone_meta_offset: 8,
            milestone_mask: 0x20,
            task_mode_meta2_offset: 8,
            task_mode_mask: 0x08,
            active_mask: 0x04,
        }
    } else {
        TaskBitFlags {
            milestone_meta_offset: 10,
            milestone_mask: 0x02,
            task_mode_meta2_offset: 8,
            task_mode_mask: 0x80,
            active_mask: 0x40,
        }
    }
}

/// Milestone flag (from FixedMeta), task mode and active flag (from
/// Fixed2Meta). A task whose record has no such flag is active, MPXJ's
/// default (`Task.defaultActive`).
fn task_flags(meta: &[u8], meta2: &[u8], bit_flags: &TaskBitFlags) -> (bool, TaskMode, bool) {
    let milestone = get_int(meta, bit_flags.milestone_meta_offset) & bit_flags.milestone_mask != 0;
    let task_mode =
        if get_int(meta2, bit_flags.task_mode_meta2_offset) & bit_flags.task_mode_mask != 0 {
            TaskMode::ManuallyScheduled
        } else {
            TaskMode::AutoScheduled
        };
    let active = meta2.len() <= bit_flags.task_mode_meta2_offset
        || get_int(meta2, bit_flags.task_mode_meta2_offset) & bit_flags.active_mask != 0;
    (milestone, task_mode, active)
}

/// Where earlier slots are zero-length duplicates of this slot (same data
/// offsets in both FixedMeta and Fixed2Meta), Project takes the bit flags
/// from the earliest one. Returns the slot to read task metadata from;
/// the data blocks are still read from `index`.
///
/// Ported from MPXJ MPP14Reader.resolveTaskDataMetaIndex (commit faefcc4e7).
fn resolve_task_meta_index(
    fixed_meta: &FixedMeta,
    fixed_data: &FixedData<'_>,
    fixed2_meta: &FixedMeta,
    fixed2_data: &FixedData<'_>,
    mut index: usize,
) -> usize {
    while index > 3
        && is_zero_length_duplicate(fixed_meta, fixed_data, index)
        && is_zero_length_duplicate(fixed2_meta, fixed2_data, index)
        && get_int(fixed_meta.byte_array(index - 1).unwrap_or(&[]), 0) & 0x06 == 0
    {
        index -= 1;
    }
    index
}

/// True if the slot before `index` has no data and the same data offset as
/// `index`. A missing meta entry (MPXJ would fail on it) stops the walk.
///
/// Ported from MPXJ MPP14Reader.isZeroLengthDuplicate (commit faefcc4e7).
fn is_zero_length_duplicate(meta: &FixedMeta, data: &FixedData<'_>, index: usize) -> bool {
    if data.byte_array(index - 1).is_some() {
        return false;
    }
    match (meta.byte_array(index - 1), meta.byte_array(index)) {
        (Some(prev), Some(cur)) => get_int(prev, 4) == get_int(cur, 4),
        _ => false,
    }
}

/// Whether a task's total slack is within the critical limit, in days.
///
/// Converting slack from another unit can land a rounding error above the
/// limit, so less than a millionth of a day over it is within it. Slack is
/// stored in tenths of a minute, which is far more than that.
fn within_limit(slack: MppDuration, limit_days: i32, scale: &DurationScale) -> bool {
    scale.days(slack) <= f64::from(limit_days) + 1e-6
}

fn read_tasks(
    container: &mut SliceContainer<'_>,
    project_props: &Props,
    application_version: u32,
    scale: &DurationScale,
    critical_slack_limit_days: i32,
    counts: &mut UnreadCounts,
    text: Rc<TextBudget>,
) -> MppResult<Vec<Task>> {
    let dir = format!("{PROJECT_DIR}/TBkndTask");
    if !container.storage_exists(&dir) {
        return Ok(Vec::new());
    }

    let field_map = FieldMap::from_props(
        project_props,
        &[TASK_FIELD_MAP, TASK_FIELD_MAP2],
        &task_field::wanted(),
    );
    let (uid_block, uid_off) = field_map.fixed(task_field::UNIQUE_ID, 0, 0);
    let (id_block, id_off) = field_map.fixed(task_field::ID, 0, 4);
    let (parent_block, parent_off) = field_map.fixed(task_field::PARENT_TASK_UNIQUE_ID, 0, 36);
    let (outline_block, outline_off) = field_map.fixed(task_field::OUTLINE_LEVEL, 0, 40);
    let (sched_dur_block, sched_dur_off) = field_map.fixed(task_field::SCHEDULED_DURATION, 0, 42);
    let (dur_units_block, dur_units_off) =
        field_map.fixed(task_field::ACTUAL_DURATION_UNITS, 0, 46);
    let (actual_dur_block, actual_dur_off) = field_map.fixed(task_field::ACTUAL_DURATION, 0, 48);
    let (constraint_type_block, constraint_type_off) =
        field_map.fixed(task_field::CONSTRAINT_TYPE, 0, 56);
    let (constraint_date_block, constraint_date_off) =
        field_map.fixed(task_field::CONSTRAINT_DATE, 0, 80);
    let (sched_start_block, sched_start_off) = field_map.fixed(task_field::SCHEDULED_START, 0, 64);
    let (sched_finish_block, sched_finish_off) =
        field_map.fixed(task_field::SCHEDULED_FINISH, 0, 68);
    let (actual_start_block, actual_start_off) = field_map.fixed(task_field::ACTUAL_START, 0, 72);
    let (actual_finish_block, actual_finish_off) =
        field_map.fixed(task_field::ACTUAL_FINISH, 0, 76);
    let (percent_block, percent_off) = field_map.fixed(task_field::PERCENT_COMPLETE, 0, 90);
    let (remaining_block, remaining_off) = field_map.fixed(task_field::REMAINING_DURATION, 0, 52);
    let (deadline_block, deadline_off) = field_map.fixed(task_field::DEADLINE, 0, 122);
    let (calendar_block, calendar_off) = field_map.fixed(task_field::CALENDAR_UNIQUE_ID, 0, 118);
    let (work_block, work_off) = field_map.fixed(task_field::WORK, 0, 126);
    let (actual_work_block, actual_work_off) = field_map.fixed(task_field::ACTUAL_WORK, 0, 134);
    let (cost_block, cost_off) = field_map.fixed(task_field::COST, 0, 150);
    let (actual_cost_block, actual_cost_off) = field_map.fixed(task_field::ACTUAL_COST, 0, 166);
    let (early_finish_block, early_finish_off) = field_map.fixed(task_field::EARLY_FINISH, 0, 8);
    let (late_start_block, late_start_off) = field_map.fixed(task_field::LATE_START, 0, 12);
    let (early_start_block, early_start_off) = field_map.fixed(task_field::EARLY_START, 0, 106);
    let (late_finish_block, late_finish_off) = field_map.fixed(task_field::LATE_FINISH, 0, 110);
    let (free_slack_block, free_slack_off) = field_map.fixed(task_field::FREE_SLACK, 0, 24);
    let (start_slack_block, start_slack_off) = field_map.fixed(task_field::START_SLACK, 0, 28);
    let (finish_slack_block, finish_slack_off) = field_map.fixed(task_field::FINISH_SLACK, 0, 32);
    let (start_block, start_off) = field_map.fixed(task_field::START, 1, 50);
    let (finish_block, finish_off) = field_map.fixed(task_field::FINISH, 1, 54);
    let (manual_dur_block, manual_dur_off) = field_map.fixed(task_field::MANUAL_DURATION, 1, 58);

    let name_key = field_map.var(task_field::NAME, task_field::NAME);
    let wbs_key = field_map.var(task_field::WBS, task_field::WBS);
    let physical_percent_key = field_map.var(
        task_field::PHYSICAL_PERCENT_COMPLETE,
        task_field::PHYSICAL_PERCENT_COMPLETE,
    );
    let subproject_offset_key = field_map.var(
        task_field::SUBPROJECT_TASKS_UNIQUE_ID_OFFSET,
        task_field::SUBPROJECT_TASKS_UNIQUE_ID_OFFSET,
    );
    let subproject_task_key = field_map.var(
        task_field::SUBPROJECT_TASK_ID,
        task_field::SUBPROJECT_TASK_ID,
    );
    let notes_key = field_map.var(task_field::NOTES, task_field::NOTES);
    let baseline_start_key = field_map.var(task_field::BASELINE_START, task_field::BASELINE_START);
    let baseline_finish_key =
        field_map.var(task_field::BASELINE_FINISH, task_field::BASELINE_FINISH);
    let baseline_duration_key =
        field_map.var(task_field::BASELINE_DURATION, task_field::BASELINE_DURATION);
    let baseline_work_key = field_map.var(task_field::BASELINE_WORK, task_field::BASELINE_WORK);
    let baseline_cost_key = field_map.var(task_field::BASELINE_COST, task_field::BASELINE_COST);
    let baseline_n_keys: [(i32, i32, i32, i32, i32); 10] = std::array::from_fn(|i| {
        let (s, f, d, w, c) = task_field::BASELINE_N[i];
        (
            field_map.var(s, s),
            field_map.var(f, f),
            field_map.var(d, d),
            field_map.var(w, w),
            field_map.var(c, c),
        )
    });
    let baseline_estimated_start_key = field_map.var(
        task_field::BASELINE_ESTIMATED_START,
        task_field::BASELINE_ESTIMATED_START,
    );
    let baseline_estimated_finish_key = field_map.var(
        task_field::BASELINE_ESTIMATED_FINISH,
        task_field::BASELINE_ESTIMATED_FINISH,
    );
    let baseline_estimated_duration_key = field_map.var(
        task_field::BASELINE_ESTIMATED_DURATION,
        task_field::BASELINE_ESTIMATED_DURATION,
    );
    let baseline_n_estimated_keys: [(i32, i32, i32); 10] = std::array::from_fn(|i| {
        let (s, f, d) = task_field::BASELINE_N_ESTIMATED[i];
        (
            field_map.var(s, s),
            field_map.var(f, f),
            field_map.var(d, d),
        )
    });

    let var_meta_bytes = container.stream(&format!("{dir}/VarMeta"))?;
    let var_meta = VarMeta::parse(&var_meta_bytes)?;
    let var_data_bytes = container.stream(&format!("{dir}/Var2Data"))?;
    let var_data = Var2Data::parse(&var_meta, &var_data_bytes);

    let fixed_meta_bytes = container.stream(&format!("{dir}/FixedMeta"))?;
    let fixed_meta = FixedMeta::parse(&fixed_meta_bytes, 47)?;
    let fixed_data_bytes = container.stream(&format!("{dir}/FixedData"))?;
    // No cap on record size: the real per-file layout, not a hardcoded
    // default, determines how large a task record is (see `field_map`).
    let fixed_data = FixedData::parse_with_meta(&fixed_meta, &fixed_data_bytes, 0);

    let fixed2_meta_bytes = container.stream(&format!("{dir}/Fixed2Meta"))?;
    let fixed2_meta = FixedMeta::parse_with_candidates(
        &fixed2_meta_bytes,
        fixed_data.item_count(),
        &[92, 93, 94, 95, 96],
    )?;
    let fixed2_data_bytes = container.stream(&format!("{dir}/Fixed2Data"))?;
    let fixed2_data = FixedData::parse_with_meta(&fixed2_meta, &fixed2_data_bytes, 0);

    let bit_flags = task_bit_flags(application_version);
    let custom_fields = TaskCustomFields::new(
        container,
        PROJECT_DIR,
        &field_map,
        application_version,
        *scale,
        text,
    )?;

    // Smallest record we trust as real, complete task data: enough to
    // cover every field this reader looks up in fixed block 0. Real
    // per-file layouts can place these fields well beyond MPXJ's own
    // hardcoded default offsets, so this is computed from the resolved
    // layout rather than a fixed constant.
    let min_block0_size = [
        (uid_block, uid_off),
        (id_block, id_off),
        (parent_block, parent_off),
        (outline_block, outline_off),
        (sched_dur_block, sched_dur_off),
        (dur_units_block, dur_units_off),
        (actual_dur_block, actual_dur_off),
        (constraint_type_block, constraint_type_off),
        (constraint_date_block, constraint_date_off),
        (sched_start_block, sched_start_off),
        (sched_finish_block, sched_finish_off),
        (actual_start_block, actual_start_off),
        (actual_finish_block, actual_finish_off),
        (percent_block, percent_off),
        (calendar_block, calendar_off),
        (work_block, work_off),
        (actual_work_block, actual_work_off),
        (cost_block, cost_off),
        (actual_cost_block, actual_cost_off),
        (early_finish_block, early_finish_off),
        (late_start_block, late_start_off),
        (early_start_block, early_start_off),
        (late_finish_block, late_finish_off),
        (free_slack_block, free_slack_off),
        (start_slack_block, start_slack_off),
        (finish_slack_block, finish_slack_off),
    ]
    .iter()
    .filter(|(block, _)| *block == 0)
    .map(|(_, off)| off.saturating_add(8))
    .max()
    .unwrap_or(64);

    // Ported from `MPP14Reader.createTaskMap`: walk backwards so that,
    // where duplicate unique IDs exist, the later (higher index) record
    // wins. The 75%-of-max-size heuristic MPXJ uses to reject incomplete
    // records is replaced with a simple minimum big enough to cover every
    // field this reader reads, since the true per-file maximum record size
    // (computed from every field MS Project knows about, not just the
    // ones zaf-mpp reads) isn't reproduced here.
    // `(unique_id, index)`, pushed in descending index order so that
    // keeping the first entry per unique ID keeps the highest index.
    let mut task_map: Vec<(i32, usize)> = Vec::new();
    let item_count = fixed_meta.adjusted_item_count();
    for loop_idx in (3..item_count).rev() {
        let (Some(data), Some(_data2)) = (
            fixed_data.byte_array(loop_idx),
            fixed2_data.byte_array(loop_idx),
        ) else {
            continue;
        };
        let Some(meta) = fixed_meta.byte_array(loop_idx) else {
            continue;
        };
        if meta.len() < 4 {
            continue;
        }
        let flags = get_int(meta, 0);
        if flags & 0x02 != 0 {
            continue; // deleted
        }
        if data.len() == NULL_TASK_BLOCK_SIZE {
            continue; // null task placeholder: not represented in the output
        }
        if data.len() < min_block0_size {
            continue; // too little data to trust
        }
        let unique_id = get_int(data, uid_off);
        task_map.push((unique_id, loop_idx));
    }
    crate::util::sort_dedup_keep_first(&mut task_map, |e| e.0);

    let mut tasks = Vec::with_capacity(task_map.len());
    for (unique_id, index) in task_map {
        let Some(data) = fixed_data.byte_array(index) else {
            continue;
        };
        let data2 = fixed2_data.byte_array(index).unwrap_or(&[]);
        // Bit flags come from the resolved slot; the data blocks stay at
        // `index`.
        let meta_index =
            resolve_task_meta_index(&fixed_meta, &fixed_data, &fixed2_meta, &fixed2_data, index);
        let meta = fixed_meta.byte_array(meta_index).unwrap_or(&[]);
        let meta2 = fixed2_meta.byte_array(meta_index).unwrap_or(&[]);

        let id = get_int(pick(data, data2, id_block), id_off);
        let outline_level = get_short(pick(data, data2, outline_block), outline_off);
        let parent_task_unique_id = {
            let v = get_int(pick(data, data2, parent_block), parent_off);
            if v == 0 {
                None
            } else {
                Some(v)
            }
        };

        let duration_units_raw = get_short(pick(data, data2, dur_units_block), dur_units_off);
        let duration_units = get_duration_time_units(duration_units_raw, TimeUnit::Days);
        let scheduled_duration = scale.duration(
            get_int(pick(data, data2, sched_dur_block), sched_dur_off),
            duration_units,
        );
        let actual_duration = scale.duration(
            get_int(pick(data, data2, actual_dur_block), actual_dur_off),
            duration_units,
        );

        let (milestone, task_mode, active) = task_flags(meta, meta2, &bit_flags);

        let scheduled_start = get_timestamp(pick(data, data2, sched_start_block), sched_start_off);
        let scheduled_finish =
            get_timestamp(pick(data, data2, sched_finish_block), sched_finish_off);
        let block1_start = get_timestamp(pick(data, data2, start_block), start_off);
        let block1_finish = get_timestamp(pick(data, data2, finish_block), finish_off);
        let manual_duration_raw = get_int(pick(data, data2, manual_dur_block), manual_dur_off);
        let manual_duration = scale.duration(manual_duration_raw, duration_units);

        let start = if block1_start.is_none()
            || (scheduled_start.is_some() && task_mode == TaskMode::AutoScheduled)
        {
            scheduled_start
        } else {
            block1_start
        };
        let finish = if block1_finish.is_none()
            || (scheduled_finish.is_some() && task_mode == TaskMode::AutoScheduled)
        {
            scheduled_finish
        } else {
            block1_finish
        };
        let duration = if task_mode == TaskMode::ManuallyScheduled {
            Some(manual_duration)
        } else {
            Some(scheduled_duration)
        };

        let calendar_unique_id = {
            let v = get_int(pick(data, data2, calendar_block), calendar_off);
            if v <= 0 {
                None
            } else {
                Some(v)
            }
        };

        // MS Project only writes the plain BASELINE_START/FINISH/DURATION
        // var-data fields when a task's baseline was explicitly captured
        // with hard dates; otherwise it records the "estimated" variants
        // instead. MPXJ's MPPReader.copyEstimatedBaselineFields performs
        // this same fallback as a post-processing pass (see
        // TASK_ESTIMATED_BASELINE_FIELDS in MPPReader.java); we do it
        // inline here.
        let vars = var_data.entity(unique_id);
        let baseline = Baseline {
            start: vars
                .timestamp(baseline_start_key)
                .or_else(|| vars.timestamp(baseline_estimated_start_key)),
            finish: vars
                .timestamp(baseline_finish_key)
                .or_else(|| vars.timestamp(baseline_estimated_finish_key)),
            duration: vars
                .byte_array(baseline_duration_key)
                .map(|v| scale.duration(get_int(v, 0), TimeUnit::Days))
                .or_else(|| {
                    vars.byte_array(baseline_estimated_duration_key)
                        .map(|v| scale.duration(get_int(v, 0), TimeUnit::Days))
                }),
            work: work_hours(vars.double(baseline_work_key)),
            cost: hundredths(vars.double(baseline_cost_key)),
        };

        let baselines: [Baseline; 10] = std::array::from_fn(|i| {
            let (start_t, finish_t, duration_t, work_t, cost_t) = baseline_n_keys[i];
            let (est_start_t, est_finish_t, est_duration_t) = baseline_n_estimated_keys[i];
            Baseline {
                start: vars
                    .timestamp(start_t)
                    .or_else(|| vars.timestamp(est_start_t)),
                finish: vars
                    .timestamp(finish_t)
                    .or_else(|| vars.timestamp(est_finish_t)),
                duration: vars
                    .byte_array(duration_t)
                    .map(|v| scale.duration(get_int(v, 0), TimeUnit::Days))
                    .or_else(|| {
                        vars.byte_array(est_duration_t)
                            .map(|v| scale.duration(get_int(v, 0), TimeUnit::Days))
                    }),
                work: work_hours(vars.double(work_t)),
                cost: hundredths(vars.double(cost_t)),
            }
        });

        let name = vars.unicode_string(name_key);
        let wbs = vars.unicode_string(wbs_key);

        let percent_complete = get_short(pick(data, data2, percent_block), percent_off) as f64;
        let cost = hundredths(get_double(pick(data, data2, cost_block), cost_off));
        let actual_cost = hundredths(get_double(
            pick(data, data2, actual_cost_block),
            actual_cost_off,
        ));
        let work = work_hours(get_double(pick(data, data2, work_block), work_off));
        let actual_work = work_hours(get_double(
            pick(data, data2, actual_work_block),
            actual_work_off,
        ));
        let actual_finish =
            get_timestamp(pick(data, data2, actual_finish_block), actual_finish_off);
        let notes = vars
            .byte_array(notes_key)
            .map(|v| crate::rtf::strip(&latin1_text(v)));

        let early_finish = get_timestamp(pick(data, data2, early_finish_block), early_finish_off);
        let late_start = get_timestamp(pick(data, data2, late_start_block), late_start_off);
        let early_start = get_timestamp(pick(data, data2, early_start_block), early_start_off);
        let late_finish = get_timestamp(pick(data, data2, late_finish_block), late_finish_off);
        let free_slack = Some(scale.duration(
            get_int(pick(data, data2, free_slack_block), free_slack_off),
            duration_units,
        ));
        let start_slack = Some(scale.duration(
            get_int(pick(data, data2, start_slack_block), start_slack_off),
            duration_units,
        ));
        let finish_slack = Some(scale.duration(
            get_int(pick(data, data2, finish_slack_block), finish_slack_off),
            duration_units,
        ));

        // Ported from `MicrosoftSlackCalculator.calculateTotalSlack`: once
        // a task has actually started, its total slack tracks finish
        // slack alone; otherwise it's whichever of start/finish slack is
        // smaller. zaf-mpp compares raw values without the calendar-aware
        // unit conversion MPXJ applies when start and finish slack differ
        // in units, since in practice both share the task's duration
        // units.
        let actual_start_for_slack =
            get_timestamp(pick(data, data2, actual_start_block), actual_start_off);
        let total_slack = if actual_start_for_slack.is_some() {
            finish_slack
        } else {
            match (start_slack, finish_slack) {
                (Some(s), Some(f)) if s.value < f.value => Some(s),
                (Some(_), Some(f)) => Some(f),
                (a, b) => a.or(b),
            }
        };

        // Ported from `Task.calculateCritical`, dropping the "no text
        // override" clause (`Show*Text` fields are out of scope). The limit
        // is in days and the slack in the task's own units.
        let critical = actual_finish.is_none()
            && total_slack.is_some_and(|s| within_limit(s, critical_slack_limit_days, scale))
            && (percent_complete as i64) != 100
            && task_mode == TaskMode::AutoScheduled;

        // Skip tasks that never got a real name and have every plausible
        // date at the epoch: these are the "phantom" null tasks MPXJ
        // filters out at the end of `processTaskData`.
        if name.is_none() && start.is_none() && finish.is_none() {
            continue;
        }

        // An inserted project has the offset its tasks' unique IDs get in
        // this file (`SUBPROJECT_TASKS_UNIQUEID_OFFSET`). A task with a
        // subproject task ID stands for one in another file: `MPP14Reader`
        // marks it external.
        let is_set = |key| vars.byte_array(key).is_some_and(|v| get_int(v, 0) != 0);
        counts.subprojects += usize::from(is_set(subproject_offset_key));
        counts.external_tasks += usize::from(is_set(subproject_task_key));

        let remaining_data = pick(data, data2, remaining_block);
        // -1 is no duration, as in `MPPUtility.getAdjustedDuration`.
        let remaining_duration = (remaining_data.len() >= remaining_off.saturating_add(4))
            .then(|| get_int(remaining_data, remaining_off))
            .filter(|&raw| raw != -1)
            .map(|raw| scale.duration(raw, duration_units));
        let physical_percent_complete = vars
            .byte_array(physical_percent_key)
            .filter(|v| v.len() >= 2)
            .map(|v| f64::from(get_short(v, 0)));

        let custom_fields = custom_fields.read(&vars, data, data2, meta)?;

        tasks.push(Task {
            unique_id,
            id,
            name,
            outline_level,
            parent_task_unique_id,
            wbs,
            activity_id: None,
            activity_type: None,
            active,
            start,
            finish,
            actual_start: actual_start_for_slack,
            actual_finish,
            duration,
            actual_duration: Some(actual_duration),
            work,
            actual_work,
            percent_complete,
            planned_duration: None,
            remaining_duration,
            percent_complete_type: None,
            physical_percent_complete,
            early_start,
            early_finish,
            late_start,
            late_finish,
            free_slack,
            start_slack,
            finish_slack,
            total_slack,
            critical,
            milestone,
            summary: false,
            task_mode,
            constraint_type: ConstraintType::from_mpp(get_short(
                pick(data, data2, constraint_type_block),
                constraint_type_off,
            )),
            constraint_date: get_timestamp(
                pick(data, data2, constraint_date_block),
                constraint_date_off,
            ),
            secondary_constraint_type: None,
            secondary_constraint_date: None,
            external_early_start: None,
            external_late_finish: None,
            deadline: get_timestamp(pick(data, data2, deadline_block), deadline_off),
            calendar_unique_id,
            minutes_per_day: None,
            minutes_per_week: None,
            minutes_per_month: None,
            cost,
            actual_cost,
            notes,
            predecessors: Vec::new(),
            baseline,
            baselines,
            custom_fields,
        });
    }

    Ok(tasks)
}

/// Ported from `FieldMap`'s `CURRENCY`/`UNITS` case: raw fixed-data doubles
/// for cost and percentage-unit fields are stored scaled by 100, with
/// anything under half that (0.1 in real units) treated as absent.
fn hundredths(raw: f64) -> Option<f64> {
    if raw.abs() < 0.1 {
        None
    } else {
        Some(raw / 100.0)
    }
}

/// Ported from `FieldMap`'s `WORK` case: raw fixed-data doubles for work
/// fields are stored in milliseconds and always reported in hours,
/// regardless of the project's default work units.
fn work_hours(raw: f64) -> Option<MppDuration> {
    if raw.abs() < 1000.0 {
        None
    } else {
        Some(MppDuration {
            value: raw / 60000.0,
            units: TimeUnit::Hours,
        })
    }
}

/// Sets `Task::summary` for every task that has at least one child, and
/// sorts tasks by `id` to match on-disk presentation order. Ported from the
/// summary-flag portion of `MPPReader.read` (outline number generation and
/// external-task handling are out of scope).
fn link_hierarchy(tasks: &mut [Task]) {
    let mut parents: Vec<i32> = tasks
        .iter()
        .filter_map(|t| t.parent_task_unique_id)
        .collect();
    parents.sort_unstable();
    parents.dedup();
    for task in tasks.iter_mut() {
        task.summary = parents.binary_search(&task.unique_id).is_ok();
    }
    // Most files are in order already. Otherwise this sorts a list of the IDs
    // and then moves each task once: they are large.
    if !tasks.is_sorted_by_key(|t| t.id) {
        tasks.sort_by_cached_key(|t| t.id);
    }
}

/// Ported from `Task.generateWBS`: real MPP files rarely store an explicit
/// per-task WBS value (that field is only present in var-data if the user
/// customized the WBS mask), so MPXJ falls back to auto-numbering tasks by
/// creation order — position among siblings, dotted with the parent's own
/// WBS — and only keeps an explicit value when one was actually read.
/// `tasks` must already be in creation/display order (sorted by `id`, as
/// `link_hierarchy` above leaves them) since child counters are position
/// counts, not a function of the tree shape alone. A hierarchy deeper than
/// [`MAX_OUTLINE_DEPTH`], or generated codes past
/// [`crate::MAX_WBS_TEXT_BYTES`] in total, is refused.
fn generate_auto_wbs(tasks: &mut [Task]) -> MppResult<()> {
    // Child counters keyed by parent unique ID, with -1 for top-level
    // tasks (so a parent ID of -1 shares the top-level counter, as it
    // did when this was a map keyed the same way).
    const TOP_LEVEL: i32 = -1;
    let mut counter_keys: Vec<i32> = tasks
        .iter()
        .map(|t| t.parent_task_unique_id.unwrap_or(TOP_LEVEL))
        .collect();
    counter_keys.sort_unstable();
    counter_keys.dedup();
    let mut counts = vec![0i32; counter_keys.len()];

    // Position of each task by unique ID; a parent's WBS is only visible
    // once that parent has been processed (it appears earlier by ID).
    let mut positions: Vec<(i32, usize)> = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| (t.unique_id, i))
        .collect();
    crate::util::sort_dedup_keep_last(&mut positions, |e| e.0);

    // Depth of each task's WBS code: the project summary task is 0, a task
    // under a visible parent one more than that parent, any other task 1.
    let mut depths = vec![0usize; tasks.len()];
    // Total length of the WBS codes generated so far.
    let mut wbs_text = 0usize;

    for i in 0..tasks.len() {
        let task = &tasks[i];
        let visible_parent = task.parent_task_unique_id.and_then(|parent_uid| {
            positions
                .binary_search_by_key(&parent_uid, |e| e.0)
                .ok()
                .map(|j| positions[j].1)
                .filter(|&p| p < i)
        });
        depths[i] = match (task.unique_id, visible_parent) {
            (0, _) => 0,
            (_, Some(p)) => depths[p] + 1,
            (_, None) => 1,
        };
        if depths[i] > MAX_OUTLINE_DEPTH {
            return Err(MppError::NestingTooDeep {
                context: "MPP task hierarchy",
                limit: MAX_OUTLINE_DEPTH,
            });
        }
        // Sibling position (none for the project summary task), counted
        // for every task, including those with an explicit WBS.
        let count = if task.unique_id == 0 {
            None
        } else {
            let key = task.parent_task_unique_id.unwrap_or(TOP_LEVEL);
            let slot = counter_keys
                .binary_search(&key)
                .expect("every key collected");
            counts[slot] += 1;
            Some(counts[slot].to_string())
        };
        if task.wbs.is_some() {
            continue;
        }
        // The parent code this one extends, if any.
        let prefix = match (&count, task.parent_task_unique_id) {
            (Some(_), Some(_)) => {
                let parent_wbs = visible_parent
                    .and_then(|p| tasks[p].wbs.as_deref())
                    .unwrap_or("");
                (parent_wbs != "0").then_some(parent_wbs)
            }
            _ => None,
        };
        let auto_wbs = match (count, prefix) {
            (None, _) => {
                charge_wbs_text(&mut wbs_text, 1, "WBS codes")?;
                "0".to_string()
            }
            (Some(count), None) => {
                charge_wbs_text(&mut wbs_text, count.len(), "WBS codes")?;
                count
            }
            (Some(count), Some(parent_wbs)) => {
                charge_wbs_text(
                    &mut wbs_text,
                    parent_wbs.len() + 1 + count.len(),
                    "WBS codes",
                )?;
                format!("{parent_wbs}.{count}")
            }
        };
        tasks[i].wbs = Some(auto_wbs);
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Relations. Ported from ConstraintFactory.process.
// ---------------------------------------------------------------------

fn read_relations(
    container: &mut SliceContainer<'_>,
    tasks: &mut [Task],
    application_version: u32,
    scale: &DurationScale,
) -> MppResult<()> {
    let dir = format!("{PROJECT_DIR}/TBkndCons");
    if !container.storage_exists(&dir) {
        return Ok(());
    }

    let fixed_meta_bytes = container.stream(&format!("{dir}/FixedMeta"))?;
    let fixed_meta = FixedMeta::parse(&fixed_meta_bytes, 10)?;
    let fixed_data_bytes = container.stream(&format!("{dir}/FixedData"))?;
    let fixed_data = FixedData::parse_fixed_size(&fixed_data_bytes, 20);

    // `read_tasks` returns tasks in strictly ascending unique ID order
    // (`link_hierarchy` re-sorts by ID only after this), so look them up
    // by binary search.
    debug_assert!(tasks.windows(2).all(|w| w[0].unique_id < w[1].unique_id));
    let task_index = |unique_id: i32| tasks.binary_search_by_key(&unique_id, |t| t.unique_id).ok();

    let count = fixed_meta.adjusted_item_count();
    // Ported from `ConstraintFactory.process`: Project 2013 and later
    // swapped the position of the lag value and its units within the
    // relation record relative to 2010.
    let (duration_offset, duration_units_offset) = if application_version > 14 {
        (14usize, 18usize)
    } else {
        (16usize, 14usize)
    };

    let mut pending: Vec<(usize, Relation)> = Vec::new();

    for loop_idx in 0..count {
        let Some(meta) = fixed_meta.byte_array(loop_idx) else {
            continue;
        };
        if meta.len() < 8 || get_short(meta, 0) != 0 {
            continue; // deleted
        }
        let Some(index) = fixed_data.index_from_offset(get_int(meta, 4)) else {
            continue;
        };
        let Some(data) = fixed_data.byte_array(index) else {
            continue;
        };
        if data.len() < 14 {
            continue;
        }

        let task_id1 = get_int(data, 4); // predecessor
        let task_id2 = get_int(data, 8); // successor
        if task_id1 == 0 || task_id2 == 0 || task_id1 == task_id2 {
            continue;
        }

        let Some(successor_idx) = task_index(task_id2) else {
            continue;
        };
        if task_index(task_id1).is_none() {
            continue;
        }

        let relation_type = RelationType::from_mpp(get_short(data, 12));
        let units = get_duration_time_units(get_short(data, duration_units_offset), TimeUnit::Days);
        let lag = scale.duration(get_int(data, duration_offset), units);

        pending.push((
            successor_idx,
            Relation {
                unique_id: get_int(data, 0),
                predecessor_task_unique_id: task_id1,
                successor_task_unique_id: task_id2,
                relation_type,
                lag,
            },
        ));
    }

    for (successor_idx, relation) in pending {
        tasks[successor_idx].predecessors.push(relation);
    }

    Ok(())
}

// ---------------------------------------------------------------------
// Resources. Ported from MPP14Reader.processResourceData / createResourceMap
// and FieldMap14.getDefaultResourceData.
// ---------------------------------------------------------------------

mod resource_field {
    pub const UNIQUE_ID: i32 = 27;
    pub const ID: i32 = 0;
    pub const NAME: i32 = 1;
    pub const INITIALS: i32 = 2;
    pub const GROUP: i32 = 3;
    pub const EMAIL_ADDRESS: i32 = 35;
    pub const MAX_UNITS: i32 = 4;
    pub const STANDARD_RATE: i32 = 6;
    pub const OVERTIME_RATE: i32 = 7;
    pub const COST: i32 = 12;
    pub const WORK: i32 = 13;

    /// Every legacy ID `read_resources` looks up in the field map.
    pub const WANTED: [i32; 11] = [
        UNIQUE_ID,
        ID,
        NAME,
        INITIALS,
        GROUP,
        EMAIL_ADDRESS,
        MAX_UNITS,
        STANDARD_RATE,
        OVERTIME_RATE,
        COST,
        WORK,
    ];
}

fn read_resources(
    container: &mut SliceContainer<'_>,
    project_props: &Props,
    application_version: u32,
    resource_calendar_map: &BTreeMap<i32, i32>,
) -> MppResult<Vec<Resource>> {
    let dir = format!("{PROJECT_DIR}/TBkndRsc");
    if !container.storage_exists(&dir) {
        return Ok(Vec::new());
    }

    let field_map = FieldMap::from_props(
        project_props,
        &[RESOURCE_FIELD_MAP, RESOURCE_FIELD_MAP2],
        &resource_field::WANTED,
    );
    let (uid_block, uid_off) = field_map.fixed(resource_field::UNIQUE_ID, 0, 0);
    let (id_block, id_off) = field_map.fixed(resource_field::ID, 0, 4);
    let (max_units_block, max_units_off) = field_map.fixed(resource_field::MAX_UNITS, 0, 44);
    let (std_rate_block, std_rate_off) = field_map.fixed(resource_field::STANDARD_RATE, 0, 28);
    let (ot_rate_block, ot_rate_off) = field_map.fixed(resource_field::OVERTIME_RATE, 0, 36);
    let (cost_block, cost_off) = field_map.fixed(resource_field::COST, 0, 140);
    let (work_block, work_off) = field_map.fixed(resource_field::WORK, 0, 52);
    let name_key = field_map.var(resource_field::NAME, resource_field::NAME);
    let initials_key = field_map.var(resource_field::INITIALS, resource_field::INITIALS);
    let group_key = field_map.var(resource_field::GROUP, resource_field::GROUP);
    let email_key = field_map.var(resource_field::EMAIL_ADDRESS, resource_field::EMAIL_ADDRESS);

    let var_meta_bytes = container.stream(&format!("{dir}/VarMeta"))?;
    let var_meta = VarMeta::parse(&var_meta_bytes)?;
    let var_data_bytes = container.stream(&format!("{dir}/Var2Data"))?;
    let var_data = Var2Data::parse(&var_meta, &var_data_bytes);

    let fixed_meta_bytes = container.stream(&format!("{dir}/FixedMeta"))?;
    let fixed_meta = FixedMeta::parse(&fixed_meta_bytes, 37)?;
    let fixed_data_bytes = container.stream(&format!("{dir}/FixedData"))?;
    // No cap: see the equivalent note in `read_tasks`.
    let fixed_data = FixedData::parse_with_meta(&fixed_meta, &fixed_data_bytes, 0);

    let (resource_type_offset, resource_type_mask) = if application_version > 14 {
        (12, 0x10)
    } else {
        (9, 0x02)
    };

    // Smallest record trusted as real resource data: enough to cover
    // every field this reader reads (see the equivalent note in
    // `read_tasks` for why this replaces MPXJ's hardcoded max size).
    let min_size = [
        (uid_block, uid_off),
        (id_block, id_off),
        (max_units_block, max_units_off),
        (std_rate_block, std_rate_off),
        (ot_rate_block, ot_rate_off),
        (cost_block, cost_off),
        (work_block, work_off),
    ]
    .iter()
    .filter(|(block, _)| *block == 0)
    .map(|(_, off)| off.saturating_add(8))
    .max()
    .unwrap_or(48);

    let mut resource_map: Vec<(i32, usize)> = Vec::new();
    let item_count = fixed_meta.adjusted_item_count();
    for loop_idx in 0..item_count {
        let Some(data) = fixed_data.byte_array(loop_idx) else {
            continue;
        };
        if data.len() < min_size {
            continue;
        }
        let unique_id = get_short(data, uid_off);
        resource_map.push((unique_id, loop_idx));
    }
    crate::util::sort_dedup_keep_first(&mut resource_map, |e| e.0);

    let mut resources = Vec::with_capacity(resource_map.len());
    for (id, index) in resource_map {
        let Some(data) = fixed_data.byte_array(index) else {
            continue;
        };
        let meta = fixed_meta.byte_array(index).unwrap_or(&[]);

        let resource_type = if meta.len() > resource_type_offset
            && (meta[resource_type_offset] as i32 & resource_type_mask) != 0
        {
            ResourceType::Work
        } else {
            ResourceType::Material
        };

        // Standard/overtime rate is stored as an amount per minute; MPXJ's
        // `convertRateFromHours` rescales using the paired *_UNITS field.
        // zaf-mpp always reports a per-hour rate for simplicity.
        let standard_rate_raw = get_double(data, std_rate_off);
        let overtime_rate_raw = get_double(data, ot_rate_off);

        resources.push(Resource {
            unique_id: id,
            id: get_int(data, id_off),
            name: var_data.unicode_string(id, name_key),
            initials: var_data.unicode_string(id, initials_key),
            group: var_data.unicode_string(id, group_key),
            email_address: var_data.unicode_string(id, email_key),
            resource_type,
            standard_rate_per_hour: standard_rate_raw,
            overtime_rate_per_hour: overtime_rate_raw,
            max_units: hundredths(get_double(data, max_units_off)).unwrap_or(0.0),
            cost: hundredths(get_double(data, cost_off)),
            work: work_hours(get_double(data, work_off)),
            calendar_unique_id: resource_calendar_map.get(&id).copied(),
        });
    }

    Ok(resources)
}

// ---------------------------------------------------------------------
// Assignments. Ported from MPP14Reader.processAssignmentData and
// FieldMap14.getDefaultAssignmentData. MPXJ's `ResourceAssignmentFactory`
// additionally reads timephased data, which is out of scope.
// ---------------------------------------------------------------------

mod assignment_field {
    pub const UNIQUE_ID: i32 = 0;
    pub const TASK_UNIQUE_ID: i32 = 1;
    pub const RESOURCE_UNIQUE_ID: i32 = 2;
    pub const START: i32 = 20;
    pub const FINISH: i32 = 21;
    pub const ASSIGNMENT_UNITS: i32 = 7;
    pub const WORK: i32 = 8;
    pub const ACTUAL_WORK: i32 = 10;
    pub const COST: i32 = 26;
    pub const ACTUAL_COST: i32 = 28;

    /// Every legacy ID `read_assignments` looks up in the field map.
    pub const WANTED: [i32; 10] = [
        UNIQUE_ID,
        TASK_UNIQUE_ID,
        RESOURCE_UNIQUE_ID,
        START,
        FINISH,
        ASSIGNMENT_UNITS,
        WORK,
        ACTUAL_WORK,
        COST,
        ACTUAL_COST,
    ];
}

fn read_assignments(
    container: &mut SliceContainer<'_>,
    project_props: &Props,
    tasks: &[Task],
    resources: &[Resource],
) -> MppResult<Vec<Assignment>> {
    let dir = format!("{PROJECT_DIR}/TBkndAssn");
    if !container.storage_exists(&dir) {
        return Ok(Vec::new());
    }

    // Unlike tasks and resources, MPP14 assignment records always have a
    // fixed 110 byte size regardless of the on-disk field map; only the
    // offsets of individual fields within that record can differ.
    let field_map = FieldMap::from_props(
        project_props,
        &[ASSIGNMENT_FIELD_MAP, ASSIGNMENT_FIELD_MAP2],
        &assignment_field::WANTED,
    );
    let (_, uid_off) = field_map.fixed(assignment_field::UNIQUE_ID, 0, 0);
    let (_, task_uid_off) = field_map.fixed(assignment_field::TASK_UNIQUE_ID, 0, 4);
    let (_, resource_uid_off) = field_map.fixed(assignment_field::RESOURCE_UNIQUE_ID, 0, 8);
    let (_, start_off) = field_map.fixed(assignment_field::START, 0, 12);
    let (_, finish_off) = field_map.fixed(assignment_field::FINISH, 0, 16);
    let (_, units_off) = field_map.fixed(assignment_field::ASSIGNMENT_UNITS, 0, 46);
    let (_, work_off) = field_map.fixed(assignment_field::WORK, 0, 54);
    let (_, actual_work_off) = field_map.fixed(assignment_field::ACTUAL_WORK, 0, 62);
    let (_, cost_off) = field_map.fixed(assignment_field::COST, 0, 86);
    let (_, actual_cost_off) = field_map.fixed(assignment_field::ACTUAL_COST, 0, 94);

    let fixed_meta_bytes = container.stream(&format!("{dir}/FixedMeta"))?;
    let fixed_meta = FixedMeta::parse(&fixed_meta_bytes, 34)?;
    let fixed_data_bytes = container.stream(&format!("{dir}/FixedData"))?;
    let fixed_data = FixedData::parse_fixed_size(&fixed_data_bytes, 110);

    let task_uids: HashSet<i32> = tasks.iter().map(|t| t.unique_id).collect();
    let resource_uids: HashSet<i32> = resources.iter().map(|r| r.unique_id).collect();

    let records = assignment_records(
        &fixed_meta,
        &fixed_data,
        task_uid_off,
        resource_uid_off,
        &task_uids,
        &resource_uids,
    );

    let mut assignments = Vec::with_capacity(records.len());
    for data in records {
        let unique_id = get_int(data, uid_off);
        let task_unique_id = get_int(data, task_uid_off);
        let resource_unique_id = {
            let v = get_int(data, resource_uid_off);
            if v <= 0 {
                None
            } else {
                Some(v)
            }
        };

        assignments.push(Assignment {
            unique_id,
            task_unique_id,
            resource_unique_id,
            start: get_timestamp(data, start_off),
            finish: get_timestamp(data, finish_off),
            work: work_hours(get_double(data, work_off)),
            actual_work: work_hours(get_double(data, actual_work_off)),
            units: hundredths(get_double(data, units_off)).unwrap_or(0.0),
            cost: hundredths(get_double(data, cost_off)),
            actual_cost: hundredths(get_double(data, actual_cost_off)),
        });
    }

    Ok(assignments)
}

/// The assignment records to read, in FixedMeta order. Ported from
/// `ResourceAssignmentFactory.process` (MPXJ at d77ad47, lines 100 to 147)
/// by Jon Iles, LGPL-2.1-or-later: records are reached through FixedMeta,
/// looping over the item count in the block header, and a record is
/// skipped, in this order, when:
///
/// - its FixedMeta byte 0 is non-zero (a deleted record, line 103);
/// - its task unique ID is not among the tasks read (line 136);
/// - its task already has an assignment for the same resource (line 142,
///   `Task.getExistingResourceAssignment`), so the first one is kept. A
///   resource unique ID that names no resource read counts as no resource,
///   as in MPXJ, so a task keeps at most one such assignment.
///
/// MPXJ also skips a record with no var data at that commit; upstream
/// later disabled that check for MPP14 (780f94fd3), so it is not applied
/// here.
fn assignment_records<'a>(
    fixed_meta: &FixedMeta,
    fixed_data: &FixedData<'a>,
    task_uid_off: usize,
    resource_uid_off: usize,
    task_uids: &HashSet<i32>,
    resource_uids: &HashSet<i32>,
) -> Vec<&'a [u8]> {
    let count = usize::try_from(fixed_meta.reported_item_count)
        .unwrap_or(0)
        .min(fixed_meta.adjusted_item_count());
    let mut seen: HashSet<(i32, Option<i32>)> = HashSet::new();
    let mut records = Vec::new();
    for i in 0..count {
        let Some(meta) = fixed_meta.byte_array(i) else {
            continue;
        };
        if meta.len() < 8 || meta[0] != 0 {
            continue;
        }
        let Some(index) = fixed_data.index_from_offset(get_int(meta, 4)) else {
            continue;
        };
        let Some(data) = fixed_data.byte_array(index) else {
            continue;
        };
        if data.len() < 110 {
            continue;
        }

        let task_unique_id = get_int(data, task_uid_off);
        if !task_uids.contains(&task_unique_id) {
            continue;
        }
        let resource = Some(get_int(data, resource_uid_off)).filter(|r| resource_uids.contains(r));
        if !seen.insert((task_unique_id, resource)) {
            continue;
        }
        records.push(data);
    }
    records
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXED_META_MAGIC: u32 = 0xFADFADBA;

    /// One FixedMeta slot: flags at byte 0, data offset at byte 4, plus
    /// any extra `(byte, value)` pairs.
    struct Slot {
        flags: i32,
        offset: i32,
        extra: Vec<(usize, u8)>,
    }

    fn slot(flags: i32, offset: i32) -> Slot {
        Slot {
            flags,
            offset,
            extra: Vec::new(),
        }
    }

    fn meta_bytes(item_size: usize, slots: &[Slot]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&FIXED_META_MAGIC.to_le_bytes());
        out.extend_from_slice(&0i32.to_le_bytes());
        out.extend_from_slice(&(slots.len() as i32).to_le_bytes());
        out.extend_from_slice(&0i32.to_le_bytes());
        for s in slots {
            let mut item = vec![0u8; item_size];
            item[0..4].copy_from_slice(&s.flags.to_le_bytes());
            item[4..8].copy_from_slice(&s.offset.to_le_bytes());
            for &(at, v) in &s.extra {
                item[at] = v;
            }
            out.extend_from_slice(&item);
        }
        out
    }

    /// Resolve `index` over a FixedMeta (47 byte items) and a Fixed2Meta
    /// (92 byte items) built from the given slots, each with `data_len`
    /// bytes of data.
    fn resolve(meta1: &[Slot], meta2: &[Slot], data_len: usize, index: usize) -> usize {
        let m1 = FixedMeta::parse(&meta_bytes(47, meta1), 47).unwrap();
        let m2 = FixedMeta::parse(&meta_bytes(92, meta2), 92).unwrap();
        let bytes = vec![0u8; data_len];
        let d1 = FixedData::parse_with_meta(&m1, &bytes, 0);
        let d2 = FixedData::parse_with_meta(&m2, &bytes, 0);
        resolve_task_meta_index(&m1, &d1, &m2, &d2, index)
    }

    /// Slots 0 to 3 hold 10 bytes each; slots 4, 5 and 6 share offset 40,
    /// so 4 and 5 are zero-length and 6 holds the last 10 bytes.
    fn duplicate_layout() -> Vec<Slot> {
        [0, 10, 20, 30, 40, 40, 40]
            .iter()
            .map(|&o| slot(0, o))
            .collect()
    }

    #[test]
    fn resolve_task_meta_index_walks_back_over_zero_length_duplicates() {
        let index = resolve(&duplicate_layout(), &duplicate_layout(), 50, 6);
        assert_eq!(index, 4);
    }

    #[test]
    fn resolve_task_meta_index_stops_at_deleted_or_nonempty() {
        // Previous slot has data: slot 6 starts at 45, so slot 5 (at 40)
        // is 5 bytes long.
        let mut with_data = duplicate_layout();
        with_data[6].offset = 45;
        assert_eq!(resolve(&with_data, &with_data, 50, 6), 6);

        // Different offset in Fixed2Meta only: slot 5 is zero-length in both
        // blocks but its Fixed2Meta offset differs from slot 6's.
        let mut meta2 = duplicate_layout();
        meta2[5].offset = 50;
        assert_eq!(resolve(&duplicate_layout(), &meta2, 50, 6), 6);

        // Flags with 0x02 (deleted) or 0x04 set on the previous slot.
        for flag in [0x02, 0x04] {
            let mut flagged = duplicate_layout();
            flagged[5].flags = flag;
            assert_eq!(resolve(&flagged, &duplicate_layout(), 50, 6), 6);
        }
        // A set flag further back stops the walk there.
        let mut flagged = duplicate_layout();
        flagged[4].flags = 0x02;
        assert_eq!(resolve(&flagged, &duplicate_layout(), 50, 6), 5);

        // Index 3 is the floor even when earlier slots are duplicates too.
        let floor: Vec<Slot> = [0, 10, 10, 10, 10, 10, 10]
            .iter()
            .map(|&o| slot(0, o))
            .collect();
        assert_eq!(resolve(&floor, &floor, 20, 6), 3);
    }

    #[test]
    fn critical_limit_is_in_days_whatever_the_slack_is_in() {
        let scale = DurationScale::new(480, 2400, 20);
        let within =
            |value, units, limit| within_limit(MppDuration { value, units }, limit, &scale);
        // 16 hours and 960 minutes are 2 days.
        assert!(within(16.0, TimeUnit::Hours, 2));
        assert!(!within(17.0, TimeUnit::Hours, 2));
        assert!(within(960.0, TimeUnit::Minutes, 2));
        // A week is 5 days, a month 20.
        assert!(!within(1.0, TimeUnit::Weeks, 2));
        assert!(within(1.0, TimeUnit::Weeks, 5));
        assert!(!within(1.0, TimeUnit::Months, 5));
        // An elapsed day is 24 hours, so 3 working days.
        assert!(!within(1.0, TimeUnit::ElapsedDays, 2));
        // Slack of exactly the limit is within it, whatever unit it was
        // stored in, and a tenth of a minute more is not.
        for (day, week, month) in [(450, 2250, 20), (444, 2220, 21), (1050, 5250, 19)] {
            let scale = DurationScale::new(day, week, month);
            for days in 1..=200 {
                for units in [
                    TimeUnit::Minutes,
                    TimeUnit::Hours,
                    TimeUnit::Days,
                    TimeUnit::Weeks,
                    TimeUnit::Months,
                ] {
                    let raw = days * day * 10;
                    assert!(within_limit(scale.duration(raw, units), days, &scale));
                    assert!(!within_limit(scale.duration(raw + 1, units), days, &scale));
                }
            }
        }
        // The default limit of 0 is the same in every unit.
        for units in [TimeUnit::Hours, TimeUnit::Weeks, TimeUnit::ElapsedDays] {
            assert!(within(0.0, units, 0));
            assert!(within(-1.0, units, 0));
            assert!(!within(0.5, units, 0));
        }
    }

    #[test]
    fn task_flags_come_from_resolved_slot() {
        // Project 2016 layout: milestone at FixedMeta byte 10 (0x02), task
        // mode at Fixed2Meta byte 8 (0x80).
        let bit_flags = task_bit_flags(16);
        let mut meta1 = duplicate_layout();
        meta1[4].extra.push((
            bit_flags.milestone_meta_offset,
            bit_flags.milestone_mask as u8,
        ));
        let mut meta2 = duplicate_layout();
        meta2[4].extra.push((
            bit_flags.task_mode_meta2_offset,
            bit_flags.task_mode_mask as u8,
        ));

        let m1 = FixedMeta::parse(&meta_bytes(47, &meta1), 47).unwrap();
        let m2 = FixedMeta::parse(&meta_bytes(92, &meta2), 92).unwrap();
        let bytes = vec![0u8; 50];
        let d1 = FixedData::parse_with_meta(&m1, &bytes, 0);
        let d2 = FixedData::parse_with_meta(&m2, &bytes, 0);

        // The selected slot (the old behaviour) carries neither flag.
        let selected = task_flags(
            m1.byte_array(6).unwrap(),
            m2.byte_array(6).unwrap(),
            &bit_flags,
        );
        assert_eq!(selected, (false, TaskMode::AutoScheduled, false));

        let resolved = resolve_task_meta_index(&m1, &d1, &m2, &d2, 6);
        assert_eq!(resolved, 4);
        let flags = task_flags(
            m1.byte_array(resolved).unwrap(),
            m2.byte_array(resolved).unwrap(),
            &bit_flags,
        );
        assert_eq!(flags, (true, TaskMode::ManuallyScheduled, false));

        // With no metadata the task is active.
        assert!(task_flags(&[], &[], &bit_flags).2);
    }

    /// A parent chain `len` tasks deep under the project summary task.
    fn task_chain(len: usize) -> Vec<Task> {
        let mut tasks = vec![crate::reader::p6::blank_task(0)];
        for i in 1..=len as i32 {
            let mut task = crate::reader::p6::blank_task(i);
            task.parent_task_unique_id = Some(i - 1);
            tasks.push(task);
        }
        tasks
    }

    #[test]
    fn auto_wbs_accepts_a_hierarchy_at_the_outline_limit() {
        let mut tasks = task_chain(MAX_OUTLINE_DEPTH);
        generate_auto_wbs(&mut tasks).expect("at the limit");
        let deepest = tasks.last().and_then(|t| t.wbs.as_deref()).expect("wbs");
        assert_eq!(deepest.split('.').count(), MAX_OUTLINE_DEPTH);
        let total: usize = tasks
            .iter()
            .filter_map(|t| t.wbs.as_ref())
            .map(String::len)
            .sum();
        assert!(total < 2 * MAX_OUTLINE_DEPTH * MAX_OUTLINE_DEPTH, "{total}");
    }

    #[test]
    fn auto_wbs_refuses_a_hierarchy_over_the_outline_limit() {
        let mut tasks = task_chain(MAX_OUTLINE_DEPTH + 1);
        let err = generate_auto_wbs(&mut tasks).expect_err("over the limit");
        assert_eq!(err.kind(), "nesting_too_deep");
    }

    /// A parent with an explicit WBS code `len` bytes long and `children`
    /// tasks under it, which are numbered from that code.
    fn long_code_family(len: usize, children: usize) -> Vec<Task> {
        let mut parent = crate::reader::p6::blank_task(1);
        parent.wbs = Some("w".repeat(len));
        let mut tasks = vec![crate::reader::p6::blank_task(0), parent];
        for i in 0..children as i32 {
            let mut task = crate::reader::p6::blank_task(2 + i);
            task.parent_task_unique_id = Some(1);
            tasks.push(task);
        }
        tasks
    }

    #[test]
    fn auto_wbs_text_budget_edges() {
        const LEN: usize = 64 * 1024;
        // Generated codes: "0" for the summary task, then the parent's code,
        // a dot and the child's number for each child.
        let mut total = 1;
        let mut fit = 0;
        while total + LEN + 1 + (fit + 1).to_string().len() <= crate::MAX_WBS_TEXT_BYTES {
            fit += 1;
            total += LEN + 1 + fit.to_string().len();
        }
        let mut tasks = long_code_family(LEN, fit);
        generate_auto_wbs(&mut tasks).expect("within the budget");
        drop(tasks);
        let mut tasks = long_code_family(LEN, fit + 1);
        let err = generate_auto_wbs(&mut tasks).expect_err("over the budget");
        assert_eq!(err.kind(), "output_too_large");
    }

    /// A 110 byte assignment record with the default field offsets: unique
    /// ID at 0, task unique ID at 4, resource unique ID at 8.
    fn assignment_record(unique_id: i32, task: i32, resource: i32) -> Vec<u8> {
        let mut data = vec![0u8; 110];
        data[0..4].copy_from_slice(&unique_id.to_le_bytes());
        data[4..8].copy_from_slice(&task.to_le_bytes());
        data[8..12].copy_from_slice(&resource.to_le_bytes());
        data
    }

    /// Unique IDs of the records `assignment_records` keeps, for records
    /// laid out one per FixedMeta slot with the given slot flags.
    fn kept_assignments(records: &[(i32, Vec<u8>)]) -> Vec<i32> {
        let slots: Vec<Slot> = records
            .iter()
            .enumerate()
            .map(|(i, (flags, _))| slot(*flags, (i * 110) as i32))
            .collect();
        let meta = FixedMeta::parse(&meta_bytes(34, &slots), 34).unwrap();
        let bytes: Vec<u8> = records.iter().flat_map(|(_, d)| d.clone()).collect();
        let data = FixedData::parse_fixed_size(&bytes, 110);
        let tasks: HashSet<i32> = [1, 2].into();
        let resources: HashSet<i32> = [10, 20].into();
        assignment_records(&meta, &data, 4, 8, &tasks, &resources)
            .into_iter()
            .map(|d| get_int(d, 0))
            .collect()
    }

    #[test]
    fn assignment_with_deleted_meta_flag_is_skipped() {
        let kept = kept_assignments(&[
            (0, assignment_record(1, 1, 10)),
            (2, assignment_record(2, 2, 10)),
            (0, assignment_record(3, 2, 20)),
        ]);
        assert_eq!(kept, vec![1, 3]);
    }

    #[test]
    fn assignment_for_missing_task_is_skipped() {
        let kept = kept_assignments(&[
            (0, assignment_record(1, 1, 10)),
            (0, assignment_record(2, 99, 10)),
            (0, assignment_record(3, 2, 10)),
        ]);
        assert_eq!(kept, vec![1, 3]);
    }

    #[test]
    fn repeated_task_and_resource_pair_keeps_first() {
        let kept = kept_assignments(&[
            (0, assignment_record(1, 1, 10)),
            (0, assignment_record(2, 1, 20)),
            (0, assignment_record(3, 1, 10)),
            (0, assignment_record(4, 2, 10)),
        ]);
        assert_eq!(kept, vec![1, 2, 4]);
    }

    #[test]
    fn unknown_resources_count_as_one_resource_per_task() {
        // -65535 is the "no resource" value; 30 names no resource read.
        let kept = kept_assignments(&[
            (0, assignment_record(1, 1, -65535)),
            (0, assignment_record(2, 1, 30)),
            (0, assignment_record(3, 2, 30)),
        ]);
        assert_eq!(kept, vec![1, 3]);
    }

    #[test]
    fn assignment_records_stop_at_meta_header_count() {
        let records = [
            (0, assignment_record(1, 1, 10)),
            (0, assignment_record(2, 2, 10)),
        ];
        let slots: Vec<Slot> = (0..2).map(|i| slot(0, i * 110)).collect();
        let mut meta = meta_bytes(34, &slots);
        meta[8..12].copy_from_slice(&1i32.to_le_bytes());
        let meta = FixedMeta::parse(&meta, 34).unwrap();
        let bytes: Vec<u8> = records.iter().flat_map(|(_, d)| d.clone()).collect();
        let data = FixedData::parse_fixed_size(&bytes, 110);
        let kept = assignment_records(&meta, &data, 4, 8, &[1, 2].into(), &[10].into());
        assert_eq!(kept.len(), 1);
        assert_eq!(get_int(kept[0], 0), 1);
    }

    #[test]
    fn assignment_records_follow_meta_offsets() {
        // Slot 0 points at the second record, slot 1 at the first, and
        // slot 2 at an offset that names no record.
        let records = [assignment_record(1, 1, 10), assignment_record(2, 2, 10)];
        let slots = [slot(0, 110), slot(0, 0), slot(0, 55)];
        let meta = FixedMeta::parse(&meta_bytes(34, &slots), 34).unwrap();
        let bytes: Vec<u8> = records.concat();
        let data = FixedData::parse_fixed_size(&bytes, 110);
        let kept: Vec<i32> = assignment_records(&meta, &data, 4, 8, &[1, 2].into(), &[10].into())
            .into_iter()
            .map(|d| get_int(d, 0))
            .collect();
        assert_eq!(kept, vec![2, 1]);
    }
}
