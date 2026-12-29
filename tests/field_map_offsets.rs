//! Whole-reader tests for field map offsets that lie outside a record.
//!
//! An MPP14 file stores the position of each field in its field maps.
//! Following MPXJ, a position past the end of a record means the value is
//! absent. No file in the MPXJ corpus has such a position, so these tests
//! take a real MPP14 file, rewrite one field's position in the project
//! Props stream in memory, and run the full reader on the result.
//!
//! Run `scripts/fetch-test-data.sh` first; the tests skip cleanly if the
//! corpus has not been fetched.

use std::io::{Cursor, Read, Write};
use std::path::Path;

use zaf_mpp::container::props::Props;
use zaf_mpp::model::Project;

const FIXTURE: &str = "mpp14task-from2013.mpp";
const PROPS: &str = "/   114/Props";
const TASK_FIELD_MAP: i32 = 131092;
const RESOURCE_FIELD_MAP: i32 = 131093;
const ASSIGNMENT_FIELD_MAP: i32 = 131095;
const ENTRY_SIZE: usize = 28;
/// Offsets of -2, -8 and i16::MIN when read as signed values.
const OUTSIDE: [u16; 3] = [0xFFFE, 0xFFF8, 0x8000];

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

/// Reads `file` with the fixed offset of field `legacy_id` in the field map
/// under `key` replaced.
fn read_with_offset(file: &[u8], key: i32, legacy_id: i32, offset: u16) -> Project {
    let mut cf = cfb::CompoundFile::open(Cursor::new(file.to_vec())).expect("open compound file");
    let mut bytes = Vec::new();
    cf.open_stream(PROPS)
        .expect("open Props")
        .read_to_end(&mut bytes)
        .expect("read Props");

    let props = Props::parse(&bytes);
    let map = props.byte_array(key).expect("field map").to_vec();
    let start = bytes
        .windows(map.len())
        .position(|w| w == map)
        .expect("field map position");
    let entry = map
        .chunks_exact(ENTRY_SIZE)
        .position(|e| {
            i32::from_le_bytes(e[12..16].try_into().unwrap()) & 0xFFFF == legacy_id
                && e[4..6] != [0xFF, 0xFF]
        })
        .expect("fixed field entry");
    let at = start + entry * ENTRY_SIZE + 4;
    bytes[at..at + 2].copy_from_slice(&offset.to_le_bytes());

    let mut stream = cf.create_stream(PROPS).expect("replace Props");
    stream.write_all(&bytes).expect("write Props");
    drop(stream);
    cf.flush().expect("flush compound file");
    zaf_mpp::read_project_bytes(&cf.into_inner().into_inner()).expect("read modified file")
}

fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("serialise")
}

#[test]
fn assignment_field_outside_the_record_is_absent() {
    const START: i32 = 20;
    let Some(file) = fixture_bytes() else {
        return;
    };
    let mut expected = zaf_mpp::read_project_bytes(&file).expect("read original");
    assert!(expected.assignments.iter().any(|a| a.start.is_some()));
    for assignment in &mut expected.assignments {
        assignment.start = None;
    }
    for offset in OUTSIDE {
        let modified = read_with_offset(&file, ASSIGNMENT_FIELD_MAP, START, offset);
        assert_eq!(json(&modified), json(&expected), "offset {offset:#x}");
    }
}

/// MPXJ drops a task or resource record that is too short for the fields
/// its map places in the first data block, so no such record is kept.
#[test]
fn records_too_short_for_the_field_map_are_dropped() {
    const TASK_ID: i32 = 23;
    const RESOURCE_ID: i32 = 0;
    let Some(file) = fixture_bytes() else {
        return;
    };
    let original = zaf_mpp::read_project_bytes(&file).expect("read original");
    assert!(!original.tasks.is_empty() && !original.resources.is_empty());
    for offset in OUTSIDE {
        let modified = read_with_offset(&file, TASK_FIELD_MAP, TASK_ID, offset);
        assert!(modified.tasks.is_empty(), "offset {offset:#x}");
        assert_eq!(json(&modified.resources), json(&original.resources));

        let modified = read_with_offset(&file, RESOURCE_FIELD_MAP, RESOURCE_ID, offset);
        assert!(modified.resources.is_empty(), "offset {offset:#x}");
        assert_eq!(json(&modified.tasks), json(&original.tasks));
    }
}
