//! Whole-reader test for an invalid name length in an MPP14 calendar
//! exception record.
//!
//! Each calendar exception record carries the length of the name that
//! follows it. Following MPXJ, a negative length stops the reading of
//! further exceptions for that calendar (the current one is kept, without
//! a name), and a length that runs past the end of the data ends the loop.
//! No file in the MPXJ corpus has such a value, so this test takes a real
//! MPP14 file, rewrites the name length of one calendar's first exception
//! in its calendar Var2Data stream in memory, and runs the full reader on
//! the result.
//!
//! Run `scripts/fetch-test-data.sh` first; the test skips cleanly if the
//! corpus has not been fetched.

use std::io::{Cursor, Read, Write};
use std::path::Path;

use zaf_mpp::container::var_meta::VarMeta;
use zaf_mpp::model::{Calendar, CalendarException, Project};

/// Its exceptions are plain ranges: one that repeats becomes several.
const FIXTURE: &str = "calendar/multi-day-exceptions/multi-day-exceptions-project2010-mpp14.mpp";
const CALENDAR_DIR: &str = "/   114/TBkndCal";
const CALENDAR_DATA_TYPE: i32 = 8;
/// Day hours (420 bytes) and the exception count (4 bytes) come first.
const FIRST_EXCEPTION: usize = 424;
const NAME_LENGTH_OFFSET: usize = 88;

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
    cf.open_stream(format!("{CALENDAR_DIR}/{name}"))
        .expect("open stream")
        .read_to_end(&mut out)
        .expect("read stream");
    out
}

/// A copy of `file` with the calendar Var2Data stream replaced.
fn with_calendar_var_data(file: &[u8], var_data: &[u8]) -> Vec<u8> {
    let mut cf = cfb::CompoundFile::open(Cursor::new(file.to_vec())).expect("open compound file");
    let mut stream = cf
        .create_stream(format!("{CALENDAR_DIR}/Var2Data"))
        .expect("replace stream");
    stream.write_all(var_data).expect("write stream");
    drop(stream);
    cf.flush().expect("flush compound file");
    cf.into_inner().into_inner()
}

fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("serialise")
}

/// The first calendar with at least two exceptions, and the position in
/// the calendar Var2Data stream of its first exception's name length.
fn target(file: &[u8], project: &Project) -> (usize, usize) {
    let var_meta = VarMeta::parse(&read_stream(file, "VarMeta")).expect("parse VarMeta");
    let var_data = read_stream(file, "Var2Data");
    let index = project
        .calendars
        .iter()
        .position(|c| c.exceptions.len() >= 2)
        .expect("a calendar with two or more exceptions");
    let calendar = &project.calendars[index];
    let item = var_meta
        .offset(calendar.unique_id, CALENDAR_DATA_TYPE)
        .expect("calendar data offset") as usize;
    let size = i32::from_le_bytes(var_data[item..item + 4].try_into().unwrap()) as usize;
    let data = item + 4;
    let count = i16::from_le_bytes(var_data[data + 420..data + 422].try_into().unwrap());
    assert_eq!(count as usize, calendar.exceptions.len());
    assert!(size > FIRST_EXCEPTION + 92);
    (index, data + FIRST_EXCEPTION + NAME_LENGTH_OFFSET)
}

/// Reads `file` with the given name length written into the target record.
fn read_with_name_length(file: &[u8], position: usize, name_length: i32) -> Project {
    let mut var_data = read_stream(file, "Var2Data");
    var_data[position..position + 4].copy_from_slice(&name_length.to_le_bytes());
    zaf_mpp::read_project_bytes(&with_calendar_var_data(file, &var_data))
        .expect("read modified file")
}

fn same_dates_and_hours(after: &CalendarException, before: &CalendarException) {
    assert_eq!(json(&after.from_date), json(&before.from_date));
    assert_eq!(json(&after.to_date), json(&before.to_date));
    assert_eq!(json(&after.ranges), json(&before.ranges));
    assert_eq!(after.working, before.working);
}

/// Everything except the target calendar's exceptions is unchanged.
fn rest_unchanged(after: &Project, before: &Project, index: usize) {
    let strip = |p: &Project| {
        let mut p = p.clone();
        p.calendars[index] = Calendar {
            exceptions: Vec::new(),
            ..p.calendars[index].clone()
        };
        json(&p)
    };
    assert_eq!(strip(after), strip(before));
}

#[test]
fn negative_exception_name_length_keeps_first_exception_and_stops() {
    let Some(file) = fixture_bytes() else {
        return;
    };
    let original = zaf_mpp::read_project_bytes(&file).expect("read original");
    let (index, position) = target(&file, &original);
    let before = &original.calendars[index].exceptions;

    for name_length in [-4, -1, i32::MIN] {
        let modified = read_with_name_length(&file, position, name_length);
        let after = &modified.calendars[index].exceptions;
        assert_eq!(after.len(), 1, "name length {name_length}");
        assert_eq!(after[0].name, None);
        same_dates_and_hours(&after[0], &before[0]);
        rest_unchanged(&modified, &original, index);
    }
}

#[test]
fn oversized_exception_name_length_stops_without_overflow() {
    let Some(file) = fixture_bytes() else {
        return;
    };
    let original = zaf_mpp::read_project_bytes(&file).expect("read original");
    let (index, position) = target(&file, &original);
    let before = &original.calendars[index].exceptions;

    for name_length in [i32::MAX, i32::MAX - 3, 0x0100_0000] {
        let modified = read_with_name_length(&file, position, name_length);
        let after = &modified.calendars[index].exceptions;
        assert_eq!(after.len(), 1, "name length {name_length}");
        assert!(before[0].name.is_some());
        assert_eq!(after[0].name, before[0].name);
        same_dates_and_hours(&after[0], &before[0]);
        rest_unchanged(&modified, &original, index);
    }
}
