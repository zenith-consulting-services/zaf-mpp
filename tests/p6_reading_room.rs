//! Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
//! version 2.1 or later.
//!
//! A whole scheduled P6 project in both formats, compared with MPXJ
//! 16.12.2 (see `tests/fixtures/p6-reading-room/README.md`), and the choice
//! between several projects in one file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use zaf_mpp::model::{RelationType, Task};
use zaf_mpp::Project;

const VARIANTS: [&str; 3] = [
    "reading-room",
    "reading-room-start-float",
    "reading-room-finish-float",
];

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/p6-reading-room")
}

fn text(file: &str) -> String {
    std::fs::read_to_string(folder().join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

fn parse(file: &str, text: &str) -> Project {
    let read = if file.ends_with(".xer") {
        zaf_mpp::read_xer_bytes(text.as_bytes())
    } else {
        zaf_mpp::read_pmxml_bytes(text.as_bytes())
    };
    read.unwrap_or_else(|e| panic!("{file}: {e}"))
}

fn activities(project: &Project) -> impl Iterator<Item = &Task> {
    project.tasks.iter().filter(|t| !t.summary)
}

/// Activity keys are 1000 plus the number in the activity's code.
fn key(code: &str) -> i32 {
    1000 + code[1..].parse::<i32>().expect("code")
}

fn critical(project: &Project) -> BTreeSet<i32> {
    activities(project)
        .filter(|t| t.critical)
        .map(|t| t.unique_id)
        .collect()
}

#[test]
fn float_and_critical_match_mpxj() {
    let expected = text("expected.tsv");
    let mut compared = 0;
    for variant in VARIANTS {
        for file in [format!("{variant}.xml"), format!("{variant}.xer")] {
            let project = parse(&file, &text(&file));
            let tasks: BTreeMap<i32, &Task> =
                activities(&project).map(|t| (t.unique_id, t)).collect();
            let rows: Vec<Vec<&str>> = expected
                .lines()
                .map(|l| l.split('\t').collect())
                .filter(|r: &Vec<&str>| r[0] == file)
                .collect();
            assert_eq!(rows.len(), 37, "{file}");
            assert_eq!(tasks.len(), 37, "{file}");
            for row in rows {
                let task = tasks[&key(row[1])];
                let hours = |i: usize| row[i].parse::<f64>().ok();
                let mut mpxj = [hours(2), hours(3), hours(4), hours(5)];
                if task.actual_finish.is_some() {
                    // Completed. MPXJ has no start and finish float from
                    // PMXML, this crate has 0. The XER has no free float
                    // for it: MPXJ gives 0, this crate none.
                    mpxj[0] = Some(0.0);
                    mpxj[1] = Some(0.0);
                    if file.ends_with(".xer") {
                        mpxj[3] = None;
                    }
                }
                let float = [
                    task.start_slack,
                    task.finish_slack,
                    task.total_slack,
                    task.free_slack,
                ];
                let context = format!("{file} {}", row[1]);
                assert_eq!(float.map(|f| f.map(|d| d.value)), mpxj, "{context}");
                assert_eq!(task.critical, row[6] == "true", "{context}");
                compared += 1;
            }
        }
    }
    assert_eq!(compared, 6 * 37);
}

#[test]
fn both_formats_give_the_same_project() {
    for variant in VARIANTS {
        let xml = parse("a.xml", &text(&format!("{variant}.xml")));
        let xer = parse("a.xer", &text(&format!("{variant}.xer")));
        assert_eq!(critical(&xml), critical(&xer), "{variant}");
        assert_eq!(xml.tasks.len(), xer.tasks.len(), "{variant}");
        for (a, b) in xml.tasks.iter().zip(&xer.tasks) {
            let context = format!("{variant} {}", a.name.as_deref().unwrap_or(""));
            assert_eq!(a.name, b.name, "{context}");
            assert_eq!(a.start, b.start, "{context}");
            assert_eq!(a.finish, b.finish, "{context}");
            assert_eq!(a.late_start, b.late_start, "{context}");
            assert_eq!(a.late_finish, b.late_finish, "{context}");
            assert_eq!(a.predecessors.len(), b.predecessors.len(), "{context}");
        }
    }
}

/// What the fixture is there for, so an edit cannot quietly lose it.
#[test]
fn the_project_covers_what_it_should() {
    let project = parse("a.xml", &text("reading-room.xml"));
    let links: Vec<_> = project.tasks.iter().flat_map(|t| &t.predecessors).collect();
    for kind in [
        RelationType::FinishStart,
        RelationType::StartStart,
        RelationType::FinishFinish,
        RelationType::StartFinish,
    ] {
        assert!(links.iter().any(|r| r.relation_type == kind), "{kind:?}");
    }
    let total = |file: &str, code: &str| {
        let project = parse(file, &text(file));
        let task = activities(&project).find(|t| t.unique_id == key(code));
        task.and_then(|t| t.total_slack).expect("float").value
    };
    // The two levels of effort tell the three float types apart.
    let of = |code| VARIANTS.map(|v| total(&format!("{v}.xml"), code));
    assert_eq!(of("R155"), [-30.0, -30.0, 16.0]);
    assert_eq!(of("R300"), [13.0, 29.0, 13.0]);

    let done = |f: fn(&Task) -> bool| activities(&project).filter(|t| f(t)).count();
    assert_eq!(done(|t| t.actual_finish.is_some()), 3);
    assert_eq!(
        done(|t| t.actual_start.is_some() && t.actual_finish.is_none()),
        2
    );
    assert_eq!(critical(&project).len(), 17);
}

/// `project` written before the fixture's own project.
fn pmxml_with(project: &str) -> String {
    text("reading-room.xml").replacen("\t<Project>", &format!("{project}\t<Project>"), 1)
}

fn pmxml_project(id: i32, external: i32, activity: bool) -> String {
    let activity = if activity {
        "<Activity><Id>X1</Id><Name>Extra</Name><ObjectId>9001</ObjectId></Activity>"
    } else {
        ""
    };
    format!(
        "<Project><External>{external}</External><Id>P{id}</Id><Name>P{id}</Name>\
         <ObjectId>{id}</ObjectId>{activity}</Project>\n"
    )
}

/// The fixture with another project's row before its own.
fn xer_with(id: i32, export_flag: &str, activity: bool) -> String {
    let xer = text("reading-room.xer");
    let mut changed = xer.replacen(
        "%R\t1\tRDRM\tY",
        &format!("%R\t{id}\tP{id}\t{export_flag}\r\n%R\t1\tRDRM\tY"),
        1,
    );
    if activity {
        changed = changed.replacen(
            "%R\t1010\t1\t",
            &format!("%R\t9001\t{id}\r\n%R\t1010\t1\t"),
            1,
        );
        assert!(changed.contains("%R\t9001"));
    }
    assert_ne!(changed, xer);
    changed
}

/// The number of activities, and whether they are the fixture's.
fn chosen(file: &str, text: &str) -> (usize, bool) {
    let project = parse(file, text);
    let count = activities(&project).count();
    let own = project.tasks.iter().any(|t| t.unique_id == key("R010"));
    (count, own)
}

#[test]
fn an_empty_first_project_is_passed_over() {
    let xml = pmxml_with(&pmxml_project(7, 0, false));
    assert_eq!(chosen("a.xml", &xml), (37, true));
    assert_eq!(chosen("a.xer", &xer_with(7, "Y", false)), (37, true));
}

#[test]
fn the_first_of_two_projects_with_activities_is_chosen() {
    let xml = pmxml_with(&pmxml_project(7, 0, true));
    assert_eq!(chosen("a.xml", &xml), (1, false));
    assert_eq!(chosen("a.xer", &xer_with(7, "Y", true)), (1, false));
}

#[test]
fn an_external_project_is_not_chosen_for_its_activities() {
    let xml = pmxml_with(&pmxml_project(7, 1, true));
    assert_eq!(chosen("a.xml", &xml), (37, true));
    assert_eq!(chosen("a.xer", &xer_with(7, "N", true)), (37, true));
}

#[test]
fn without_activities_the_first_exported_project_is_chosen() {
    let title = |file: &str, text: &str| parse(file, text).properties.title;
    let head = "<APIBusinessObjects xmlns=\"http://xmlns.oracle.com/Primavera/P6/V18.8/API/BusinessObjects\">";
    // The external project has the only activity.
    let xml = format!(
        "{head}{}{}{}</APIBusinessObjects>",
        pmxml_project(6, 1, true),
        pmxml_project(7, 0, false),
        pmxml_project(8, 0, false)
    );
    assert_eq!(title("a.xml", &xml).as_deref(), Some("P7"));
    let xer = "ERMHDR\t18.8\r\n%T\tPROJECT\r\n%F\tproj_id\tproj_short_name\texport_flag\r\n\
               %R\t6\tP6\tN\r\n%R\t7\tP7\tY\r\n%R\t8\tP8\tY\r\n\
               %T\tTASK\r\n%F\ttask_id\tproj_id\r\n%R\t9001\t6\r\n%E\r\n";
    assert_eq!(title("a.xer", xer).as_deref(), Some("P7"));
    // None is flagged for export: the first of all, as before.
    let xer = xer.replace("\tY\r\n", "\tN\r\n");
    assert_eq!(title("a.xer", &xer).as_deref(), Some("P6"));
}
