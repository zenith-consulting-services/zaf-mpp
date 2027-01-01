//! Repeating calendar exceptions and the calendar record layout, against
//! real files saved by Project 2010, 2013 and 2016 and expected values from
//! MPXJ's JUnit tests. Run `scripts/fetch-test-data.sh` first; the tests
//! skip cleanly if the corpus has not been fetched.

use std::path::Path;

use zaf_mpp::model::{Calendar, Project};
use zaf_mpp::util::MppDate;

fn read(name: &str) -> Option<Project> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/mpxj/junit/data")
        .join(name);
    if !path.exists() {
        eprintln!("skipping: {} not found", path.display());
        return None;
    }
    Some(zaf_mpp::read_mpp(&path).unwrap_or_else(|e| panic!("{name}: {e}")))
}

fn calendar<'a>(project: &'a Project, name: &str) -> &'a Calendar {
    let found = project
        .calendars
        .iter()
        .find(|c| c.name.as_deref() == Some(name));
    found.unwrap_or_else(|| panic!("no calendar named {name}"))
}

/// Whether `date` is a working day: the first exception that covers it,
/// else the weekday (given as Sunday = 0), on the calendar or its base.
fn works(project: &Project, calendar: &Calendar, date: MppDate, weekday: usize) -> bool {
    let covering = calendar.exceptions.iter().find(|e| {
        e.from_date.is_some_and(|from| from <= date) && e.to_date.is_some_and(|to| to >= date)
    });
    if let Some(exception) = covering {
        return exception.working;
    }
    if let Some(day) = &calendar.days[weekday] {
        return day.working;
    }
    let base = calendar.base_calendar_unique_id;
    let base = project
        .calendars
        .iter()
        .find(|c| Some(c.unique_id) == base)
        .expect("a day with no hours has a base calendar");
    works(project, base, date, weekday)
}

/// Ported from `RecurringExceptionsTest.testRecurringExceptions`
/// (src/test/java/org/mpxj/junit/calendar/RecurringExceptionsTest.java).
#[test]
fn repeating_exceptions_fall_on_the_dates_project_shows() {
    #[rustfmt::skip]
    let expected: &[(&str, &[&str])] = &[
        ("Daily 2", &["2000-02-01", "2000-02-04", "2000-02-07", "2000-02-10"]),
        ("Daily 3", &["2000-03-01", "2000-03-06", "2000-03-11", "2000-03-16", "2000-03-21"]),
        ("Daily 4", &["2000-04-01", "2000-04-08", "2000-04-15", "2000-04-22", "2000-04-29", "2000-05-06"]),
        ("Weekly 1 Monday", &["2001-01-01", "2001-01-08", "2001-01-15"]),
        ("Weekly 2 Tuesday", &["2001-01-02", "2001-01-16", "2001-01-30", "2001-02-13"]),
        ("Weekly 3 Wednesday", &["2001-01-03", "2001-01-24", "2001-02-14", "2001-03-07", "2001-03-28"]),
        ("Weekly 4 Thursday", &["2001-01-04", "2001-02-01", "2001-03-01", "2001-03-29", "2001-04-26", "2001-05-24"]),
        ("Weekly 5 Friday", &["2001-01-05", "2001-02-09", "2001-03-16", "2001-04-20", "2001-05-25", "2001-06-29", "2001-08-03"]),
        ("Weekly 6 Saturday", &["2001-01-06", "2001-02-17", "2001-03-31", "2001-05-12", "2001-06-23", "2001-08-04", "2001-09-15", "2001-10-27"]),
        ("Weekly 7 Sunday", &["2001-02-18", "2001-04-08", "2001-05-27", "2001-07-15", "2001-09-02", "2001-10-21", "2001-12-09", "2002-01-27", "2002-03-17"]),
        ("Monthly Relative 6", &["2002-01-05", "2002-08-03", "2003-03-01", "2003-10-04", "2004-05-01", "2004-12-04", "2005-07-02", "2006-02-04"]),
        ("Monthly Relative 1", &["2002-01-07", "2002-03-04", "2002-05-06"]),
        ("Monthly Relative 2", &["2002-01-08", "2002-04-09", "2002-07-09", "2002-10-08"]),
        ("Monthly Relative 7", &["2002-01-13", "2002-09-08", "2003-05-11", "2004-01-11", "2004-09-12", "2005-05-08", "2006-01-08", "2006-09-10", "2007-05-13"]),
        ("Monthly Relative 3", &["2002-01-16", "2002-05-15", "2002-09-18", "2003-01-15", "2003-05-21"]),
        ("Monthly Relative 4", &["2002-01-24", "2002-06-27", "2002-11-28", "2003-04-24", "2003-09-25", "2004-02-26"]),
        ("Monthly Relative 5", &["2002-01-25", "2002-07-26", "2003-01-31", "2003-07-25", "2004-01-30", "2004-07-30", "2005-01-28"]),
        ("Monthly Absolute 1", &["2003-01-01", "2003-03-01", "2003-05-01"]),
        ("Monthly Absolute 2", &["2003-01-04", "2003-06-04", "2003-11-04", "2004-04-04", "2004-09-04", "2005-02-04"]),
        ("Yearly Relative 1", &["2004-03-02", "2005-03-01", "2006-03-07", "2007-03-06"]),
        ("Yearly Relative 2", &["2004-04-14", "2005-04-13", "2006-04-12", "2007-04-11", "2008-04-09"]),
        ("Yearly Relative 3", &["2004-05-20", "2005-05-19", "2006-05-18", "2007-05-17", "2008-05-15", "2009-05-21"]),
        ("Yearly Absolute 1", &["2005-02-01", "2006-02-01", "2007-02-01"]),
        ("Yearly Absolute 2", &["2005-03-02", "2006-03-02", "2007-03-02", "2008-03-02"]),
        ("Yearly Absolute 3", &["2005-04-03", "2006-04-03", "2007-04-03", "2008-04-03", "2009-04-03"]),
        ("Recurring Working", &["2010-01-02", "2010-02-06", "2010-03-06"]),
    ];
    for version in ["2010", "2013", "2016"] {
        let Some(project) = read(&format!(
            "generated/calendar-recurring-exceptions/calendar-recurring-exceptions-project{version}-mpp14.mpp"
        )) else {
            return;
        };
        let standard = calendar(&project, "Standard");
        // MPXJ lists the dates of each exception. Here a day has only the
        // exception that applies, so the two that fall on 1 March 2003 give
        // one.
        let mut days: Vec<&str> = expected.iter().flat_map(|(_, d)| *d).copied().collect();
        let count = days.len();
        days.sort_unstable();
        days.dedup();
        assert_eq!(days.len(), count - 1);
        let mut found = Vec::new();
        for exception in &standard.exceptions[1..] {
            let name = exception.name.as_deref().expect("name");
            let day = exception.from_date.expect("from date").to_string();
            assert_eq!(exception.from_date, exception.to_date, "{version} {name}");
            let working = name == "Recurring Working";
            assert_eq!(exception.working, working, "{version} {name}");
            let (_, dates) = expected
                .iter()
                .find(|(n, _)| *n == name)
                .expect("known name");
            assert!(dates.contains(&day.as_str()), "{version} {name} {day}");
            found.push(day);
        }
        assert_eq!(found, days, "{version}");
        // Every day for three days stays one range.
        let first = &standard.exceptions[0];
        assert_eq!(first.name.as_deref(), Some("Daily 1"));
        assert_eq!(first.from_date, Some(MppDate::new(2000, 1, 1)));
        assert_eq!(first.to_date, Some(MppDate::new(2000, 1, 3)));
    }
}

/// Ported from `CalendarExceptionPrecedenceTest`
/// (src/test/java/org/mpxj/junit/CalendarExceptionPrecedenceTest.java).
/// All the dates are Fridays.
#[test]
fn overlapping_exceptions_follow_projects_order() {
    let friday = |project: &Project, year, month, day| {
        let name = project.properties.default_calendar_name.as_deref();
        let calendar = calendar(project, name.expect("a default calendar"));
        works(project, calendar, MppDate::new(year, month, day), 5)
    };
    let Some(project) = read("calendar-exception-precedence.mpp") else {
        return;
    };
    for (month, day, working) in [
        (7, 8, false),
        (7, 15, true),
        (7, 22, true),
        (7, 29, true),
        (8, 5, true),
        (8, 12, true),
        (8, 19, true),
        (8, 26, true),
        (9, 2, true),
        (9, 9, true),
        (9, 16, false),
        (9, 23, true),
        (9, 30, true),
    ] {
        assert_eq!(friday(&project, 2022, month, day), working, "{month}-{day}");
    }
    for kind in ["daily", "weekly", "monthly", "yearly"] {
        let project = read(&format!("calendar-exception-precedence-{kind}.mpp")).unwrap();
        assert!(!friday(&project, 2023, 5, 12), "{kind}");
    }
}

/// Files saved by Project 2013 and later keep the calendar ID last in each
/// record. Every one in the corpus must have its default calendar, and no
/// calendar may point at a base that is not there.
#[test]
fn every_file_has_its_default_calendar() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/mpxj/junit/data");
    if !root.exists() {
        eprintln!("skipping: corpus not fetched");
        return;
    }
    let mut folders = vec![root];
    let (mut files, mut recent) = (0, 0);
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("read folder") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "mpp") {
                continue;
            }
            let Ok(project) = zaf_mpp::read_mpp(&path) else {
                continue;
            };
            files += 1;
            recent += usize::from(project.properties.application_version > Some(14));
            if let Some(name) = project.properties.default_calendar_name.as_deref() {
                assert!(
                    project
                        .calendars
                        .iter()
                        .any(|c| c.name.as_deref() == Some(name)),
                    "{}: no calendar {name}",
                    path.display()
                );
            }
            for c in &project.calendars {
                if let Some(base) = c.base_calendar_unique_id {
                    assert!(
                        project.calendars.iter().any(|b| b.unique_id == base),
                        "{}: calendar {} has no base {base}",
                        path.display(),
                        c.unique_id
                    );
                }
            }
        }
    }
    assert!(files > 100 && recent > 50, "{files} files, {recent} recent");
}
