//! Ported from MPXJ's Primavera reader family:
//! src/main/java/org/mpxj/primavera/ (TableProjectReader, TableContextReader,
//! XerProjectReader, XmlProjectReader, XmlReaderHelper, and the small
//! `*Helper` enum-mapping classes). Copyright (c) Packwood Software, Jon Iles.
//! Licensed under the GNU Lesser General Public License, version 2.1 or later.
//!
//! Shared semantic layer for the two Primavera P6 formats this crate reads:
//! XER (`reader::p6::xer`) and PMXML (`reader::p6::pmxml`). Both parsers
//! produce the intermediate [`P6Data`] representation defined here, and
//! [`build_project`] maps that onto the crate's [`crate::model::Project`] —
//! so the P6-to-MPP semantic decisions live in exactly one place and the two
//! formats agree by construction.
//!
//! Scope: like the MPP14 reader, this is a deliberate subset of MPXJ,
//! restricted to the fields `model::Project` carries. Activity codes, UDFs,
//! expense items, steps, roles and shifts are out of scope: what an
//! activity has of them is counted in `Project::unread`. Where MPXJ measures
//! working time and this crate uses simpler arithmetic on the stored hour
//! counts, that is documented at the point it happens.

pub(crate) mod pmxml;
pub(crate) mod structured_text;
pub(crate) mod xer;

mod build;
mod float;

#[cfg(test)]
pub(crate) use build::blank_task;
pub(crate) use build::build_project;
pub(crate) use float::{calculate_missing_float, CalculatedFloat, TotalFloatType};

use std::borrow::Cow;

use crate::id_map::{id_set, IdMap, IdSet};
use crate::model::{
    ActivityType, ConstraintType, LagCalendar, PercentCompleteType, ProgressMode, RelationType,
    ResourceType, StartToStartLagFrom,
};
use crate::util::{MppDate, MppDateTime, MppDuration, TimeUnit};

/// Everything extracted from a P6 file, before mapping to the MPP-shaped
/// model. Field names follow the XER column names, since those are the
/// terser of the two formats' vocabularies; the PMXML parser translates its
/// element names into these.
#[derive(Debug, Default)]
pub(crate) struct P6Data<'a> {
    /// Size of the file in bytes, which limits the text copied from it.
    pub file_len: usize,
    pub projects: Vec<P6Project<'a>>,
    pub calendars: Vec<P6Calendar<'a>>,
    pub wbs: Vec<P6Wbs<'a>>,
    /// PMXML only; see `activity_rows` for XER.
    pub activities: Vec<P6Activity<'a>>,
    /// The rows of an XER file's activities, which are read one at a time as
    /// each becomes a task: all of them at once would take a third of the
    /// memory a large file needs.
    pub activity_rows: Option<xer::ActivityRows<'a>>,
    pub relations: Vec<P6Relation<'a>>,
    pub resources: Vec<P6Resource<'a>>,
    pub assignments: Vec<P6Assignment>,
    /// Global preferences (PMXML only): hours per day/week/month, week
    /// start day. XER has no global equivalent; the builder falls back to
    /// the default calendar's hour counts.
    /// Every calendar uses the file's hours per period, not its own (PMXML
    /// only; an XER file does not say).
    pub ignore_calendar_periods: bool,
    pub hours_per_day: Option<f64>,
    pub hours_per_week: Option<f64>,
    pub hours_per_month: Option<f64>,
    pub week_start_day: Option<i32>,
    /// Default currency (XER `currtype` row matching the header currency,
    /// PMXML base currency).
    pub currency_symbol: Option<Cow<'a, str>>,
    pub currency_code: Option<Cow<'a, str>>,
    pub currency_digits: Option<i32>,
    /// Baseline projects (PMXML only), each on its own.
    pub baselines: Vec<P6Baseline<'a>>,
    pub unread: UnreadCounts,
}

/// A `<BaselineProject>`: a copy of a project as it was.
#[derive(Debug, Default)]
pub(crate) struct P6Baseline<'a> {
    pub object_id: Option<i32>,
    pub data_date: Option<MppDateTime>,
    pub activities: Vec<P6Activity<'a>>,
    pub assignments: Vec<P6Assignment>,
}

/// How many of each kind of thing the file has that is not read, in the
/// order first seen. See [`crate::model::Project::unread`].
#[derive(Debug, Default)]
pub(crate) struct UnreadCounts(Vec<(&'static str, usize)>);

impl UnreadCounts {
    pub(crate) fn add(&mut self, what: &'static str, count: usize) {
        if count == 0 {
            return;
        }
        match self.0.iter_mut().find(|(known, _)| *known == what) {
            Some((_, total)) => *total += count,
            None => self.0.push((what, count)),
        }
    }

    pub(crate) fn into_list(self) -> Vec<crate::model::Unread> {
        let unread = |(what, count): (&str, usize)| crate::model::Unread {
            what: what.to_string(),
            count,
        };
        self.0.into_iter().map(unread).collect()
    }
}

#[derive(Debug, Default)]
pub(crate) struct P6Project<'a> {
    pub proj_id: Option<i32>,
    pub short_name: Option<Cow<'a, str>>,
    /// The project's name (PMXML only; in XER it is the root WBS name).
    pub name: Option<Cow<'a, str>>,
    pub export_flag: bool,
    /// P6 "data date" — maps to the MPP status date.
    pub last_recalc_date: Option<MppDateTime>,
    pub plan_start_date: Option<MppDateTime>,
    pub scd_end_date: Option<MppDateTime>,
    /// "Must finish by".
    pub plan_end_date: Option<MppDateTime>,
    pub progress_mode: Option<ProgressMode>,
    /// Object ID of the project's current baseline project (PMXML only).
    pub baseline_id: Option<i32>,
    /// Total-float threshold (hours) below which an activity is critical.
    pub critical_drtn_hr_cnt: Option<f64>,
    /// "Longest path" rather than total-float criticality, if true.
    pub critical_path_type_is_longest_path: bool,
    /// How total float is calculated (PMXML only; XER stores the result).
    pub total_float_type: TotalFloatType,
    /// Calendar for relationship lag (PMXML only).
    pub lag_calendar: Option<LagCalendar>,
    /// The lag calendar to calculate float with (PMXML only), so that float
    /// is the same as in MPXJ.
    pub float_lag_calendar: Option<LagCalendar>,
    pub start_to_start_lag_from: Option<StartToStartLagFrom>,
    pub clndr_id: Option<i32>,
    pub wbs_code_separator: Option<Cow<'a, str>>,
    pub guid: Option<[u8; 16]>,
}

#[derive(Debug, Default)]
pub(crate) struct P6Wbs<'a> {
    pub wbs_id: i32,
    pub parent_wbs_id: Option<i32>,
    pub proj_id: Option<i32>,
    pub name: Option<Cow<'a, str>>,
    pub short_name: Option<Cow<'a, str>>,
    pub seq_num: Option<i32>,
}

/// What places an activity in its project.
#[derive(Debug)]
pub(crate) struct ActivityKey<'a> {
    pub task_id: i32,
    pub proj_id: Option<i32>,
    pub wbs_id: Option<i32>,
    /// As [`P6Activity::task_code`].
    pub task_code: Option<Cow<'a, str>>,
    /// Position in `P6Data::activities`, or of the row in the XER table.
    pub index: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct P6Activity<'a> {
    pub task_id: i32,
    pub proj_id: Option<i32>,
    pub wbs_id: Option<i32>,
    pub name: Option<Cow<'a, str>>,
    /// Activity ID as displayed in P6 (e.g. "A1010").
    pub task_code: Option<Cow<'a, str>>,
    pub activity_type: Option<ActivityType>,
    /// Marked as completed.
    pub completed: bool,
    /// Marked as started and not completed.
    pub in_progress: bool,
    pub clndr_id: Option<i32>,

    pub target_drtn_hr_cnt: Option<f64>,
    pub remain_drtn_hr_cnt: Option<f64>,
    /// At-completion duration in hours (PMXML only; XER derives it).
    pub at_completion_drtn_hr_cnt: Option<f64>,
    /// Actual duration in hours as exported (PMXML only).
    pub actual_drtn_hr_cnt: Option<f64>,
    /// Duration % complete 0-100 (PMXML only; XER derives it).
    pub duration_pct_complete: Option<f64>,
    pub percent_complete_type: Option<PercentCompleteType>,
    /// Physical % complete, 0-100.
    pub phys_complete_pct: Option<f64>,
    /// Units % complete 0-100 (PMXML only; XER derives it).
    pub units_pct_complete: Option<f64>,
    /// The percent complete P6 shows, 0-100 (PMXML only).
    pub pct_complete: Option<f64>,

    pub act_start_date: Option<MppDateTime>,
    pub act_end_date: Option<MppDateTime>,
    /// When work was suspended, and when it resumed.
    pub suspend_date: Option<MppDateTime>,
    pub resume_date: Option<MppDateTime>,
    /// Remaining early start ("restart_date") / finish ("reend_date").
    pub restart_date: Option<MppDateTime>,
    pub reend_date: Option<MppDateTime>,
    pub target_start_date: Option<MppDateTime>,
    pub target_end_date: Option<MppDateTime>,
    pub early_start_date: Option<MppDateTime>,
    pub early_end_date: Option<MppDateTime>,
    pub late_start_date: Option<MppDateTime>,
    pub late_end_date: Option<MppDateTime>,
    /// Start/Finish as exported (PMXML only; XER derives them).
    pub start_date: Option<MppDateTime>,
    pub finish_date: Option<MppDateTime>,
    /// Expected finish (PMXML only).
    pub expect_end_date: Option<MppDateTime>,
    pub external_early_start_date: Option<MppDateTime>,
    pub external_late_end_date: Option<MppDateTime>,

    pub cstr_type: ConstraintType,
    pub cstr_date: Option<MppDateTime>,
    pub cstr_type2: Option<ConstraintType>,
    pub cstr_date2: Option<MppDateTime>,

    pub total_float_hr_cnt: Option<f64>,
    pub free_float_hr_cnt: Option<f64>,
    /// Set when the file has no total float and it was calculated from the
    /// remaining early and late dates (PMXML only, see `float`).
    pub calculated_float: Option<CalculatedFloat>,
    /// On the longest ("driving") path, per P6's own scheduler.
    pub driving_path: bool,

    /// Labor + nonlabor unit counts, all in hours.
    pub act_work_qty: Option<f64>,
    pub act_equip_qty: Option<f64>,
    pub remain_work_qty: Option<f64>,
    pub remain_equip_qty: Option<f64>,
    pub target_work_qty: Option<f64>,
    pub target_equip_qty: Option<f64>,
}

#[derive(Debug)]
pub(crate) struct P6Relation<'a> {
    pub task_pred_id: Option<i32>,
    /// Successor activity.
    pub task_id: i32,
    /// Predecessor activity.
    pub pred_task_id: i32,
    pub relation_type: RelationType,
    pub lag_hr_cnt: Option<f64>,
    /// Projects of the successor and the predecessor.
    pub proj_id: Option<i32>,
    pub pred_proj_id: Option<i32>,
    /// The two activities by name, for a PMXML relation between projects.
    pub names: Option<Box<RelationNames<'a>>>,
}

/// The ends of a relation as PMXML names them.
#[derive(Debug, Default)]
pub(crate) struct RelationNames<'a> {
    pub successor: EndName<'a>,
    pub predecessor: EndName<'a>,
}

/// One end of a relation: Project ID and Activity ID.
#[derive(Debug, Default, Clone)]
pub(crate) struct EndName<'a> {
    pub project: Option<Cow<'a, str>>,
    pub activity: Option<Cow<'a, str>>,
}

#[derive(Debug)]
pub(crate) struct P6Resource<'a> {
    pub rsrc_id: i32,
    pub name: Option<Cow<'a, str>>,
    pub short_name: Option<Cow<'a, str>>,
    pub email_addr: Option<Cow<'a, str>>,
    pub resource_type: ResourceType,
    pub clndr_id: Option<i32>,
    /// Standard rate per hour, from the most recent rate-table entry.
    pub cost_per_qty: Option<f64>,
    /// Max units per hour as a fraction (1.0 == 100%), from the most
    /// recent rate-table entry.
    pub max_qty_per_hr: Option<f64>,
}

#[derive(Debug, Default)]
pub(crate) struct P6Assignment {
    pub taskrsrc_id: i32,
    pub task_id: i32,
    pub rsrc_id: Option<i32>,
    pub act_start_date: Option<MppDateTime>,
    pub act_end_date: Option<MppDateTime>,
    pub restart_date: Option<MppDateTime>,
    pub reend_date: Option<MppDateTime>,
    pub target_start_date: Option<MppDateTime>,
    pub target_end_date: Option<MppDateTime>,
    /// Unit counts in hours.
    pub remain_qty: Option<f64>,
    pub act_reg_qty: Option<f64>,
    pub act_ot_qty: Option<f64>,
    pub target_cost: Option<f64>,
    pub remain_cost: Option<f64>,
    pub act_reg_cost: Option<f64>,
    pub act_ot_cost: Option<f64>,
    /// Planned units per hour as a fraction (1.0 == 100%).
    pub target_qty_per_hr: Option<f64>,
}

/// Working hours for one day: list of (start, end) second-of-day ranges.
/// `None` end-of-list means non-working.
#[derive(Debug, Default, Clone)]
pub(crate) struct P6CalendarDay {
    /// Explicitly present in the source data. When false the builder
    /// applies the format's default (XER: non-working; PMXML: Mon-Fri
    /// 08:00-16:00 working, weekend non-working), matching MPXJ.
    pub present: bool,
    pub ranges: Vec<(u32, u32)>,
}

#[derive(Debug, Clone)]
pub(crate) struct P6CalendarException {
    pub date: MppDate,
    pub ranges: Vec<(u32, u32)>,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct P6Calendar<'a> {
    pub clndr_id: i32,
    pub name: Option<Cow<'a, str>>,
    pub base_clndr_id: Option<i32>,
    pub is_default: bool,
    /// Days indexed Sunday = 0 through Saturday = 6, matching
    /// [`crate::model::Calendar`].
    pub days: [P6CalendarDay; 7],
    pub exceptions: Vec<P6CalendarException>,
    pub day_hr_cnt: Option<f64>,
    pub week_hr_cnt: Option<f64>,
    pub month_hr_cnt: Option<f64>,
}

/// Duration expressed in hours, the unit P6 stores every duration in.
pub(crate) fn hours(value: f64) -> MppDuration {
    MppDuration {
        value,
        units: TimeUnit::Hours,
    }
}

/// Ported from `RelationTypeHelper.getInstanceFromXer` (the XML names are
/// translated to XER codes by the PMXML parser). MPXJ truncates codes to 5
/// characters before the lookup to tolerate vendor variants like
/// "PR_FS1"; unknown codes default to finish-start.
pub(crate) fn relation_type_from_xer(value: Option<&str>) -> RelationType {
    // `get` returns `None` when the code is shorter than five bytes or the
    // fifth byte is inside a character; neither can match after the cut.
    let code = value.map(|v| v.get(..5).unwrap_or(v));
    match code {
        Some("PR_FF") => RelationType::FinishFinish,
        Some("PR_SS") => RelationType::StartStart,
        Some("PR_SF") => RelationType::StartFinish,
        _ => RelationType::FinishStart,
    }
}

/// Ported from `ConstraintTypeHelper.getInstanceFromXer`. `None` (no
/// constraint) maps to as-soon-as-possible, the model's default.
pub(crate) fn constraint_type_from_xer(value: Option<&str>) -> ConstraintType {
    match value {
        Some("CS_MSO") => ConstraintType::StartOn,
        Some("CS_MSOB") => ConstraintType::StartNoLaterThan,
        Some("CS_MSOA") => ConstraintType::StartNoEarlierThan,
        Some("CS_MEO") => ConstraintType::FinishOn,
        Some("CS_MEOB") => ConstraintType::FinishNoLaterThan,
        Some("CS_MEOA") => ConstraintType::FinishNoEarlierThan,
        Some("CS_ALAP") => ConstraintType::AsLateAsPossible,
        Some("CS_MANDSTART") => ConstraintType::MustStartOn,
        Some("CS_MANDFIN") => ConstraintType::MustFinishOn,
        _ => ConstraintType::AsSoonAsPossible,
    }
}

/// Ported from `ResourceTypeHelper.getInstanceFromXer`, with one deliberate
/// divergence: MPXJ maps `RT_Equip` to its NON_LABOR type, which this
/// crate's model (restricted to MS Project's Work/Material/Cost) doesn't
/// have. Equipment behaves like labor for scheduling purposes (it has a
/// calendar and hourly units), so it maps to `Work` here.
pub(crate) fn resource_type_from_xer(value: Option<&str>) -> ResourceType {
    match value {
        Some("RT_Mat") => ResourceType::Material,
        _ => ResourceType::Work,
    }
}

/// Milestone flag by activity type, ported from the `MILESTONE_MAP` in
/// `TableProjectReader` / `XmlProjectReader`.
pub(crate) fn is_milestone(activity_type: Option<ActivityType>) -> bool {
    matches!(
        activity_type,
        Some(ActivityType::StartMilestone | ActivityType::FinishMilestone)
    )
}

/// Ported from `ActivityTypeHelper.getInstanceFromXer`.
pub(crate) fn activity_type_from_xer(value: Option<&str>) -> Option<ActivityType> {
    match value? {
        "TT_Task" => Some(ActivityType::TaskDependent),
        "TT_Rsrc" => Some(ActivityType::ResourceDependent),
        "TT_LOE" => Some(ActivityType::LevelOfEffort),
        "TT_Mile" => Some(ActivityType::StartMilestone),
        "TT_FinMile" => Some(ActivityType::FinishMilestone),
        "TT_WBS" => Some(ActivityType::WbsSummary),
        _ => None,
    }
}

/// Ported from `PercentCompleteTypeHelper.getInstanceFromXer`.
pub(crate) fn percent_complete_type_from_xer(value: Option<&str>) -> Option<PercentCompleteType> {
    match value? {
        "CP_Drtn" => Some(PercentCompleteType::Duration),
        "CP_Phys" => Some(PercentCompleteType::Physical),
        "CP_Units" => Some(PercentCompleteType::Units),
        _ => None,
    }
}

/// Translate a PMXML percent complete type name to the XER code. Ported
/// from `PercentCompleteTypeHelper`. Its fourth type, "Scope", has no XER
/// code and is left out.
pub(crate) fn percent_complete_type_from_xml(value: &str) -> Option<&'static str> {
    match value {
        "Duration" => Some("CP_Drtn"),
        "Physical" => Some("CP_Phys"),
        "Units" => Some("CP_Units"),
        _ => None,
    }
}

/// Ported from `SchedulingProgressedActivitiesHelper.getInstanceFromXml`.
pub(crate) fn progress_mode_from_xml(value: &str) -> Option<ProgressMode> {
    match value {
        "Retained Logic" => Some(ProgressMode::RetainedLogic),
        "Progress Override" => Some(ProgressMode::ProgressOverride),
        "Actual Dates" => Some(ProgressMode::ActualDates),
        _ => None,
    }
}

/// Ported from `RelationshipLagCalendarHelper.getInstanceFromXer`, which
/// takes any other value as the predecessor's calendar. Oracle's XER data map
/// has the column but not its values.
pub(crate) fn lag_calendar_from_xer(value: &str) -> LagCalendar {
    match value {
        "rcal_Predecessor" => LagCalendar::Predecessor,
        "rcal_Successor" => LagCalendar::Successor,
        "rcal_ProjDefault" => LagCalendar::ProjectDefault,
        "rcal_24Hour" => LagCalendar::TwentyFourHour,
        _ => LagCalendar::Unknown,
    }
}

/// Ported from `RelationshipLagCalendarHelper.getInstanceFromXml`. Oracle's
/// web services reference lists the same four values.
pub(crate) fn lag_calendar_from_xml(value: &str) -> LagCalendar {
    match value {
        "Predecessor Activity Calendar" => LagCalendar::Predecessor,
        "Successor Activity Calendar" => LagCalendar::Successor,
        "Project Default Calendar" => LagCalendar::ProjectDefault,
        "24 Hour Calendar" => LagCalendar::TwentyFourHour,
        _ => LagCalendar::Unknown,
    }
}

/// The yes or no of `sched_lag_early_start_flag` in XER and
/// `StartToStartLagCalculationType` in PMXML. Yes is from the early start:
/// the XER column says so, and MPXJ reads both as
/// `ComputeStartToStartLagFromEarlyStart`. Oracle's documentation calls the
/// PMXML field a boolean without saying which way round it is. The MPXJ test
/// data has four projects in both formats, all with `Y` and `1`.
pub(crate) fn start_to_start_lag_from(value: &str) -> StartToStartLagFrom {
    match value {
        "Y" | "1" | "true" => StartToStartLagFrom::EarlyStart,
        "N" | "0" | "false" => StartToStartLagFrom::ActualStart,
        _ => StartToStartLagFrom::Unknown,
    }
}

/// What [`crate::model::Project::unread`] calls an activity's expected finish,
/// suspend and resume dates, in that order.
pub(crate) const UNREAD_DATES: [&str; 3] =
    ["expected finish dates", "suspend dates", "resume dates"];

/// Translate a PMXML activity type name to the XER code used throughout
/// this module. Ported from `ActivityTypeHelper`, which also takes "0" for
/// a task dependent activity.
pub(crate) fn activity_type_from_xml(value: &str) -> Option<&'static str> {
    match value {
        "Task Dependent" | "0" => Some("TT_Task"),
        "Resource Dependent" => Some("TT_Rsrc"),
        "Level of Effort" => Some("TT_LOE"),
        "Start Milestone" => Some("TT_Mile"),
        "Finish Milestone" => Some("TT_FinMile"),
        "WBS Summary" => Some("TT_WBS"),
        _ => None,
    }
}

/// Translate a PMXML relationship type name to the XER code. Ported from
/// `RelationTypeHelper`.
pub(crate) fn relation_type_from_xml(value: &str) -> Option<&'static str> {
    match value {
        "Finish to Start" => Some("PR_FS"),
        "Finish to Finish" => Some("PR_FF"),
        "Start to Start" => Some("PR_SS"),
        "Start to Finish" => Some("PR_SF"),
        _ => None,
    }
}

/// Translate a PMXML constraint type name to the XER code. Ported from
/// `ConstraintTypeHelper`'s XML map.
pub(crate) fn constraint_type_from_xml(value: &str) -> Option<&'static str> {
    match value {
        "Start On" => Some("CS_MSO"),
        "Start On or Before" => Some("CS_MSOB"),
        "Start On or After" => Some("CS_MSOA"),
        "Finish On" => Some("CS_MEO"),
        "Finish On or Before" => Some("CS_MEOB"),
        "Finish On or After" => Some("CS_MEOA"),
        "As Late As Possible" => Some("CS_ALAP"),
        "Mandatory Start" => Some("CS_MANDSTART"),
        "Mandatory Finish" => Some("CS_MANDFIN"),
        _ => None,
    }
}

/// Translate a PMXML resource type name to the XER code. Ported from
/// `ResourceTypeHelper`'s XML map.
pub(crate) fn resource_type_from_xml(value: &str) -> Option<&'static str> {
    match value {
        "Labor" => Some("RT_Labor"),
        "Material" => Some("RT_Mat"),
        "Nonlabor" => Some("RT_Equip"),
        _ => None,
    }
}

/// Parse a P6 timestamp. Accepts the XER form (`2023-04-17 08:00`, with
/// optional seconds and `.` accepted in place of `:`, per MPXJ's pattern
/// `yyyy-M-dd[ HH[:][.]mm[[:][.]ss]]`) and the PMXML ISO form
/// (`2023-04-17T08:00:00`).
pub(crate) fn parse_datetime(text: &str) -> Option<MppDateTime> {
    parse_plain_datetime(text.as_bytes()).or_else(|| parse_any_datetime(text))
}

/// The form P6 writes in XER, `2023-04-17 08:00`, without the searches the
/// other forms need. `None` for any other text, valid or not.
fn parse_plain_datetime(text: &[u8]) -> Option<MppDateTime> {
    let &[y1, y2, y3, y4, b'-', m1, m2, b'-', d1, d2, b' ', h1, h2, b':', n1, n2] = text else {
        return None;
    };
    let two_digits = |tens: u8, ones: u8| {
        let (tens, ones) = (tens.wrapping_sub(b'0'), ones.wrapping_sub(b'0'));
        (tens < 10 && ones < 10).then(|| tens * 10 + ones)
    };
    let year = i32::from(two_digits(y1, y2)?) * 100 + i32::from(two_digits(y3, y4)?);
    let (month, day) = (two_digits(m1, m2)?, two_digits(d1, d2)?);
    let (hour, minute) = (two_digits(h1, h2)?, two_digits(n1, n2)?);
    let date = MppDate::new(year, month, day);
    let valid = date_in_range(date)
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hour < 24
        && minute < 60;
    valid.then_some(MppDateTime {
        date,
        seconds_since_midnight: u32::from(hour) * 3600 + u32::from(minute) * 60,
    })
}

fn parse_any_datetime(text: &str) -> Option<MppDateTime> {
    let text = text.trim();
    let (date_part, time_part) = match text.find([' ', 'T']) {
        Some(idx) => (&text[..idx], Some(&text[idx + 1..])),
        None => (text, None),
    };

    let date = parse_date(date_part)?;
    let seconds = match time_part {
        Some(t) if !t.is_empty() => parse_time_of_day_24h(t)?,
        _ => 0,
    };
    Some(MppDateTime {
        date,
        seconds_since_midnight: seconds,
    })
}

/// Years a P6 date may fall in. A date outside them is treated as missing,
/// like any other unreadable date.
pub(crate) const YEAR_RANGE: std::ops::RangeInclusive<i32> = 1000..=9999;

/// Whether `date` falls in [`YEAR_RANGE`].
pub(crate) fn date_in_range(date: MppDate) -> bool {
    YEAR_RANGE.contains(&date.year)
}

/// Parse a `YYYY-M-D` date. `None` if malformed or outside [`YEAR_RANGE`].
pub(crate) fn parse_date(text: &str) -> Option<MppDate> {
    let mut parts = text.trim().split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u8 = parts.next()?.parse().ok()?;
    let day: u8 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let date = MppDate::new(year, month, day);
    date_in_range(date).then_some(date)
}

/// Parse `HH:MM`, `HH.MM`, `HH:MM:SS` into seconds since midnight.
fn parse_time_of_day_24h(text: &str) -> Option<u32> {
    let mut parts = text.trim().split([':', '.']);
    let hour: u32 = parts.next()?.parse().ok()?;
    let minute: u32 = parts.next()?.parse().ok()?;
    let second: u32 = match parts.next() {
        Some(s) => s.parse().ok()?,
        None => 0,
    };
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some(hour * 3600 + minute * 60 + second)
}

/// Parse a calendar working-hours time: 24-hour `H:mm` when there is no
/// AM/PM suffix, 12-hour `h:mm a` when there is. Ported from
/// `TableContextReader`'s twin formatters.
pub(crate) fn parse_calendar_time(text: &str) -> Option<u32> {
    let text = text.trim();
    if let Some(idx) = text.find(' ') {
        let (time, suffix) = text.split_at(idx);
        let seconds = parse_time_of_day_24h(time)?;
        let hour = seconds / 3600;
        let rest = seconds % 3600;
        match suffix.trim().to_ascii_uppercase().as_str() {
            "AM" => {
                let hour = if hour == 12 { 0 } else { hour };
                if hour > 11 {
                    return None;
                }
                Some(hour * 3600 + rest)
            }
            "PM" => {
                let hour = if hour == 12 { 12 } else { hour + 12 };
                if hour > 23 {
                    return None;
                }
                Some(hour * 3600 + rest)
            }
            _ => None,
        }
    } else {
        parse_time_of_day_24h(text)
    }
}

/// Epoch for XER calendar exception dates (`d` attribute): days since
/// 1899-12-30, matching `TableContextReader.EXCEPTION_EPOCH`.
pub(crate) const EXCEPTION_EPOCH: MppDate = MppDate::new(1899, 12, 30);

/// Maps colliding unique IDs into fresh ones. P6 keeps WBS IDs and
/// activity IDs in separate namespaces, but the MPP model puts both kinds
/// of row in one task list, so a collision must remap the activity to a
/// new ID: one above the highest ID seen so far or, once `i32::MAX` is in
/// use, the lowest free positive ID, which is how MPXJ's `ClashMap` always
/// chooses. Ported from that class.
#[derive(Debug, Default)]
pub(crate) struct ClashMap {
    used: IdSet,
    remapped: IdMap<i32>,
    /// One above the highest ID used; wider than an ID so it cannot
    /// overflow.
    next: i64,
    /// Every positive ID up to this one is in use.
    low: i32,
}

impl ClashMap {
    /// With room for `ids` IDs.
    pub fn with_capacity(ids: usize) -> Self {
        ClashMap {
            used: id_set(ids),
            ..ClashMap::default()
        }
    }

    /// Register `id`, remapping it if already taken. Returns the ID to use.
    pub fn add(&mut self, id: i32) -> i32 {
        if self.used.insert(id) {
            self.next = self.next.max(i64::from(id) + 1);
            id
        } else {
            let fresh = self.fresh();
            self.used.insert(fresh);
            self.remapped.insert(id, fresh);
            fresh
        }
    }

    /// An ID not in use. Only an input with every positive ID in use, far
    /// more rows than fit in memory, could exhaust them.
    fn fresh(&mut self) -> i32 {
        if let Ok(id) = i32::try_from(self.next) {
            self.next += 1;
            return id;
        }
        loop {
            self.low = self.low.saturating_add(1);
            if self.low == i32::MAX || !self.used.contains(&self.low) {
                return self.low;
            }
        }
    }

    /// Resolve a foreign-key reference to a possibly remapped ID.
    #[cfg(test)]
    pub fn get(&self, id: i32) -> i32 {
        self.remapped.get(&id).copied().unwrap_or(id)
    }
}

/// The most recent rate-table entry per resource: (start date, rate per
/// hour, max units per hour).
pub(crate) type LatestRates = IdMap<(Option<MppDateTime>, Option<f64>, Option<f64>)>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xer_datetimes() {
        let dt = parse_datetime("2023-04-17 08:30").unwrap();
        assert_eq!(dt.to_string(), "2023-04-17T08:30:00");
        let dt = parse_datetime("2023-4-7 08:30:15").unwrap();
        assert_eq!(dt.to_string(), "2023-04-07T08:30:15");
        // Date only.
        let dt = parse_datetime("2023-04-17").unwrap();
        assert_eq!(dt.to_string(), "2023-04-17T00:00:00");
    }

    #[test]
    fn plain_datetimes_parse_the_same_either_way() {
        for text in [
            "2023-04-17 08:30",
            "0999-04-17 08:30",
            "1000-12-31 23:59",
            "2023-00-17 08:30",
            "2023-13-17 08:30",
            "2023-02-31 08:30",
            "2023-04-00 08:30",
            "2023-04-32 08:30",
            "2023-04-17 24:00",
            "2023-04-17 08:60",
            "2023-04-1/ 08:30",
            "2023-04-17 :8:30",
            "2023-04-17 +8:30",
            "2023-04-17T08:30",
            "2023-04-17 08.30",
        ] {
            assert_eq!(parse_datetime(text), parse_any_datetime(text), "{text}");
        }
        assert!(parse_plain_datetime(b"2023-04-17 08:30").is_some());
    }

    #[test]
    fn parses_pmxml_iso_datetimes() {
        let dt = parse_datetime("2023-04-17T08:00:00").unwrap();
        assert_eq!(dt.to_string(), "2023-04-17T08:00:00");
    }

    #[test]
    fn rejects_garbage_datetimes() {
        assert!(parse_datetime("").is_none());
        assert!(parse_datetime("not a date").is_none());
        assert!(parse_datetime("2023-13-01").is_none());
        assert!(parse_datetime("2023-04-17 25:00").is_none());
    }

    #[test]
    fn parses_calendar_times_in_both_conventions() {
        assert_eq!(parse_calendar_time("8:00"), Some(8 * 3600));
        assert_eq!(parse_calendar_time("16:30"), Some(16 * 3600 + 1800));
        assert_eq!(parse_calendar_time("8:00 AM"), Some(8 * 3600));
        assert_eq!(parse_calendar_time("4:00 PM"), Some(16 * 3600));
        assert_eq!(parse_calendar_time("12:00 AM"), Some(0));
        assert_eq!(parse_calendar_time("12:00 PM"), Some(12 * 3600));
        assert_eq!(parse_calendar_time("nope"), None);
    }

    #[test]
    fn relation_type_defaults_and_truncates() {
        assert_eq!(relation_type_from_xer(None), RelationType::FinishStart);
        assert_eq!(
            relation_type_from_xer(Some("PR_SS")),
            RelationType::StartStart
        );
        // MPXJ truncates over-long codes to five characters.
        assert_eq!(
            relation_type_from_xer(Some("PR_FF1")),
            RelationType::FinishFinish
        );
        // A code whose fifth byte is inside a character matches nothing.
        for code in [
            "PR_F\u{e9}",
            "PR_S\u{20ac}",
            "PR\u{1f600}FF",
            "\u{e9}\u{e9}\u{e9}",
        ] {
            assert_eq!(
                relation_type_from_xer(Some(code)),
                RelationType::FinishStart
            );
        }
        assert_eq!(
            relation_type_from_xer(Some("PR_SF\u{e9}")),
            RelationType::StartFinish
        );
        assert_eq!(
            relation_type_from_xer(Some("bogus")),
            RelationType::FinishStart
        );
    }

    #[test]
    fn constraint_type_covers_all_xer_codes() {
        assert_eq!(
            constraint_type_from_xer(Some("CS_MANDSTART")),
            ConstraintType::MustStartOn
        );
        assert_eq!(
            constraint_type_from_xer(None),
            ConstraintType::AsSoonAsPossible
        );
    }

    #[test]
    fn milestone_map_matches_mpxj() {
        assert!(is_milestone(activity_type_from_xer(Some("TT_Mile"))));
        assert!(is_milestone(activity_type_from_xer(Some("TT_FinMile"))));
        assert!(!is_milestone(activity_type_from_xer(Some("TT_Task"))));
        assert!(!is_milestone(None));
    }

    #[test]
    fn clash_map_remaps_second_use_of_an_id() {
        let mut map = ClashMap::default();
        assert_eq!(map.add(100), 100);
        assert_eq!(map.add(200), 200);
        // 100 is taken (a WBS row used it): the activity gets a fresh ID
        // above the highest seen so far, and lookups follow it there.
        let remapped = map.add(100);
        assert_eq!(remapped, 201);
        assert_eq!(map.get(100), 201);
        assert_eq!(map.get(200), 200);
    }

    #[test]
    fn clash_map_handles_the_highest_id() {
        let mut map = ClashMap::default();
        for id in [i32::MAX, 1, 3, -5] {
            assert_eq!(map.add(id), id);
        }
        // Nothing is free above i32::MAX, so the lowest free IDs are used.
        assert_eq!(map.add(i32::MAX), 2);
        assert_eq!(map.add(3), 4);
        assert_eq!(map.add(1), 5);

        // The last ID above the highest one is used before those.
        let mut map = ClashMap::default();
        assert_eq!(map.add(i32::MAX - 1), i32::MAX - 1);
        assert_eq!(map.add(i32::MAX - 1), i32::MAX);
        assert_eq!(map.add(i32::MAX - 1), 1);
    }

    #[test]
    fn xml_name_translations() {
        assert_eq!(activity_type_from_xml("Start Milestone"), Some("TT_Mile"));
        assert_eq!(relation_type_from_xml("Start to Start"), Some("PR_SS"));
        assert_eq!(
            constraint_type_from_xml("Mandatory Finish"),
            Some("CS_MANDFIN")
        );
        assert_eq!(resource_type_from_xml("Nonlabor"), Some("RT_Equip"));
        assert_eq!(resource_type_from_xml("???"), None);
    }
}
