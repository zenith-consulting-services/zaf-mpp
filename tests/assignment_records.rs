//! Whole-reader test for the MPP14 assignment record checks MPXJ applies:
//! a record whose FixedMeta slot is flagged deleted, a record for a task
//! that was not read, and a repeat of a task and resource pair already read
//! are all skipped.
//!
//! Takes a real MPP14 file, appends records to its assignment FixedMeta and
//! FixedData streams in memory, and runs the full reader on the result. A
//! live record for a new task and resource pair is appended as well, to
//! show appended records are reached at all.
//!
//! Run `scripts/fetch-test-data.sh` first; the test skips cleanly if the
//! corpus has not been fetched.

use std::io::{Cursor, Read, Write};
use std::path::Path;

use zaf_mpp::model::{Assignment, Project};

const FIXTURE: &str =
    "generated/assignment-assignments/assignment-assignments-project2013-mpp14.mpp";
const ASSIGNMENT_DIR: &str = "/   114/TBkndAssn";
const META_HEADER: usize = 16;
const META_ITEM: usize = 34;
const RECORD: usize = 110;

fn fixture_bytes() -> Option<Vec<u8>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/mpxj/junit/data")
        .join(FIXTURE);
    if path.exists() {
        Some(std::fs::read(path).expect("read fixture"))
    } else {
        eprintln!(
            "skipping: {} not found, run scripts/fetch-test-data.sh first",
            path.display()
        );
        None
    }
}

fn read_stream(file: &[u8], name: &str) -> Vec<u8> {
    let mut cf = cfb::CompoundFile::open(Cursor::new(file)).expect("open compound file");
    let mut out = Vec::new();
    cf.open_stream(format!("{ASSIGNMENT_DIR}/{name}"))
        .expect("open stream")
        .read_to_end(&mut out)
        .expect("read stream");
    out
}

/// A copy of `file` with the assignment FixedMeta and FixedData streams
/// replaced.
fn with_assignment_streams(file: &[u8], meta: &[u8], data: &[u8]) -> Vec<u8> {
    let mut cf = cfb::CompoundFile::open(Cursor::new(file.to_vec())).expect("open compound file");
    for (name, bytes) in [("FixedMeta", meta), ("FixedData", data)] {
        let mut stream = cf
            .create_stream(format!("{ASSIGNMENT_DIR}/{name}"))
            .expect("replace stream");
        stream.write_all(bytes).expect("write stream");
    }
    cf.flush().expect("flush compound file");
    cf.into_inner().into_inner()
}

fn get_int(data: &[u8], offset: usize) -> i32 {
    i32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn put_int(data: &mut [u8], offset: usize, value: i32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn by_uid(project: &Project, unique_id: i32) -> Option<&Assignment> {
    project
        .assignments
        .iter()
        .find(|a| a.unique_id == unique_id)
}

#[test]
fn deleted_missing_task_and_repeated_pair_records_are_skipped() {
    let Some(file) = fixture_bytes() else {
        return;
    };
    let original = zaf_mpp::read_project_bytes(&file).expect("read original");
    let first = original
        .assignments
        .first()
        .expect("fixture has assignments");
    let task = first.task_unique_id;
    let resource = first.resource_unique_id.expect("assigned resource");
    // A task and resource pair the file does not already assign.
    let (other_task, other_resource) = original
        .tasks
        .iter()
        .map(|t| t.unique_id)
        .filter(|&u| u > 0)
        .flat_map(|t| {
            original
                .resources
                .iter()
                .map(move |r| (t, r.unique_id))
                .filter(|&(_, r)| r > 0)
        })
        .find(|&(t, r)| {
            !original
                .assignments
                .iter()
                .any(|a| a.task_unique_id == t && a.resource_unique_id == Some(r))
        })
        .expect("an unassigned task and resource pair");
    let missing_task = original.tasks.iter().map(|t| t.unique_id).max().unwrap() + 1000;

    let meta = read_stream(&file, "FixedMeta");
    let mut data = read_stream(&file, "FixedData");
    assert_eq!((meta.len() - META_HEADER) % META_ITEM, 0);
    assert_eq!(data.len() % RECORD, 0);

    // The live slot and record of the first assignment, used as templates.
    // The fixture uses the default field offsets: unique ID at 0, task at 4,
    // resource at 8, work at 54.
    let slots: Vec<&[u8]> = meta[META_HEADER..].chunks_exact(META_ITEM).collect();
    let template_slot = slots
        .iter()
        .find(|s| {
            s[0] == 0 && {
                let off = get_int(s, 4) as usize;
                get_int(&data[off..off + RECORD], 0) == first.unique_id
            }
        })
        .expect("slot of the first assignment")
        .to_vec();
    let template_offset = get_int(&template_slot, 4) as usize;
    let template = data[template_offset..template_offset + RECORD].to_vec();
    assert_eq!(get_int(&template, 4), task);
    assert_eq!(get_int(&template, 8), resource);

    // (unique ID, task, resource, deleted)
    let appended = [
        (9001, other_task, other_resource, true),
        (9002, missing_task, resource, false),
        (9003, task, resource, false),
        (9004, other_task, other_resource, false),
    ];
    let mut new_meta = meta.clone();
    for &(unique_id, task_uid, resource_uid, deleted) in &appended {
        let mut record = template.clone();
        put_int(&mut record, 0, unique_id);
        put_int(&mut record, 4, task_uid);
        put_int(&mut record, 8, resource_uid);
        // Different work from the template, so a repeat that replaced the
        // first record would show.
        record[54..62].copy_from_slice(&123_456.0f64.to_le_bytes());
        let mut slot = template_slot.clone();
        slot[0] = if deleted { 2 } else { 0 };
        put_int(&mut slot, 4, data.len() as i32);
        data.extend_from_slice(&record);
        new_meta.extend_from_slice(&slot);
    }
    let count = ((new_meta.len() - META_HEADER) / META_ITEM) as i32;
    put_int(&mut new_meta, 8, count);

    let rewritten = with_assignment_streams(&file, &new_meta, &data);
    let project = zaf_mpp::read_project_bytes(&rewritten).expect("read rewritten");

    assert!(by_uid(&project, 9001).is_none(), "deleted record read");
    assert!(
        by_uid(&project, 9002).is_none(),
        "record for a missing task read"
    );
    assert!(
        by_uid(&project, 9003).is_none(),
        "repeated task and resource pair read"
    );
    let live = by_uid(&project, 9004).expect("appended live record read");
    assert_eq!(live.task_unique_id, other_task);
    assert_eq!(live.resource_unique_id, Some(other_resource));

    // Everything the original file had is unchanged, in the same order,
    // and the first record of the repeated pair keeps its own values.
    assert_eq!(
        serde_json::to_string(&project.assignments[..original.assignments.len()]).unwrap(),
        serde_json::to_string(&original.assignments).unwrap()
    );
    assert_eq!(project.assignments.len(), original.assignments.len() + 1);
}
