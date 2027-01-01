//! Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
//! version 2.1 or later.
//!
//! What P6 says about an activity and its project beyond dates: percent
//! complete by type, durations, second constraint, calendar, baseline
//! project, and links to other projects. The files are written here, in the
//! layouts Oracle's XER data map and MPXJ's P6 schema classes give.

use zaf_mpp::model::{
    ActivityType, BaselineSource, ConstraintType, ExternalDirection, LagCalendar,
    PercentCompleteType, ProgressMode, RelationType, StartToStartLagFrom, Task,
};
use zaf_mpp::Project;

/// An XER table from `column=value` rows. Columns come from the first row.
fn table(name: &str, rows: &[&str]) -> String {
    let cells = |row: &str| -> Vec<(String, String)> {
        row.split('|')
            .map(|cell| cell.split_once('=').expect("column=value"))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    let mut columns: Vec<String> = Vec::new();
    for row in rows {
        for (column, _) in cells(row) {
            if !columns.contains(&column) {
                columns.push(column);
            }
        }
    }
    let mut out = format!("%T\t{name}\r\n%F\t{}\r\n", columns.join("\t"));
    for row in rows {
        let cells = cells(row);
        let value = |column: &String| {
            let cell = cells.iter().find(|(k, _)| k == column);
            cell.map_or("", |(_, v)| v.as_str()).to_string()
        };
        let values: Vec<String> = columns.iter().map(value).collect();
        out.push_str(&format!("%R\t{}\r\n", values.join("\t")));
    }
    out
}

/// A CALENDAR row, with `#` for the `|` in its data.
/// Working days `first` to `last` (1 is Sunday), `from` to `to`.
fn calendar_row(id: i32, days: std::ops::RangeInclusive<i32>, from: &str, to: &str) -> String {
    let days: String = days
        .map(|d| format!("(0##{d}()((0##0(s#{from}#f#{to})())))"))
        .collect();
    format!(
        "clndr_id={id}|clndr_name=C{id}|clndr_data=(0##CalendarData()((0##DaysOfWeek()({days}))))"
    )
}

fn sample(options: &str) -> String {
    let calendars = [
        calendar_row(500, 2..=6, "08:00", "16:00")
            + "|default_flag=Y|day_hr_cnt=8|week_hr_cnt=40|month_hr_cnt=172",
        calendar_row(501, 2..=7, "06:00", "16:00")
            + "|default_flag=N|day_hr_cnt=10|week_hr_cnt=60|month_hr_cnt=260",
        // No hours per period: they come from the week.
        calendar_row(502, 2..=6, "06:00", "18:00") + "|default_flag=N",
    ];
    let calendars: Vec<&str> = calendars.iter().map(String::as_str).collect();
    let mut xer = String::from("ERMHDR\t19.12\t2023-04-17\tProject\ta\tb\tc\td\tUSD\r\n");
    xer += &table("CALENDAR", &calendars).replace('#', "|");
    xer += &table(
        "PROJECT",
        &[
            "proj_id=100|proj_short_name=MAIN|export_flag=Y|clndr_id=500|last_recalc_date=2023-04-18 08:00|plan_end_date=2023-09-29 16:00|critical_path_type=CT_TotFloat|critical_drtn_hr_cnt=0",
            "proj_id=200|proj_short_name=OTHER|export_flag=N|clndr_id=500",
        ],
    );
    xer += options;
    xer += &table(
        "PROJWBS",
        &[
            "wbs_id=1000|proj_id=100|wbs_name=Main works|wbs_short_name=MAIN",
            "wbs_id=2000|parent_wbs_id=9|proj_id=200|wbs_name=Other works|wbs_short_name=OTHER",
            "wbs_id=2001|parent_wbs_id=2000|proj_id=200|wbs_name=Stage|wbs_short_name=S",
        ],
    );
    xer += &table(
        "TASK",
        &[
            "task_id=1|proj_id=100|wbs_id=1000|clndr_id=500|task_code=A1|task_name=Ran long|task_type=TT_Task|status_code=TK_Complete|complete_pct_type=CP_Drtn|target_drtn_hr_cnt=40|remain_drtn_hr_cnt=0|act_start_date=2023-04-03 08:00|act_end_date=2023-04-17 16:00|target_start_date=2023-04-03 08:00|target_end_date=2023-04-07 16:00",
            "task_id=2|proj_id=100|wbs_id=1000|clndr_id=500|task_code=A2|task_name=Suspended|task_type=TT_Task|status_code=TK_Complete|complete_pct_type=CP_Drtn|target_drtn_hr_cnt=40|remain_drtn_hr_cnt=0|act_start_date=2023-04-03 08:00|act_end_date=2023-04-07 16:00|suspend_date=2023-04-04 08:00|resume_date=2023-04-06 08:00",
            "task_id=3|proj_id=100|wbs_id=1000|clndr_id=501|task_code=A3|task_name=Physical|task_type=TT_Rsrc|status_code=TK_Active|complete_pct_type=CP_Phys|phys_complete_pct=35|target_drtn_hr_cnt=40|remain_drtn_hr_cnt=40|act_start_date=2023-04-10 06:00|cstr_type=CS_MSOA|cstr_date=2023-04-10 06:00|cstr_type2=CS_MEOB|cstr_date2=2023-05-10 16:00",
            "task_id=4|proj_id=100|wbs_id=1000|clndr_id=502|task_code=A4|task_name=Units|task_type=TT_LOE|status_code=TK_Active|complete_pct_type=CP_Units|phys_complete_pct=0|target_drtn_hr_cnt=40|remain_drtn_hr_cnt=40|act_start_date=2023-04-10 06:00|act_work_qty=10|act_equip_qty=5|remain_work_qty=25|remain_equip_qty=20",
            "task_id=5|proj_id=100|wbs_id=1000|clndr_id=77|task_code=A5|task_name=Unknown|task_type=TT_New|status_code=TK_Active|complete_pct_type=CP_New|target_drtn_hr_cnt=40|remain_drtn_hr_cnt=30|act_start_date=2023-04-10 06:00|phys_complete_pct=99",
            "task_id=6|proj_id=100|wbs_id=1000|clndr_id=500|task_code=A6|task_name=No units|task_type=TT_Mile|status_code=TK_NotStart|complete_pct_type=CP_Units",
            "task_id=7|proj_id=200|wbs_id=2001|clndr_id=500|task_code=B1|task_name=Elsewhere|task_type=TT_Task|status_code=TK_NotStart",
        ],
    );
    xer += &table(
        "TASKPRED",
        &[
            "task_pred_id=1|task_id=3|pred_task_id=7|proj_id=100|pred_proj_id=200|pred_type=PR_FS|lag_hr_cnt=8",
            "task_pred_id=2|task_id=7|pred_task_id=4|proj_id=200|pred_proj_id=100|pred_type=PR_FF|lag_hr_cnt=0",
            // A project that is not in the file.
            "task_pred_id=3|task_id=4|pred_task_id=900|proj_id=100|pred_proj_id=300|pred_type=PR_SS|lag_hr_cnt=0",
            // An activity this project does not have.
            "task_pred_id=4|task_id=4|pred_task_id=901|proj_id=100|pred_proj_id=100|pred_type=PR_FS|lag_hr_cnt=0",
            "task_pred_id=5|task_id=3|pred_task_id=1|proj_id=100|pred_proj_id=100|pred_type=PR_FS|lag_hr_cnt=0",
        ],
    );
    xer += &table(
        "TASKACTV",
        &["task_id=1|actv_code_id=1", "task_id=2|actv_code_id=1"],
    );
    xer += &table("UDFVALUE", &["udf_type_id=1|fk_id=1"]);
    xer += &table("ACTVCODE", &["actv_code_id=1"]);
    xer += &table("TASKPROC", &["proc_id=1", "proc_id=2", "proc_id=3"]);
    xer += "%E\r\n";
    xer
}

fn read_sample(options: &str) -> Project {
    zaf_mpp::read_xer_bytes(sample(options).as_bytes()).expect("sample reads")
}

fn task<'a>(project: &'a Project, name: &str) -> &'a Task {
    let found = project
        .tasks
        .iter()
        .find(|t| t.name.as_deref() == Some(name));
    found.unwrap_or_else(|| panic!("no task {name}"))
}

fn hours(duration: Option<zaf_mpp::util::MppDuration>) -> Option<f64> {
    duration.map(|d| d.value)
}

#[test]
fn percent_complete_follows_its_type() {
    let project = read_sample("");
    let got = |name| {
        let t = task(&project, name);
        (t.percent_complete, t.percent_complete_type)
    };
    use PercentCompleteType::*;
    assert_eq!(got("Ran long"), (100.0, Some(Duration)));
    assert_eq!(got("Physical"), (35.0, Some(Physical)));
    assert_eq!(got("Units"), (25.0, Some(Units)));
    assert_eq!(got("No units"), (0.0, Some(Units)));
    // An unknown type is read as duration, and not passed off as it.
    assert_eq!(got("Unknown"), (25.0, None));
    assert_eq!(
        task(&project, "Unknown").physical_percent_complete,
        Some(99.0)
    );
    assert_eq!(task(&project, "No units").physical_percent_complete, None);
    let wbs = task(&project, "Main works");
    assert_eq!(wbs.percent_complete_type, None);
}

#[test]
fn finished_xer_activity_took_its_working_time() {
    let project = read_sample("");
    // Planned at 5 days; 11 working days from 3 to 17 April.
    let long = task(&project, "Ran long");
    assert_eq!(hours(long.actual_duration), Some(88.0));
    assert_eq!(hours(long.duration), Some(88.0));
    assert_eq!(hours(long.remaining_duration), Some(0.0));
    // 5 days, 2 of them suspended.
    let suspended = task(&project, "Suspended");
    assert_eq!(hours(suspended.actual_duration), Some(24.0));
    // In progress: 6 days to the data date, on the default calendar.
    let unknown = task(&project, "Unknown");
    assert_eq!(hours(unknown.actual_duration), Some(48.0));
    assert_eq!(hours(unknown.duration), Some(78.0));
    assert_eq!(hours(unknown.remaining_duration), Some(30.0));
    // Planned duration stays what it was.
    for name in ["Ran long", "Suspended", "Unknown"] {
        let planned = task(&project, name).planned_duration;
        assert_eq!(hours(planned), Some(40.0), "{name}");
    }
    assert!(task(&project, "Main works").planned_duration.is_none());
    assert!(task(&project, "Main works").remaining_duration.is_none());
}

/// Planned at 5 days from 3 April, with 3 to go on 18 April: 11 days so far.
#[test]
fn xer_activity_in_progress_has_taken_the_time_to_the_data_date() {
    let durations = |more: &str, data_date: &str| {
        let row = format!(
            "task_id=1|proj_id=1|clndr_id=500|task_name=T|status_code=TK_Active|\
             target_drtn_hr_cnt=40|remain_drtn_hr_cnt=24|act_start_date=2023-04-03 08:00|{more}"
        );
        let calendar = calendar_row(500, 2..=6, "08:00", "16:00") + "|day_hr_cnt=8|week_hr_cnt=40";
        let project =
            format!("proj_id=1|proj_short_name=P|clndr_id=500|last_recalc_date={data_date}");
        let xer = String::from("ERMHDR\t19.12\r\n")
            + &table("CALENDAR", &[&calendar]).replace('#', "|")
            + &table("PROJECT", &[&project])
            + &table("TASK", &[&row]);
        let project = zaf_mpp::read_xer_bytes(xer.as_bytes()).expect("sample reads");
        let t = task(&project, "T");
        assert_eq!(hours(t.remaining_duration), Some(24.0));
        assert_eq!(t.percent_complete, 40.0);
        (
            hours(t.actual_duration).unwrap(),
            hours(t.duration).unwrap(),
        )
    };
    let now = "2023-04-18 08:00";
    assert_eq!(durations("act_end_date=", now), (88.0, 112.0));
    // Suspended for 2 days, and still suspended since the 5th.
    let resumed = "suspend_date=2023-04-05 08:00|resume_date=2023-04-07 08:00";
    assert_eq!(durations(resumed, now), (72.0, 96.0));
    assert_eq!(
        durations("suspend_date=2023-04-05 08:00", now),
        (16.0, 40.0)
    );
    // To be suspended, or resumed, after the data date.
    assert_eq!(
        durations("suspend_date=2023-04-20 08:00", now),
        (88.0, 112.0)
    );
    let later = "suspend_date=2023-04-05 08:00|resume_date=2023-04-25 08:00";
    assert_eq!(durations(later, now), (16.0, 40.0));
    // Started after the data date.
    assert_eq!(durations("act_end_date=", "2023-04-01 08:00"), (0.0, 24.0));
    // No data date: planned less remaining.
    assert_eq!(durations("act_end_date=", ""), (16.0, 40.0));
}

/// When an activity marked complete without an actual finish ended is not
/// known, so it is not measured to the data date.
#[test]
fn complete_xer_activity_without_an_actual_finish_is_not_still_running() {
    let xer = String::from("ERMHDR\t19.12\r\n")
        + &table(
            "PROJECT",
            &["proj_id=1|proj_short_name=P|clndr_id=500|last_recalc_date=2023-04-18 08:00"],
        )
        + &table(
            "CALENDAR",
            &[&(calendar_row(500, 2..=6, "08:00", "16:00") + "|day_hr_cnt=8")],
        )
        .replace('#', "|")
        + &table(
            "TASK",
            &[
                "task_id=1|proj_id=1|task_name=Task|task_type=TT_Task|status_code=TK_Complete|target_drtn_hr_cnt=40|remain_drtn_hr_cnt=0|act_start_date=2023-04-03 08:00",
                "task_id=2|proj_id=1|task_name=Milestone|task_type=TT_Mile|status_code=TK_Complete|target_drtn_hr_cnt=0|remain_drtn_hr_cnt=0|act_start_date=2023-04-03 08:00",
                "task_id=3|proj_id=1|task_name=Running|task_type=TT_Task|status_code=TK_Active|target_drtn_hr_cnt=40|remain_drtn_hr_cnt=0|act_start_date=2023-04-03 08:00",
            ],
        );
    let project = zaf_mpp::read_xer_bytes(xer.as_bytes()).expect("sample reads");
    for (name, expected) in [("Task", 40.0), ("Milestone", 0.0), ("Running", 88.0)] {
        let t = task(&project, name);
        assert_eq!(hours(t.actual_duration), Some(expected), "{name}");
        assert_eq!(hours(t.duration), Some(expected), "{name}");
    }
}

/// Planned less remaining duration, over planned duration, each measured
/// across the whole WBS row, as Oracle's data dictionary defines it.
#[test]
fn wbs_percent_complete_is_measured_across_the_row() {
    const DONE: &str = "status_code=TK_Complete|act_start_date=2023-04-03 08:00|\
                        act_end_date=2023-04-07 16:00";
    const TWO_WEEKS: &str =
        "target_start_date=2023-04-03 08:00|target_end_date=2023-04-14 16:00|clndr_id=500";
    let percent = |tasks: &[String]| {
        let rows: Vec<String> = tasks
            .iter()
            .enumerate()
            .map(|(i, t)| format!("task_id={}|proj_id=1|wbs_id=12|{t}", 20 + i))
            .collect();
        let calendars = [
            calendar_row(500, 2..=6, "08:00", "16:00") + "|default_flag=Y|day_hr_cnt=8",
            calendar_row(501, 1..=7, "08:00", "16:00") + "|default_flag=N|day_hr_cnt=8",
        ];
        let xer = String::from("ERMHDR\t19.12\r\n")
            + &table("CALENDAR", &[&calendars[0], &calendars[1]]).replace('#', "|")
            + &table("PROJECT", &["proj_id=1|proj_short_name=P|clndr_id=500"])
            + &table(
                "PROJWBS",
                &[
                    "wbs_id=11|proj_id=1|wbs_name=Top",
                    "wbs_id=12|proj_id=1|parent_wbs_id=11|wbs_name=Row",
                    "wbs_id=13|proj_id=1|parent_wbs_id=11|wbs_name=Empty",
                ],
            )
            + &table("TASK", &rows.iter().map(String::as_str).collect::<Vec<_>>());
        let project = zaf_mpp::read_xer_bytes(xer.as_bytes()).expect("sample reads");
        let percent = |name| task(&project, name).percent_complete;
        assert_eq!(percent("Top"), percent("Row"));
        assert_eq!(percent("Empty"), 0.0);
        percent("Row")
    };
    let left = |from: &str, to: &str| {
        format!("{TWO_WEEKS}|status_code=TK_Active|restart_date={from}|reend_date={to}")
    };
    let done = format!("{TWO_WEEKS}|{DONE}");

    // 10 days planned, 3 to go. What the finished one weighs is no matter.
    let three_days = left("2023-04-12 08:00", "2023-04-14 16:00");
    assert_eq!(percent(&[done.clone(), three_days.clone()]), 70.0);
    // The same dates on a 7 day calendar: 12 days planned. With both
    // calendars below the row, the default one is used.
    let seven = three_days.replace("clndr_id=500", "clndr_id=501");
    assert_eq!(percent(std::slice::from_ref(&seven)), 75.0);
    assert_eq!(percent(&[seven, done.clone()]), 70.0);
    // A level of effort counts like any other activity.
    let effort = left("2023-04-10 08:00", "2023-04-14 16:00") + "|task_type=TT_LOE";
    assert_eq!(percent(&[three_days.clone(), effort]), 50.0);
    // More to go than was planned.
    let slipped = left("2023-04-17 08:00", "2023-06-30 16:00");
    assert_eq!(percent(&[done.clone(), slipped]), 0.0);
    // Not started, without remaining dates.
    let waiting = format!("{TWO_WEEKS}|status_code=TK_NotStart");
    assert_eq!(percent(&[waiting]), 0.0);

    // Nothing has started, so nothing is complete, although the work now
    // spans less time than planned.
    let sooner = three_days.replace("TK_Active", "TK_NotStart");
    assert_eq!(percent(std::slice::from_ref(&sooner)), 0.0);
    assert_eq!(percent(&[sooner, done.clone()]), 70.0);

    // Work is left and its dates do not say how much.
    let undated = "clndr_id=500|status_code=TK_NotStart|remain_drtn_hr_cnt=80".to_string();
    assert_eq!(percent(&[done.clone(), undated]), 0.0);
    let reversed = left("2023-04-14 16:00", "2023-04-12 08:00");
    assert_eq!(percent(&[done.clone(), reversed]), 0.0);

    // 100% is for finished work: not with a quarter of an hour to go, nor
    // with a milestone to go.
    assert_eq!(percent(&[done.clone(), done.clone()]), 100.0);
    let minutes = left("2023-04-14 15:45", "2023-04-14 16:00");
    assert_eq!(percent(&[done.clone(), minutes]), 99.0);
    let milestone = left("2023-04-14 16:00", "2023-04-14 16:00") + "|task_type=TT_FinMile";
    assert_eq!(percent(&[done, milestone]), 99.0);
}

#[test]
fn activity_id_type_and_second_constraint() {
    let project = read_sample("");
    let kinds = [
        ("Ran long", "A1", Some(ActivityType::TaskDependent)),
        ("Physical", "A3", Some(ActivityType::ResourceDependent)),
        ("Units", "A4", Some(ActivityType::LevelOfEffort)),
        ("Unknown", "A5", None),
        ("No units", "A6", Some(ActivityType::StartMilestone)),
    ];
    for (name, id, kind) in kinds {
        let t = task(&project, name);
        assert_eq!(t.activity_id.as_deref(), Some(id));
        assert_eq!(t.activity_type, kind, "{name}");
        assert!(t.active && t.deadline.is_none());
    }
    let wbs = task(&project, "Main works");
    assert_eq!((&wbs.activity_id, wbs.activity_type), (&None, None));

    let t = task(&project, "Physical");
    assert_eq!(t.constraint_type, ConstraintType::StartNoEarlierThan);
    assert_eq!(
        t.secondary_constraint_type,
        Some(ConstraintType::FinishNoLaterThan)
    );
    let date = t.secondary_constraint_date.expect("second date");
    assert_eq!(date.to_string(), "2023-05-10T16:00:00");
    assert_eq!(task(&project, "Units").secondary_constraint_type, None);
}

#[test]
fn minutes_per_period_are_given_when_the_calendar_differs() {
    let project = read_sample("");
    let minutes = |name| {
        let t = task(&project, name);
        (t.minutes_per_day, t.minutes_per_week, t.minutes_per_month)
    };
    assert_eq!(project.properties.minutes_per_day, 480);
    assert_eq!(minutes("Ran long"), (None, None, None));
    assert_eq!(minutes("Physical"), (Some(600), Some(3600), Some(15600)));
    let (day, week, month) = minutes("Units");
    assert_eq!((day, week), (Some(720), Some(3600)));
    assert!(month.is_some());
    // An unknown calendar: the project's default is used.
    assert_eq!(minutes("Unknown"), (None, None, None));
    assert_eq!(minutes("Main works"), (None, None, None));
}

#[test]
fn project_settings() {
    let project = read_sample("");
    let p = &project.properties;
    let must_finish_by = p.must_finish_by.expect("must finish by");
    assert_eq!(must_finish_by.to_string(), "2023-09-29T16:00:00");
    assert_eq!(p.progress_mode, None);
    assert_eq!(p.baseline_source, Some(BaselineSource::PlannedDates));

    for (retained, over, mode) in [
        ("Y", "N", ProgressMode::RetainedLogic),
        ("N", "Y", ProgressMode::ProgressOverride),
        ("N", "N", ProgressMode::ActualDates),
    ] {
        // The other project's options come first and must not be used.
        let options = table(
            "SCHEDOPTIONS",
            &[
                "proj_id=200|sched_retained_logic=Y|sched_progress_override=Y",
                &format!(
                    "proj_id=100|sched_retained_logic={retained}|sched_progress_override={over}"
                ),
            ],
        );
        assert_eq!(read_sample(&options).properties.progress_mode, Some(mode));
    }
}

#[test]
fn xer_lag_options() {
    let lag = |row: &str| {
        let other = "proj_id=200|sched_calendar_on_relationship_lag=rcal_24Hour|sched_lag_early_start_flag=Y";
        let options = table("SCHEDOPTIONS", &[other, &format!("proj_id=100{row}")]);
        let p = read_sample(&options).properties;
        (p.lag_calendar, p.start_to_start_lag_from, p.progress_mode)
    };
    for (code, calendar) in [
        ("rcal_Predecessor", LagCalendar::Predecessor),
        ("rcal_Successor", LagCalendar::Successor),
        ("rcal_ProjDefault", LagCalendar::ProjectDefault),
        ("rcal_24Hour", LagCalendar::TwentyFourHour),
        ("rcal_New", LagCalendar::Unknown),
    ] {
        let row = format!("|sched_calendar_on_relationship_lag={code}");
        assert_eq!(lag(&row), (Some(calendar), None, None));
    }
    for (flag, from) in [
        ("Y", StartToStartLagFrom::EarlyStart),
        ("N", StartToStartLagFrom::ActualStart),
        ("?", StartToStartLagFrom::Unknown),
    ] {
        let row = format!("|sched_lag_early_start_flag={flag}");
        assert_eq!(lag(&row), (None, Some(from), None));
    }
    // Not said: an empty column, and no row at all.
    assert_eq!(lag(""), (None, None, None));
    let p = read_sample("").properties;
    assert_eq!((p.lag_calendar, p.start_to_start_lag_from), (None, None));
}

/// Expected finish, suspend and resume dates are only counted, over every
/// project in the file. External dates are on the task.
#[test]
fn xer_activity_dates() {
    let xer = sample("").replace(
        &table("TASKACTV", &["task_id=1|actv_code_id=1", "task_id=2|actv_code_id=1"]),
        &table(
            "TASK",
            &[
                "task_id=8|proj_id=100|wbs_id=1000|task_name=Linked|external_early_start_date=2023-05-01 08:00|external_late_end_date=2023-05-12 16:00|expect_end_date=2023-05-09 16:00|suspend_date=|resume_date=",
                "task_id=9|proj_id=200|wbs_id=2001|task_name=Away|external_early_start_date=|external_late_end_date=|expect_end_date=2023-05-10 16:00|suspend_date=2023-05-03 08:00|resume_date=",
            ],
        ),
    );
    // One TASK table in a file: keep the second.
    let first = xer.find("%T\tTASK\r\n").unwrap();
    let end = first + xer[first..].find("%T\tTASKPRED").unwrap();
    let xer = format!("{}{}", &xer[..first], &xer[end..]);
    let project = zaf_mpp::read_xer_bytes(xer.as_bytes()).expect("sample reads");

    let linked = task(&project, "Linked");
    let text = |date: Option<zaf_mpp::util::MppDateTime>| date.map(|d| d.to_string());
    let (start, finish) = ("2023-05-01T08:00:00", "2023-05-12T16:00:00");
    assert_eq!(text(linked.external_early_start).as_deref(), Some(start));
    assert_eq!(text(linked.external_late_finish).as_deref(), Some(finish));
    let wbs = task(&project, "Main works");
    assert!(wbs.external_early_start.is_none() && wbs.external_late_finish.is_none());

    let count = |what: &str| {
        project
            .unread
            .iter()
            .find(|u| u.what == what)
            .map(|u| u.count)
    };
    assert_eq!(count("expected finish dates"), Some(2));
    assert_eq!(count("suspend dates"), Some(1));
    assert_eq!(count("resume dates"), None);
}

#[test]
fn other_projects_and_links_to_them() {
    let project = read_sample("");
    let others: Vec<_> = project
        .other_projects
        .iter()
        .map(|p| (p.id.as_deref(), p.name.as_deref(), p.activities))
        .collect();
    assert_eq!(others, [(Some("OTHER"), Some("Other works"), 1)]);

    let links: Vec<_> = project
        .external_links
        .iter()
        .map(|l| {
            (
                l.task_unique_id,
                l.direction,
                l.other_project.as_deref(),
                l.other_activity.as_deref(),
                l.link_type,
                l.lag.value,
            )
        })
        .collect();
    use ExternalDirection::*;
    use RelationType::*;
    assert_eq!(
        links,
        [
            (3, Predecessor, Some("OTHER"), Some("B1"), FinishStart, 8.0),
            (4, Successor, Some("OTHER"), Some("B1"), FinishFinish, 0.0),
            (4, Predecessor, None, None, StartStart, 0.0),
        ]
    );
    // The link inside the project is an ordinary one.
    assert_eq!(task(&project, "Physical").predecessors.len(), 1);
}

#[test]
fn what_is_not_read_is_counted() {
    let project = read_sample("");
    let unread: Vec<_> = project
        .unread
        .iter()
        .map(|u| (u.what.as_str(), u.count))
        .collect();
    assert_eq!(
        unread,
        [
            ("activity code assignments", 2),
            ("user field values", 1),
            ("steps", 3),
            ("links to missing activities", 1),
            ("suspend dates", 1),
            ("resume dates", 1),
        ]
    );
}

/// A project with one calendar, made from `data` with `#` for `|`, and one
/// finished activity.
fn read_calendar(data: &str) -> Project {
    let mut xer = String::from("ERMHDR\t19.12\t2026-01-30\tProject\ta\tb\tc\td\tUSD\r\n");
    let calendar = format!("clndr_id=1|clndr_name=C|default_flag=Y|clndr_data={data}");
    xer += &table("CALENDAR", &[&calendar]).replace('#', "|");
    xer += &table(
        "PROJECT",
        &["proj_id=1|proj_short_name=P|export_flag=Y|clndr_id=1"],
    );
    xer += &table("PROJWBS", &["wbs_id=1|proj_id=1|wbs_name=P"]);
    xer += &table(
        "TASK",
        &["task_id=1|proj_id=1|wbs_id=1|clndr_id=1|task_name=Dig|task_type=TT_Task|status_code=TK_Complete|target_drtn_hr_cnt=100|remain_drtn_hr_cnt=0|act_start_date=2026-02-02 07:00|act_end_date=2026-02-13 17:00"],
    );
    xer += "%E\r\n";
    zaf_mpp::read_xer_bytes(xer.as_bytes()).expect("sample reads")
}

/// Data for [`read_calendar`]: Monday to Saturday from 07:00 to 17:00, and
/// 9 February 2026 off.
fn day_lists() -> (String, String) {
    let days: String = (2..=7)
        .map(|d| format!("(0##{d}()((0##0(s#07:00#f#17:00)())))"))
        .collect();
    (
        format!("(0##DaysOfWeek()({days}))"),
        "(0##Exceptions()((0##0(d#46062)())))".to_string(),
    )
}

/// Some files leave out the name of the record around a calendar's lists.
/// They also put two DEL characters where a line would end.
#[test]
fn xer_calendar_data_is_read_whatever_its_outer_record_is_called() {
    let (days, exceptions) = day_lists();
    let layouts = [
        format!("(0##CalendarData()({days}{exceptions}))"),
        format!("(0##()({days}{exceptions}))"),
        format!("(0##()(\u{7f}\u{7f}  {days}\u{7f}\u{7f}  {exceptions}))"),
        format!("(0##Other()({days}{exceptions}))"),
        format!("(0##()())(0##()({days}{exceptions}))"),
        format!("{days}{exceptions}"),
    ];
    for data in layouts {
        let project = read_calendar(&data);
        let calendar = &project.calendars[0];
        let working: Vec<bool> = calendar.days.iter().flatten().map(|d| d.working).collect();
        assert_eq!(
            working,
            [false, true, true, true, true, true, true],
            "{data}"
        );
        assert_eq!(calendar.exceptions.len(), 1, "{data}");
        assert!(!calendar.exceptions[0].working, "{data}");
        // 2 to 13 February without Sunday the 8th and Monday the 9th.
        let dig = task(&project, "Dig");
        assert_eq!(hours(dig.actual_duration), Some(100.0), "{data}");
        assert!(project.unread.is_empty(), "{data}");
    }
}

#[test]
fn xer_calendars_that_could_not_be_read_are_counted() {
    let (days, exceptions) = day_lists();
    let unreadable = [
        "text".to_string(),
        // Cut short.
        "(0##CalendarData()(".to_string(),
        format!("(0##CalendarData()({days}"),
        // The list of days has no name, or is a level further down.
        format!("(0##()({}{exceptions}))", days.replace("DaysOfWeek", "")),
        format!("(0##()((0##()({days}{exceptions}))))"),
        // The list of exceptions has no name, or another one.
        format!("(0##()({days}{}))", exceptions.replace("Exceptions", "")),
        format!(
            "(0##()({days}{}))",
            exceptions.replace("Exceptions", "Other")
        ),
        // Exceptions given twice, and apart from the days.
        format!("(0##()({days}{exceptions}{exceptions}))"),
        format!("(0##()({days}))(0##()({exceptions}))"),
        format!("(0##()({exceptions}))(0##()({days}))"),
        format!("(0##()({days})){exceptions}"),
        // A day, a time and a date that are not one.
        format!("(0##()({}))", days.replace("##7()", "##()")),
        format!("(0##()({}))", days.replacen("17:00", "5 o'clock", 1)),
        format!("(0##()({}))", days.replacen("#f#17:00", "", 1)),
        format!("(0##()({days}{}))", exceptions.replace("46062", "x")),
    ];
    for data in unreadable {
        let unread = read_calendar(&data).unread;
        assert_eq!(unread.len(), 1, "{data}");
        assert_eq!(unread[0].what, "calendars that could not be read");
        assert_eq!(unread[0].count, 1);
    }
    // Nothing to read is not a failure: P6 has a default week.
    for data in [
        String::new(),
        "(0##CalendarData()())".to_string(),
        "(0##()((0##VIEW(ShowTotal#Y)())(0##Exceptions()())))".to_string(),
        format!("(0##()({exceptions}))"),
        format!("(0##()({days}{exceptions})) text"),
        format!("(0##()({days}))(0##()((0##Exceptions()())))"),
        format!("(0##()({}))", days.replacen("(s#07:00#f#17:00)", "()", 1)),
    ] {
        assert!(read_calendar(&data).unread.is_empty(), "{data}");
    }
}

/// A project of three activities with two baseline projects.
fn pmxml(current: &str, options: &str) -> String {
    let activities = |offset: i32, rows: &[&str]| -> String {
        rows.iter()
            .enumerate()
            .map(|(i, row)| {
                let id = offset + i as i32;
                format!("<Activity><ObjectId>{id}</ObjectId><WBSObjectId>{offset}</WBSObjectId>{row}</Activity>")
            })
            .collect()
    };
    let wbs =
        |id: i32| format!("<WBS><ObjectId>{id}</ObjectId><Code>P</Code><Name>Plant</Name></WBS>");
    let now = activities(
        1000,
        &[
            "<Id>A1</Id><Name>Done</Name><Type>Task Dependent</Type><Status>Completed</Status><PercentCompleteType>Physical</PercentCompleteType><PhysicalPercentComplete>1</PhysicalPercentComplete><PlannedDuration>40</PlannedDuration><RemainingDuration>0</RemainingDuration><ActualDuration>56</ActualDuration><AtCompletionDuration>56</AtCompletionDuration><ActualStartDate>2023-04-03T08:00:00</ActualStartDate><ActualFinishDate>2023-04-11T16:00:00</ActualFinishDate><PlannedStartDate>2023-04-03T08:00:00</PlannedStartDate><PlannedFinishDate>2023-04-07T16:00:00</PlannedFinishDate><Code><TypeObjectId>1</TypeObjectId></Code><UDF><TypeObjectId>1</TypeObjectId></UDF>",
            "<Id>A2</Id><Name>Part done</Name><Type>Task Dependent</Type><Status>In Progress</Status><PercentCompleteType>Units</PercentCompleteType><UnitsPercentComplete>0.4</UnitsPercentComplete><DurationPercentComplete>0.1</DurationPercentComplete><PlannedDuration>40</PlannedDuration><RemainingDuration>36</RemainingDuration><PlannedStartDate>2023-04-12T08:00:00</PlannedStartDate><PlannedFinishDate>2023-04-18T16:00:00</PlannedFinishDate><SecondaryConstraintType>Finish On or Before</SecondaryConstraintType><SecondaryConstraintDate>2023-04-28T16:00:00</SecondaryConstraintDate>",
            "<Id>A3</Id><Name>Added later</Name><Type>Task Dependent</Type><Status>Not Started</Status><PercentCompleteType>Scope</PercentCompleteType><PercentComplete>0.3</PercentComplete><PlannedDuration>8</PlannedDuration><PlannedStartDate>2023-04-19T08:00:00</PlannedStartDate><PlannedFinishDate>2023-04-19T16:00:00</PlannedFinishDate>",
        ],
    );
    let then = activities(
        5000,
        &[
            // Taken when A1 had started a day late.
            "<Id>A1</Id><Name>Done</Name><Type>Task Dependent</Type><Status>In Progress</Status><PlannedDuration>40</PlannedDuration><AtCompletionDuration>40</AtCompletionDuration><PlannedStartDate>2023-03-31T08:00:00</PlannedStartDate><PlannedFinishDate>2023-04-06T16:00:00</PlannedFinishDate><StartDate>2023-04-03T08:00:00</StartDate><FinishDate>2023-04-07T16:00:00</FinishDate><ActualLaborUnits>8</ActualLaborUnits><RemainingLaborUnits>32</RemainingLaborUnits>",
            "<Id>A2</Id><Name>Old name</Name><Type>Task Dependent</Type><Status>Not Started</Status><PlannedDuration>16</PlannedDuration><RemainingDuration>16</RemainingDuration><PlannedStartDate>2023-04-10T08:00:00</PlannedStartDate><PlannedFinishDate>2023-04-11T16:00:00</PlannedFinishDate>",
        ],
    );
    format!(
        "<?xml version=\"1.0\"?><APIBusinessObjects xmlns=\"http://xmlns.oracle.com/Primavera/P6/V23.12/API/BusinessObjects\">\
         <BaselineProject><ObjectId>60</ObjectId><Id>P - B2</Id><OriginalProjectObjectId>1</OriginalProjectObjectId></BaselineProject>\
         <BaselineProject><ObjectId>50</ObjectId><Id>P - B1</Id><OriginalProjectObjectId>1</OriginalProjectObjectId>{}{then}\
         <ResourceAssignment><ObjectId>1</ObjectId><ActivityObjectId>5000</ActivityObjectId><PlannedCost>900</PlannedCost><RemainingCost>700</RemainingCost><ActualCost>300</ActualCost></ResourceAssignment></BaselineProject>\
         <Project><ObjectId>1</ObjectId><Id>P</Id><Name>Plant</Name>{current}<MustFinishByDate>2023-05-31T16:00:00</MustFinishByDate>{}{now}\
         <ResourceAssignment><ObjectId>2</ObjectId><ActivityObjectId>1000</ActivityObjectId><PlannedCost>500</PlannedCost><RemainingCost>0</RemainingCost><ActualCost>1200</ActualCost></ResourceAssignment>\
         <Relationship><ObjectId>9</ObjectId><PredecessorActivityObjectId>77</PredecessorActivityObjectId><PredecessorActivityId>Z9</PredecessorActivityId><PredecessorProjectObjectId>7</PredecessorProjectObjectId><PredecessorProjectId>ZED</PredecessorProjectId><SuccessorActivityObjectId>1001</SuccessorActivityObjectId><SuccessorActivityId>A2</SuccessorActivityId><SuccessorProjectObjectId>1</SuccessorProjectObjectId><Type>Finish to Start</Type><Lag>4</Lag></Relationship>\
         <ActivityNote><ObjectId>1</ObjectId></ActivityNote>{options}</Project></APIBusinessObjects>",
        wbs(5000),
        wbs(1000),
    )
}

fn read_pmxml(current: &str, options: &str) -> Project {
    zaf_mpp::read_pmxml_bytes(pmxml(current, options).as_bytes()).expect("sample reads")
}

const CURRENT: &str = "<CurrentBaselineProjectObjectId>50</CurrentBaselineProjectObjectId>";

#[test]
fn pmxml_baseline_project_is_the_baseline() {
    let project = read_pmxml(CURRENT, "");
    let p = &project.properties;
    assert_eq!(p.baseline_source, Some(BaselineSource::BaselineProject));
    // The baseline is not one of the projects of the file.
    assert_eq!(project.tasks.len(), 4);
    assert!(project.other_projects.is_empty());

    let done = &task(&project, "Done").baseline;
    // Its dates are the current ones of the baseline, not its planned ones.
    assert_eq!(done.start.unwrap().to_string(), "2023-04-03T08:00:00");
    assert_eq!(done.finish.unwrap().to_string(), "2023-04-07T16:00:00");
    assert_eq!(hours(done.duration), Some(40.0));
    assert_eq!(hours(done.work), Some(40.0));
    assert_eq!(done.cost, Some(1000.0));
    // Matched by Activity ID, not by name.
    let part = &task(&project, "Part done").baseline;
    assert_eq!(part.start.unwrap().to_string(), "2023-04-10T08:00:00");
    assert_eq!(hours(part.duration), Some(16.0));
    // Not in the baseline, so it has none.
    let added = &task(&project, "Added later").baseline;
    assert!(added.start.is_none() && added.finish.is_none() && added.duration.is_none());
    // The WBS spans what it holds.
    let wbs = &task(&project, "Plant").baseline;
    assert_eq!(wbs.finish.unwrap().to_string(), "2023-04-11T16:00:00");
    assert_eq!(wbs.cost, Some(1000.0));

    let others = project.unread.iter().find(|u| u.what == "other baselines");
    assert_eq!(others.map(|u| u.count), Some(1));
}

#[test]
fn pmxml_without_its_baseline_project_has_planned_dates() {
    let missing = "<CurrentBaselineProjectObjectId>51</CurrentBaselineProjectObjectId>";
    for current in ["", missing] {
        let project = read_pmxml(current, "");
        let source = project.properties.baseline_source;
        assert_eq!(source, Some(BaselineSource::PlannedDates), "{current}");
        let part = &task(&project, "Part done").baseline;
        assert_eq!(part.start.unwrap().to_string(), "2023-04-12T08:00:00");
    }
}

#[test]
fn pmxml_activity_fields() {
    let project = read_pmxml("", "");
    let done = task(&project, "Done");
    assert_eq!(done.percent_complete, 100.0);
    assert_eq!(hours(done.actual_duration), Some(56.0));
    assert_eq!(hours(done.planned_duration), Some(40.0));
    let part = task(&project, "Part done");
    assert_eq!(part.percent_complete, 40.0);
    assert_eq!(part.percent_complete_type, Some(PercentCompleteType::Units));
    assert_eq!(hours(part.remaining_duration), Some(36.0));
    assert_eq!(
        part.secondary_constraint_type,
        Some(ConstraintType::FinishNoLaterThan)
    );
    // A type with no name here still shows the file's own percentage.
    let scope = task(&project, "Added later");
    assert_eq!(scope.percent_complete, 30.0);
    assert_eq!(scope.percent_complete_type, None);

    let must_finish_by = project.properties.must_finish_by.expect("must finish by");
    assert_eq!(must_finish_by.to_string(), "2023-05-31T16:00:00");

    let link = &project.external_links[0];
    assert_eq!(project.external_links.len(), 1);
    assert_eq!(link.task_unique_id, part.unique_id);
    assert_eq!(link.direction, ExternalDirection::Predecessor);
    assert_eq!(link.other_project.as_deref(), Some("ZED"));
    assert_eq!(link.other_activity.as_deref(), Some("Z9"));
    assert_eq!(link.lag.value, 4.0);

    for what in [
        "activity code assignments",
        "user field values",
        "notebook entries",
    ] {
        let count = project.unread.iter().find(|u| u.what == what);
        assert_eq!(count.map(|u| u.count), Some(1), "{what}");
    }
}

/// P6 can be set to use one count of hours for every calendar.
#[test]
fn pmxml_calendar_periods_can_be_switched_off() {
    let minutes = |flag: &str| {
        let extra = format!(
            "<GlobalPreferences><HoursPerDay>8</HoursPerDay><HoursPerWeek>40</HoursPerWeek>\
             <HoursPerMonth>172</HoursPerMonth>{flag}</GlobalPreferences><Calendar>\
             <ObjectId>7</ObjectId><Name>Long days</Name><HoursPerDay>10</HoursPerDay>\
             <HoursPerWeek>50</HoursPerWeek><HoursPerMonth>215</HoursPerMonth></Calendar>\
             <BaselineProject><ObjectId>60"
        );
        let xml = pmxml("", "")
            .replacen("<BaselineProject><ObjectId>60", &extra, 1)
            .replace(
                "<Id>A2</Id>",
                "<Id>A2</Id><CalendarObjectId>7</CalendarObjectId>",
            );
        let project = zaf_mpp::read_pmxml_bytes(xml.as_bytes()).expect("sample reads");
        let part = task(&project, "Part done");
        (
            part.minutes_per_day,
            part.minutes_per_week,
            part.minutes_per_month,
        )
    };
    let own = (Some(600), Some(3000), Some(12900));
    let flag = |v: &str| format!("<UseCalendarTimePeriodsFlag>{v}</UseCalendarTimePeriodsFlag>");
    assert_eq!(minutes(""), own);
    assert_eq!(minutes(&flag("1")), own);
    assert_eq!(minutes(&flag("true")), own);
    assert_eq!(minutes(&flag("0")), (None, None, None));
    assert_eq!(minutes(&flag("false")), (None, None, None));
}

#[test]
fn pmxml_progress_mode() {
    let element = |v: &str| format!("<OutOfSequenceScheduleType>{v}</OutOfSequenceScheduleType>");
    let in_options = |v: &str| format!("<ScheduleOptions>{}</ScheduleOptions>", element(v));
    for (text, mode) in [
        ("Retained Logic", Some(ProgressMode::RetainedLogic)),
        ("Progress Override", Some(ProgressMode::ProgressOverride)),
        ("Actual Dates", Some(ProgressMode::ActualDates)),
        ("Something else", None),
    ] {
        for xml in [element(text), in_options(text)] {
            assert_eq!(read_pmxml("", &xml).properties.progress_mode, mode);
        }
    }
    assert_eq!(read_pmxml("", "").properties.progress_mode, None);
}

#[test]
fn pmxml_lag_options() {
    let calendar = |v: &str| format!("<RelationshipLagCalendar>{v}</RelationshipLagCalendar>");
    let from =
        |v: &str| format!("<StartToStartLagCalculationType>{v}</StartToStartLagCalculationType>");
    let lag = |xml: &str| {
        let p = read_pmxml("", xml).properties;
        (p.lag_calendar, p.start_to_start_lag_from)
    };
    let in_options = |xml: String| format!("<ScheduleOptions>{xml}</ScheduleOptions>");
    for (text, value) in [
        ("Predecessor Activity Calendar", LagCalendar::Predecessor),
        ("Successor Activity Calendar", LagCalendar::Successor),
        ("Project Default Calendar", LagCalendar::ProjectDefault),
        ("24 Hour Calendar", LagCalendar::TwentyFourHour),
        ("Something else", LagCalendar::Unknown),
    ] {
        assert_eq!(lag(&calendar(text)), (Some(value), None));
        assert_eq!(lag(&in_options(calendar(text))), (Some(value), None));
    }
    for (text, value) in [
        ("1", StartToStartLagFrom::EarlyStart),
        ("true", StartToStartLagFrom::EarlyStart),
        ("0", StartToStartLagFrom::ActualStart),
        ("false", StartToStartLagFrom::ActualStart),
        ("maybe", StartToStartLagFrom::Unknown),
    ] {
        assert_eq!(lag(&from(text)), (None, Some(value)));
        assert_eq!(lag(&in_options(from(text))), (None, Some(value)));
    }
    // The schedule options win over the project's own element.
    let both = calendar("24 Hour Calendar") + &in_options(calendar("Successor Activity Calendar"));
    assert_eq!(lag(&both), (Some(LagCalendar::Successor), None));
    assert_eq!(lag(""), (None, None));
    // Options that do not say leave the project's own element.
    let options_without = calendar("24 Hour Calendar") + &in_options(String::new());
    assert_eq!(
        lag(&options_without),
        (Some(LagCalendar::TwentyFourHour), None)
    );
}

#[test]
fn pmxml_activity_dates() {
    let dates = "<ExpectedFinishDate>2023-04-20T16:00:00</ExpectedFinishDate><SuspendDate>2023-04-13T08:00:00</SuspendDate><ResumeDate xsi:nil=\"true\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"/><ExternalEarlyStartDate>2023-04-12T08:00:00</ExternalEarlyStartDate><ExternalLateFinishDate>2023-04-21T16:00:00</ExternalLateFinishDate>";
    // Both A2 and its copy in the baseline get them.
    let xml = pmxml(CURRENT, "").replace("<Id>A2</Id>", &format!("<Id>A2</Id>{dates}"));
    let project = zaf_mpp::read_pmxml_bytes(xml.as_bytes()).expect("sample reads");

    let part = task(&project, "Part done");
    let start = part.external_early_start.expect("external early start");
    let finish = part.external_late_finish.expect("external late finish");
    assert_eq!(start.to_string(), "2023-04-12T08:00:00");
    assert_eq!(finish.to_string(), "2023-04-21T16:00:00");

    let count = |what: &str| {
        project
            .unread
            .iter()
            .find(|u| u.what == what)
            .map(|u| u.count)
    };
    assert_eq!(count("expected finish dates"), Some(1));
    assert_eq!(count("suspend dates"), Some(1));
    assert_eq!(count("resume dates"), None);
}

/// Values no P6 writes give an error or a project, and never a panic.
#[test]
fn odd_values_do_not_panic() {
    let xer = sample("");
    for (from, to) in [
        ("\t10\t60\t260", "\t0\t-5\tNaN"),
        ("\t10\t60\t260", "\t1e300\tinf\t1e300"),
        ("\t35\t", "\tNaN\t"),
        ("2023-04-17 16:00", "9999-12-31 23:59"),
        ("2023-04-04 08:00", "0001-01-01 00:00"),
        ("2023-04-06 08:00", "1900-01-01 00:00"),
        ("CP_Units", ""),
    ] {
        let changed = xer.replace(from, to);
        assert_ne!(changed, xer, "{from}");
        let _ = zaf_mpp::read_xer_bytes(changed.as_bytes());
    }
    let xml = pmxml(CURRENT, "");
    for cut in (0..xml.len()).step_by(97) {
        let _ = zaf_mpp::read_pmxml_bytes(&xml.as_bytes()[..cut]);
    }
    for cut in (0..xer.len()).step_by(61) {
        let _ = zaf_mpp::read_xer_bytes(&xer.as_bytes()[..cut]);
    }
}

/// Text that many rows refer to is copied for each, so a small file could ask
/// for any amount of memory.
#[test]
fn repeated_text_is_limited() {
    let long = "x".repeat(200_000);
    let kind = |xer: String| {
        let result = zaf_mpp::read_xer_bytes(xer.as_bytes());
        result.map(|_| ()).map_err(|e| e.kind())
    };
    let links = |project: &str, activity: &str, count: usize| {
        let projects = [
            "proj_id=1|proj_short_name=P|export_flag=Y".to_string(),
            format!("proj_id=2|proj_short_name={project}|export_flag=N"),
        ];
        let tasks = [
            "task_id=1|proj_id=1|task_code=A".to_string(),
            format!("task_id=2|proj_id=2|task_code={activity}"),
        ];
        let links: Vec<String> = (0..count)
            .map(|i| format!("task_pred_id={i}|task_id=1|pred_task_id=2"))
            .collect();
        let table = |name: &str, rows: &[String]| {
            table(name, &rows.iter().map(String::as_str).collect::<Vec<_>>())
        };
        String::from("ERMHDR\t19.12\r\n")
            + &table("PROJECT", &projects)
            + &table("TASK", &tasks)
            + &table("TASKPRED", &links)
    };
    assert_eq!(kind(links("Q", "B", 2000)), Ok(()));
    assert_eq!(kind(links("Q", &long, 2000)), Err("output_too_large"));
    assert_eq!(kind(links(&long, "B", 2000)), Err("output_too_large"));

    // Many rows for one project share the name of its root WBS.
    let projects = |name: &str| {
        let mut rows = vec!["proj_id=1|proj_short_name=P|export_flag=Y"];
        rows.resize(2000, "proj_id=2|proj_short_name=Q|export_flag=N");
        let wbs = format!("wbs_id=9|proj_id=2|wbs_name={name}");
        String::from("ERMHDR\t19.12\r\n")
            + &table("PROJECT", &rows)
            + &table("PROJWBS", &[&wbs])
            + &table("TASK", &["task_id=1|proj_id=1|task_code=A"])
    };
    assert_eq!(kind(projects("Name")), Ok(()));
    assert_eq!(kind(projects(&long)), Err("output_too_large"));
}
