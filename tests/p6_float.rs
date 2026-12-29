//! Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
//! version 2.1 or later.
//!
//! Float and the critical flag of PMXML activities, compared with the
//! values MPXJ 16.12.2 gives for the same files. See
//! `tests/fixtures/pmxml-float/README.md` for how those were produced.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use zaf_mpp::model::Task;
use zaf_mpp::Project;

/// Start, finish, total and free float in hours, and critical.
#[derive(Debug, Clone, Copy)]
struct Float {
    start: Option<f64>,
    finish: Option<f64>,
    total: Option<f64>,
    free: Option<f64>,
    critical: bool,
}

impl PartialEq for Float {
    fn eq(&self, other: &Self) -> bool {
        let same = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() < 1e-9,
            (a, b) => a.is_none() && b.is_none(),
        };
        same(self.start, other.start)
            && same(self.finish, other.finish)
            && same(self.total, other.total)
            && same(self.free, other.free)
            && self.critical == other.critical
    }
}

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pmxml-float")
}

fn read(file: &str) -> Project {
    zaf_mpp::read_pmxml(folder().join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

fn float(task: &Task) -> Float {
    Float {
        start: task.start_slack.map(|d| d.value),
        finish: task.finish_slack.map(|d| d.value),
        total: task.total_slack.map(|d| d.value),
        free: task.free_slack.map(|d| d.value),
        critical: task.critical,
    }
}

fn floats(project: &Project) -> BTreeMap<i32, Float> {
    project
        .tasks
        .iter()
        .filter(|t| !t.summary)
        .map(|t| (t.unique_id, float(t)))
        .collect()
}

/// MPXJ's values by file and activity. A file it cannot read has none.
fn expected() -> BTreeMap<String, BTreeMap<i32, Float>> {
    let text = std::fs::read_to_string(folder().join("expected.tsv")).expect("expected.tsv");
    let mut files: BTreeMap<String, BTreeMap<i32, Float>> = BTreeMap::new();
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split('\t').collect();
        let file = files.entry(fields[0].to_string()).or_default();
        if fields[1] == "FAILED" {
            continue;
        }
        let hours = |i: usize| (fields[i] != "-").then(|| fields[i].parse::<f64>().expect("hours"));
        file.insert(
            fields[1].parse().expect("activity"),
            Float {
                start: hours(2),
                finish: hours(3),
                total: hours(4),
                free: hours(5),
                critical: fields[6] == "true",
            },
        );
    }
    files
}

const NO_FLOAT: Float = Float {
    start: None,
    finish: None,
    total: None,
    free: None,
    critical: false,
};

/// Where this crate differs from MPXJ on purpose.
fn deliberate_difference(file: &str, activity: i32, mpxj: Float) -> Option<Float> {
    match (file, activity) {
        // Completed: MPXJ has no start and finish float, this crate has 0
        // for every format.
        (_, 108 | 248 | 303) => Some(Float {
            start: Some(0.0),
            finish: Some(0.0),
            ..mpxj
        }),
        // No early finish, no project finish, or no early start on the
        // successor: MPXJ gives a free float of 0, this crate none.
        (_, 121) | ("total-default-options.xml", _) | ("free-dates-missing.xml", _) => {
            Some(Float { free: None, ..mpxj })
        }
        // No calendar to measure on: MPXJ gives 0 for everything.
        ("no-default-calendar.xml", 111..=114) => Some(NO_FLOAT),
        _ => None,
    }
}

#[test]
fn float_matches_mpxj() {
    let mut compared = 0;
    let mut wrong = Vec::new();
    for (file, activities) in expected() {
        // MPXJ cannot read this one, does not read stored float, and
        // counts a reversed period as negative work. Tested below.
        if [
            "calendar-unreadable-period.xml",
            "stored-float.xml",
            "calendar-reversed-period.xml",
        ]
        .contains(&file.as_str())
        {
            continue;
        }
        let actual = floats(&read(&file));
        assert_eq!(
            actual.keys().collect::<Vec<_>>(),
            activities.keys().collect::<Vec<_>>(),
            "{file}"
        );
        for (id, mpxj) in activities {
            let want = deliberate_difference(&file, id, mpxj).unwrap_or(mpxj);
            compared += 1;
            if actual[&id] != want {
                wrong.push(format!("{file} {id}: want {want:?}, got {:?}", actual[&id]));
            }
        }
    }
    assert!(compared > 800, "only {compared} activities compared");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_fixture_has_expected_values() {
    let mut files: Vec<String> = std::fs::read_dir(folder())
        .expect("fixtures")
        .map(|e| e.expect("entry").file_name().into_string().expect("name"))
        .filter(|name| name.ends_with(".xml"))
        .collect();
    files.sort();
    assert_eq!(files, expected().into_keys().collect::<Vec<_>>());
}

/// Values in the file win. Start and finish float then follow from total
/// float, as for XER.
#[test]
fn stored_float_wins() {
    let actual = floats(&read("stored-float.xml"));
    let not_started = Float {
        start: Some(3.0),
        finish: Some(3.0),
        total: Some(3.0),
        free: Some(2.0),
        critical: false,
    };
    assert_eq!(actual[&102], not_started);
    assert_eq!(actual[&117], not_started);
    let started = Float {
        start: Some(0.0),
        ..not_started
    };
    assert_eq!(actual[&106], started);

    // One stored value does not stop the other being calculated.
    let text = std::fs::read_to_string(folder().join("stored-float.xml")).expect("read");
    let only_free = text.replace("<TotalFloat>3</TotalFloat>", "");
    let actual = floats(&zaf_mpp::read_pmxml_bytes(only_free.as_bytes()).expect("parse"));
    assert_eq!(
        (actual[&102].total, actual[&102].free),
        (Some(32.0), Some(2.0))
    );
    let only_total = text.replace("<FreeFloat>2</FreeFloat>", "");
    let actual = floats(&zaf_mpp::read_pmxml_bytes(only_total.as_bytes()).expect("parse"));
    assert_eq!(
        (actual[&102].total, actual[&102].free),
        (Some(3.0), Some(284.0))
    );
}

/// Longest-path projects: critical is P6's own flag, whatever the float.
/// MPXJ marks nothing critical in them.
#[test]
fn longest_path_projects_use_the_stored_flag() {
    let text = std::fs::read_to_string(folder().join("longest-path.xml")).expect("read");
    let flagged = text.replace(
        "<Id>A102</Id>",
        "<Id>A102</Id><IsLongestPath>1</IsLongestPath>",
    );
    let project = zaf_mpp::read_pmxml_bytes(flagged.as_bytes()).expect("parse");
    let critical: Vec<i32> = project
        .tasks
        .iter()
        .filter(|t| t.critical)
        .map(|t| t.unique_id)
        .collect();
    assert_eq!(critical, [102]);
    assert_eq!(floats(&project)[&102].total, Some(32.0));
    assert_eq!(floats(&project)[&101].total, Some(0.0));
}

/// A working period that ends before it starts has no time in it. With no
/// other period there is nothing to measure on. MPXJ gives -36 hours.
#[test]
fn reversed_period_has_no_working_time() {
    let actual = floats(&read("calendar-reversed-period.xml"));
    assert_eq!(actual[&458], NO_FLOAT);
}

/// MPXJ fails on the whole file; the period is skipped here.
#[test]
fn unreadable_period_is_skipped() {
    let actual = floats(&read("calendar-unreadable-period.xml"));
    assert_eq!(actual[&459].total, Some(36.0));
}

/// Values no P6 export has must not panic, overflow or take long.
#[test]
fn hostile_values_are_harmless() {
    let text = std::fs::read_to_string(folder().join("free-lag-predecessor.xml")).expect("read");
    for lag in [
        "NaN", "inf", "-inf", "1e300", "-1e300", "1e12", "-1e12", "9000000",
    ] {
        let changed = text.replace("<Lag>8</Lag>", &format!("<Lag>{lag}</Lag>"));
        assert_ne!(changed, text);
        zaf_mpp::read_pmxml_bytes(changed.as_bytes()).expect("parse");
    }
    let changed = text
        .replace("2030-03-14T", "9999-12-31T")
        .replace("2030-03-08T", "1000-01-01T");
    zaf_mpp::read_pmxml_bytes(changed.as_bytes()).expect("parse");

    // One calendar day with very many periods, measured by every activity.
    let period = "<WorkTime><Start>08:00:00</Start><Finish>11:59:00</Finish></WorkTime>";
    let changed = text.replacen(period, &period.repeat(20_000), 1);
    assert!(changed.len() > text.len() + 1_000_000);
    zaf_mpp::read_pmxml_bytes(changed.as_bytes()).expect("parse");
}

/// The PMXML files in MPXJ's own corpus, against MPXJ 16.12.2: it gives the
/// completed activities a total float of 0 and the rest, which have no
/// late dates, no total float at all. Nothing is critical.
#[test]
fn corpus_files_match_mpxj() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/mpxj/junit/data");
    for (file, activities, total, free) in [
        ("PredecessorCalendar.xml", 1, Some(0.0), Some(0.0)),
        ("ProjectDefaultCalendar.xml", 1, Some(0.0), Some(0.0)),
        ("SuccessorCalendar.xml", 1, Some(0.0), Some(0.0)),
        ("TwentyFourHourCalendar.xml", 1, Some(0.0), Some(0.0)),
        // Neither has a scheduled finish, so there is no free float here.
        // MPXJ gives 0.
        ("assignment/resource-rates-test.xml", 1, None, None),
        (
            "generated/task-percentcomplete/percent-complete-8.4.pmxml",
            12,
            None,
            None,
        ),
    ] {
        let path = corpus.join(file);
        if !path.exists() {
            eprintln!("skipping {file}: run scripts/fetch-test-data.sh first");
            continue;
        }
        let actual = floats(&zaf_mpp::read_pmxml(&path).expect("parse"));
        assert_eq!(actual.len(), activities, "{file}");
        for (id, float) in actual {
            assert_eq!(float.total, total, "{file} {id}");
            assert_eq!(float.free, free, "{file} {id}");
            assert!(!float.critical, "{file} {id}");
        }
    }
}
