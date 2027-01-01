//! Owned representation of an MPP14 project. Field selection and semantics
//! follow MPXJ's `ProjectFile` object model, but the shapes here are
//! zaf-mpp's own: `Option` instead of null sentinels, no field-number
//! getters, plain enums instead of MPXJ's `FieldType` maps.

use serde::Serialize;

use crate::util::{MppDate, MppDateTime, MppDuration};

/// A fully parsed MPP14 project: properties, calendars, tasks, resources,
/// and assignments. Returned by [`crate::read_mpp`] and
/// [`crate::read_mpp_bytes`].
#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub properties: ProjectProperties,
    pub calendars: Vec<Calendar>,
    pub tasks: Vec<Task>,
    pub resources: Vec<Resource>,
    pub assignments: Vec<Assignment>,
    /// Projects in the file other than the one read (P6 only).
    pub other_projects: Vec<OtherProject>,
    /// Links between a task and an activity in another project (P6 only).
    /// They are not in [`Task::predecessors`].
    pub external_links: Vec<ExternalLink>,
    /// What the reader saw in the file and does not read, where it can be
    /// counted. Counts cover the whole file, not one project, and only the
    /// kinds found are listed.
    ///
    /// P6 expected finish, suspend and resume dates are counted because they
    /// are not given on the task, although suspend and resume dates are used
    /// to work out [`Task::actual_duration`].
    pub unread: Vec<Unread>,
}

/// A project in the file that was not read. See [`Project::other_projects`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OtherProject {
    /// The P6 Project ID, a short code.
    pub id: Option<String>,
    pub name: Option<String>,
    /// How many of its activities are in the file.
    pub activities: usize,
}

/// A link to or from another project. See [`Project::external_links`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExternalLink {
    /// The task in this project.
    pub task_unique_id: i32,
    pub direction: ExternalDirection,
    /// The other project's Project ID, if the file gives it.
    pub other_project: Option<String>,
    /// The other activity's Activity ID, if the file gives it.
    pub other_activity: Option<String>,
    pub link_type: RelationType,
    pub lag: MppDuration,
}

/// What the other activity of an [`ExternalLink`] is to the task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ExternalDirection {
    Predecessor,
    Successor,
}

/// Something the file has and the reader leaves out. See [`Project::unread`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unread {
    /// Plain words, for example "user field values".
    pub what: String,
    pub count: usize,
}

/// Project-level settings. Ported from `ProjectPropertiesReader`, restricted
/// to the fields actually stored in the MPP14 `Props` block (see
/// `container::props`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct ProjectProperties {
    pub guid: Option<[u8; 16]>,
    pub start_date: Option<MppDateTime>,
    pub finish_date: Option<MppDateTime>,
    pub status_date: Option<MppDateTime>,
    pub default_start_time_seconds: Option<u32>,
    pub default_end_time_seconds: Option<u32>,
    pub minutes_per_day: i32,
    pub minutes_per_week: i32,
    pub days_per_month: i32,
    pub currency_symbol: Option<String>,
    pub currency_code: Option<String>,
    pub currency_digits: i32,
    pub week_start_day: i32,
    pub default_calendar_name: Option<String>,
    pub honor_constraints: bool,
    /// The project title as set in the Project Information dialog. MS
    /// Project also writes this to the OLE `SummaryInformation` property
    /// set; zaf-mpp reads only the `Props` copy (see
    /// `reader::mpp14::props_key::TITLE`), which is present whenever the
    /// title has been set through the Project Information dialog.
    pub title: Option<String>,
    /// Below this amount of total slack, a task counts as critical. Stored
    /// directly in days (Microsoft Project's default is 0).
    pub critical_slack_limit_days: i32,
    /// Application version detected from the `\1CompObj` stream, e.g. 14.
    pub application_version: Option<u32>,
    /// The project's "must finish by" date (P6 only).
    pub must_finish_by: Option<MppDateTime>,
    /// Where [`Task::baseline`] comes from. `None` if no task has one.
    pub baseline_source: Option<BaselineSource>,
    /// How P6 schedules progress made out of sequence (P6 only, `None` if
    /// the file does not say).
    pub progress_mode: Option<ProgressMode>,
    /// The calendar P6 measures the lag of every relationship on (P6 only,
    /// `None` if the file does not say). Oracle's help gives the successor's
    /// calendar as the one used when none was chosen.
    pub lag_calendar: Option<LagCalendar>,
    /// What P6 counts the lag of a start-to-start relationship from when the
    /// predecessor started out of sequence (P6 only, `None` if the file does
    /// not say). P6 does not use it with [`ProgressMode::ActualDates`].
    pub start_to_start_lag_from: Option<StartToStartLagFrom>,
}

/// What [`Task::baseline`] holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BaselineSource {
    /// The activities' own planned dates: the P6 file has no baseline for
    /// this project. They are not an agreed baseline, and can move each time
    /// the project is scheduled.
    PlannedDates,
    /// The project's current baseline project, from a P6 XML file.
    BaselineProject,
    /// The baseline saved in a Microsoft Project file.
    Baseline,
}

/// P6's option for activities that progress out of sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ProgressMode {
    RetainedLogic,
    ProgressOverride,
    ActualDates,
}

/// P6's option "Calendar for scheduling relationship lag".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum LagCalendar {
    Predecessor,
    Successor,
    /// The project's default calendar.
    ProjectDefault,
    /// Every hour of every day.
    TwentyFourHour,
    /// The file has a value this crate does not know.
    Unknown,
}

/// P6's option "Calculate start-to-start lag from".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum StartToStartLagFrom {
    /// Lag runs with the time since the predecessor's actual start, whatever
    /// work was done on it.
    ActualStart,
    /// What is left of the lag is counted from the predecessor's early start.
    EarlyStart,
    /// The file has a value this crate does not know.
    Unknown,
}

/// P6 activity type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ActivityType {
    TaskDependent,
    ResourceDependent,
    LevelOfEffort,
    StartMilestone,
    FinishMilestone,
    WbsSummary,
}

/// What a P6 activity's percent complete is measured by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum PercentCompleteType {
    Duration,
    Physical,
    Units,
}

/// Task scheduling mode: whether MS Project auto-schedules dates and
/// duration, or the user has pinned them manually.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum TaskMode {
    AutoScheduled,
    ManuallyScheduled,
}

/// Task constraint type. Ordinal values match MPXJ's `ConstraintType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ConstraintType {
    AsSoonAsPossible,
    AsLateAsPossible,
    MustStartOn,
    MustFinishOn,
    StartNoEarlierThan,
    StartNoLaterThan,
    FinishNoEarlierThan,
    FinishNoLaterThan,
    StartOn,
    FinishOn,
}

impl ConstraintType {
    pub(crate) fn from_mpp(value: i32) -> ConstraintType {
        match value {
            1 => ConstraintType::AsLateAsPossible,
            2 => ConstraintType::MustStartOn,
            3 => ConstraintType::MustFinishOn,
            4 => ConstraintType::StartNoEarlierThan,
            5 => ConstraintType::StartNoLaterThan,
            6 => ConstraintType::FinishNoEarlierThan,
            7 => ConstraintType::FinishNoLaterThan,
            8 => ConstraintType::StartOn,
            9 => ConstraintType::FinishOn,
            _ => ConstraintType::AsSoonAsPossible,
        }
    }
}

/// Values for baseline 0 (the primary baseline). Baselines 1-10 use
/// [`Task::baselines`].
#[derive(Debug, Clone, Default, Serialize)]
pub struct Baseline {
    pub start: Option<MppDateTime>,
    pub finish: Option<MppDateTime>,
    pub duration: Option<MppDuration>,
    pub work: Option<MppDuration>,
    pub cost: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Task {
    pub unique_id: i32,
    pub id: i32,
    pub name: Option<String>,
    pub outline_level: i32,
    pub parent_task_unique_id: Option<i32>,
    pub wbs: Option<String>,
    /// The P6 Activity ID, such as "A1010". `None` for MPP and WBS rows.
    pub activity_id: Option<String>,
    /// `None` for MPP, WBS rows and types this crate does not know.
    pub activity_type: Option<ActivityType>,
    /// False for a task made inactive in Microsoft Project. Always true for
    /// P6, which has no such setting.
    pub active: bool,

    pub start: Option<MppDateTime>,
    pub finish: Option<MppDateTime>,
    pub actual_start: Option<MppDateTime>,
    pub actual_finish: Option<MppDateTime>,
    pub duration: Option<MppDuration>,
    pub actual_duration: Option<MppDuration>,
    pub work: Option<MppDuration>,
    pub actual_work: Option<MppDuration>,
    /// Percent complete as the scheduling application shows it. For a P6
    /// activity that is the percentage its
    /// [`percent_complete_type`](Task::percent_complete_type) chooses. By
    /// units, an activity without actual units is at 0% even when it has
    /// finished; use `actual_finish` to tell.
    ///
    /// A P6 WBS row has its duration percent complete, in whole percent, as
    /// Oracle's P6 data dictionary defines it: planned less remaining
    /// duration, over planned duration. Those are the working time from the
    /// earliest planned start to the latest planned finish below it, and from
    /// the earliest remaining start to the latest remaining finish. It is not
    /// an average of the activities. The planned dates are the project's
    /// current ones, not its baseline's, which Oracle's web services page
    /// words differently. The row is at 0 when at least as much time remains
    /// as was planned, and, unlike in P6's formula, until an activity has
    /// started; and it is below 100 until every activity has finished.
    pub percent_complete: f64,
    /// Planned duration of a P6 activity, which P6 Professional calls original
    /// duration. It does not change as work goes on, where
    /// [`duration`](Task::duration) becomes the duration at completion.
    /// `None` for MPP and for P6 WBS rows.
    pub planned_duration: Option<MppDuration>,
    /// Remaining duration as the file gives it. `None` for P6 WBS rows.
    pub remaining_duration: Option<MppDuration>,
    /// P6 activities only.
    pub percent_complete_type: Option<PercentCompleteType>,
    /// Physical percent complete, 0 to 100, where the file has it.
    pub physical_percent_complete: Option<f64>,

    /// Earliest possible start date given dependencies and constraints, as
    /// computed by MS Project's own scheduler and stored in the file (not
    /// recomputed by zaf-mpp).
    pub early_start: Option<MppDateTime>,
    pub early_finish: Option<MppDateTime>,
    pub late_start: Option<MppDateTime>,
    pub late_finish: Option<MppDateTime>,
    pub free_slack: Option<MppDuration>,
    pub start_slack: Option<MppDuration>,
    pub finish_slack: Option<MppDuration>,
    /// The lesser of `start_slack` and `finish_slack`, or `finish_slack`
    /// alone once the task has actually started. Ported from
    /// `MicrosoftSlackCalculator.calculateTotalSlack`.
    pub total_slack: Option<MppDuration>,
    /// True if the task has no room to slip without delaying the project
    /// finish. Ported from `Task.calculateCritical`; see that method for
    /// the full rule this is a close approximation of.
    pub critical: bool,

    pub milestone: bool,
    /// True once this task's children have been linked up during reading;
    /// a task with children is a "summary" task.
    pub summary: bool,
    pub task_mode: TaskMode,
    pub constraint_type: ConstraintType,
    pub constraint_date: Option<MppDateTime>,
    /// P6's secondary constraint. `None` if the activity has none.
    pub secondary_constraint_type: Option<ConstraintType>,
    pub secondary_constraint_date: Option<MppDateTime>,
    /// What is left of a P6 activity's lost links: P6 sets these dates when
    /// an activity is imported without the other project it has relationships
    /// with. They stand in for a predecessor there (early start) and a
    /// successor there (late finish). `None` for MPP and for P6 WBS rows.
    pub external_early_start: Option<MppDateTime>,
    pub external_late_finish: Option<MppDateTime>,
    /// Microsoft Project's deadline, which does not move the task.
    pub deadline: Option<MppDateTime>,

    pub calendar_unique_id: Option<i32>,
    /// Minutes in a day, week and month on the calendar the task runs on.
    /// All three are set if any of them differs from the project's own
    /// count, and then they are what P6 uses to show this activity's hours
    /// in days, weeks or months. `None` means use the project's. Always
    /// `None` for MPP, which has one setting for the whole file.
    ///
    /// P6 can be set to use the same hours for every calendar. A PMXML file
    /// says so, and these are then `None`. An XER file does not say, so they
    /// can be set although P6 there shows the project's own.
    pub minutes_per_day: Option<i32>,
    pub minutes_per_week: Option<i32>,
    pub minutes_per_month: Option<i32>,
    pub cost: Option<f64>,
    pub actual_cost: Option<f64>,
    /// Plain-text notes with RTF formatting stripped; see `crate::rtf`.
    pub notes: Option<String>,

    pub predecessors: Vec<Relation>,

    /// Baseline 0 (the primary baseline).
    pub baseline: Baseline,
    /// Baselines 1 through 10, indexed 0..=9.
    pub baselines: [Baseline; 10],

    /// The task's custom fields that have a value (MPP14 only; empty for
    /// P6), in Project's field order: Text1-30, Start1-10, Finish1-10,
    /// Number1-20, Date1-10, Duration1-10, Cost1-10, Flag1-20, Outline
    /// Code1-10. A flag appears only when it is set.
    pub custom_fields: Vec<CustomField>,
}

/// One custom field value on a task, such as Text1 or Outline Code3.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CustomField {
    /// The field's name as Project names it: "Text1", "Outline Code3".
    pub field: String,
    /// The name the user gave the field in Customize Fields, if any.
    pub alias: Option<String>,
    pub value: CustomFieldValue,
}

/// A custom field value. Serialises as `{"type": "...", "value": ...}`.
///
/// A Start, Finish, Date or Duration field can hold text instead of its
/// usual type (Project allows text in these fields); it is then a
/// [`CustomFieldValue::Text`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum CustomFieldValue {
    Text(String),
    Number(f64),
    Date(MppDateTime),
    /// Scaled like the task's own durations (see
    /// [`crate::util::duration_from_raw`]), in the units of the field's
    /// companion units field.
    Duration(MppDuration),
    /// In currency units (stored in hundredths).
    Cost(f64),
    /// Always `true`: an unset flag is left out.
    Flag(bool),
    /// The value's full path, levels joined with ".", e.g. "OC1A.OC1B".
    OutlineCode(String),
}

/// Task dependency type. Ordinal values match MPXJ's `RelationType`
/// (0 = FF, 1 = FS, 2 = SF, 3 = SS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum RelationType {
    FinishFinish,
    FinishStart,
    StartFinish,
    StartStart,
}

impl RelationType {
    pub(crate) fn from_mpp(value: i32) -> RelationType {
        match value {
            0 => RelationType::FinishFinish,
            2 => RelationType::StartFinish,
            3 => RelationType::StartStart,
            _ => RelationType::FinishStart,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Relation {
    pub unique_id: i32,
    pub predecessor_task_unique_id: i32,
    pub successor_task_unique_id: i32,
    pub relation_type: RelationType,
    pub lag: MppDuration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ResourceType {
    Work,
    Material,
    Cost,
}

#[derive(Debug, Clone, Serialize)]
pub struct Resource {
    pub unique_id: i32,
    pub id: i32,
    pub name: Option<String>,
    pub initials: Option<String>,
    pub group: Option<String>,
    pub email_address: Option<String>,
    pub resource_type: ResourceType,
    pub standard_rate_per_hour: f64,
    pub overtime_rate_per_hour: f64,
    pub max_units: f64,
    pub cost: Option<f64>,
    pub work: Option<MppDuration>,
    pub calendar_unique_id: Option<i32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Assignment {
    pub unique_id: i32,
    pub task_unique_id: i32,
    pub resource_unique_id: Option<i32>,
    pub start: Option<MppDateTime>,
    pub finish: Option<MppDateTime>,
    pub work: Option<MppDuration>,
    pub actual_work: Option<MppDuration>,
    pub units: f64,
    pub cost: Option<f64>,
    pub actual_cost: Option<f64>,
}

/// A single working-time range within a day, in seconds since midnight.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct TimeRange {
    pub start_seconds: u32,
    pub end_seconds: u32,
}

/// Working hours for one day of the week. `None` means the calendar has no
/// override for this day and the parent (base) calendar's day applies.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DayHours {
    pub working: bool,
    pub ranges: Vec<TimeRange>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CalendarException {
    pub from_date: Option<MppDate>,
    pub to_date: Option<MppDate>,
    pub working: bool,
    pub ranges: Vec<TimeRange>,
    pub name: Option<String>,
}

/// Working time calendar. Days are indexed Sunday = 0 through Saturday = 6,
/// matching MPXJ's day-of-week ordering for MPP calendar blocks.
#[derive(Debug, Clone, Serialize)]
pub struct Calendar {
    pub unique_id: i32,
    pub name: Option<String>,
    pub base_calendar_unique_id: Option<i32>,
    /// Always exactly 7 entries, Sunday first. A `Vec` rather than a fixed
    /// array so the type mirrors cleanly across an FRB bridge (fixed-size
    /// arrays of `Option<T>` are not well supported by flutter_rust_bridge
    /// 2.11's codegen).
    pub days: Vec<Option<DayHours>>,
    pub exceptions: Vec<CalendarException>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constraint_type_from_mpp_covers_every_stored_value() {
        assert_eq!(
            ConstraintType::from_mpp(0),
            ConstraintType::AsSoonAsPossible
        );
        assert_eq!(
            ConstraintType::from_mpp(1),
            ConstraintType::AsLateAsPossible
        );
        assert_eq!(ConstraintType::from_mpp(2), ConstraintType::MustStartOn);
        assert_eq!(ConstraintType::from_mpp(3), ConstraintType::MustFinishOn);
        assert_eq!(
            ConstraintType::from_mpp(4),
            ConstraintType::StartNoEarlierThan
        );
        assert_eq!(
            ConstraintType::from_mpp(5),
            ConstraintType::StartNoLaterThan
        );
        assert_eq!(
            ConstraintType::from_mpp(6),
            ConstraintType::FinishNoEarlierThan
        );
        assert_eq!(
            ConstraintType::from_mpp(7),
            ConstraintType::FinishNoLaterThan
        );
        assert_eq!(ConstraintType::from_mpp(8), ConstraintType::StartOn);
        assert_eq!(ConstraintType::from_mpp(9), ConstraintType::FinishOn);
    }

    #[test]
    fn constraint_type_from_mpp_defaults_to_asap_for_unknown_values() {
        assert_eq!(
            ConstraintType::from_mpp(10),
            ConstraintType::AsSoonAsPossible
        );
        assert_eq!(
            ConstraintType::from_mpp(-1),
            ConstraintType::AsSoonAsPossible
        );
        assert_eq!(
            ConstraintType::from_mpp(9999),
            ConstraintType::AsSoonAsPossible
        );
    }

    #[test]
    fn relation_type_from_mpp_covers_every_stored_value() {
        assert_eq!(RelationType::from_mpp(0), RelationType::FinishFinish);
        assert_eq!(RelationType::from_mpp(1), RelationType::FinishStart);
        assert_eq!(RelationType::from_mpp(2), RelationType::StartFinish);
        assert_eq!(RelationType::from_mpp(3), RelationType::StartStart);
    }

    #[test]
    fn relation_type_from_mpp_defaults_to_finish_start_for_unknown_values() {
        assert_eq!(RelationType::from_mpp(4), RelationType::FinishStart);
        assert_eq!(RelationType::from_mpp(-1), RelationType::FinishStart);
    }
}
