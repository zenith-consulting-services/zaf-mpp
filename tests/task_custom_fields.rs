//! Task custom fields against the MPXJ corpus: the generated
//! `task-*-mpp14.mpp` files, whose expected values come from MPXJ's own
//! tests (`src/test/java/org/mpxj/junit/task/Task*Test.java`), and two
//! real files with field aliases.
//!
//! Run `scripts/fetch-test-data.sh` first; these tests skip cleanly if the
//! corpus has not been fetched.

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use zaf_mpp::model::{CustomField, CustomFieldValue, Project, Task};
use zaf_mpp::util::TimeUnit;

const VERSIONS: [&str; 4] = ["2010", "2013", "2016", "2019"];

fn corpus_file(name: &str) -> Option<PathBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/mpxj/junit/data")
        .join(name);
    if path.exists() {
        Some(path)
    } else {
        eprintln!(
            "skipping: {} not found, run scripts/fetch-test-data.sh first",
            path.display()
        );
        None
    }
}

/// Each `generated/task-<kind>/task-<kind>-project<version>-mpp14.mpp`
/// that exists, parsed.
fn generated(kind: &str, versions: &[&str]) -> Vec<(String, Project)> {
    versions
        .iter()
        .filter_map(|v| {
            let name = format!("generated/task-{kind}/task-{kind}-project{v}-mpp14.mpp");
            let path = corpus_file(&name)?;
            Some((name, zaf_mpp::read_mpp(path).expect("parse")))
        })
        .collect()
}

fn task_by_id(project: &Project, id: i32) -> &Task {
    project
        .tasks
        .iter()
        .find(|t| t.id == id)
        .unwrap_or_else(|| panic!("no task with id {id}"))
}

/// A task's fields as `(field, value)`, ignoring aliases.
fn values(task: &Task) -> Vec<(&str, &CustomFieldValue)> {
    task.custom_fields
        .iter()
        .map(|f| (f.field.as_str(), &f.value))
        .collect()
}

fn text(s: &str) -> CustomFieldValue {
    CustomFieldValue::Text(s.to_string())
}

/// Every task named `<prefix><n>` (n = 1..=count, ids 1..=count) has
/// exactly one custom field, `<prefix><n>`, with `expected(n)`.
fn check_one_field_per_task(
    kind: &str,
    prefix: &str,
    count: i32,
    expected: impl Fn(i32) -> String,
) {
    for (name, project) in generated(kind, &VERSIONS) {
        for n in 1..=count {
            let task = task_by_id(&project, n);
            let field = format!("{prefix}{n}");
            assert_eq!(task.name.as_deref(), Some(field.as_str()), "{name}");
            let got: Vec<(String, String)> = task
                .custom_fields
                .iter()
                .map(|f| (f.field.clone(), render(&f.value)))
                .collect();
            assert_eq!(got, vec![(field, expected(n))], "{name} task {n}");
        }
    }
}

/// A value as compact text, for comparing against expectations.
fn render(value: &CustomFieldValue) -> String {
    serde_json::to_string(value).expect("serialise")
}

#[test]
fn text_fields() {
    check_one_field_per_task("text", "Text", 30, |n| {
        format!(r#"{{"type":"text","value":"{n}"}}"#)
    });
}

/// MPXJ's DATES table: day n of January 2014, at 8 + n o'clock.
fn generated_date(n: i32) -> String {
    format!(
        r#"{{"type":"date","value":"2014-01-{n:02}T{:02}:00:00"}}"#,
        8 + n
    )
}

#[test]
fn start_finish_and_date_fields() {
    check_one_field_per_task("starts", "Start", 10, generated_date);
    check_one_field_per_task("finishes", "Finish", 10, generated_date);
    check_one_field_per_task("dates", "Date", 10, generated_date);
}

#[test]
fn number_and_cost_fields() {
    check_one_field_per_task("numbers", "Number", 20, |n| {
        format!(r#"{{"type":"number","value":{n}.0}}"#)
    });
    check_one_field_per_task("costs", "Cost", 10, |n| {
        format!(r#"{{"type":"cost","value":{n}.0}}"#)
    });
}

#[test]
fn flag_fields() {
    check_one_field_per_task("flags", "Flag", 20, |_| {
        r#"{"type":"flag","value":true}"#.to_string()
    });
}

#[test]
fn flag_fields_in_task_flags_files() {
    // MppTaskFlagsTest: tasks 42-61 are named Flag1-Flag20 and have only
    // that flag set.
    for file in [
        "taskFlags-mpp14Project2010.mpp",
        "taskFlags-mpp14Project2013.mpp",
    ] {
        let Some(path) = corpus_file(file) else {
            return;
        };
        let project = zaf_mpp::read_mpp(path).expect("parse");
        for n in 1..=20 {
            let task = project
                .tasks
                .iter()
                .find(|t| t.unique_id == 41 + n)
                .expect("flag task");
            let field = format!("Flag{n}");
            assert_eq!(task.name.as_deref(), Some(field.as_str()), "{file}");
            assert_eq!(
                values(task),
                vec![(field.as_str(), &CustomFieldValue::Flag(true))],
                "{file}"
            );
        }
    }
}

#[test]
fn duration_fields() {
    const UNITS: [TimeUnit; 10] = [
        TimeUnit::Minutes,
        TimeUnit::Hours,
        TimeUnit::Days,
        TimeUnit::Weeks,
        TimeUnit::Months,
        TimeUnit::ElapsedMinutes,
        TimeUnit::ElapsedHours,
        TimeUnit::ElapsedDays,
        TimeUnit::ElapsedWeeks,
        TimeUnit::ElapsedMonths,
    ];
    check_one_field_per_task("durations", "Duration", 10, |n| {
        format!(r#"{{"type":"duration","value":{{"value":{n}.0,"units":"Days"}}}}"#)
    });
    // TaskDurationsTest: from task 11, ten tasks per field, one per unit,
    // each one unit long.
    for (name, project) in generated("durations", &VERSIONS) {
        let mut id = 11;
        for n in 1..=10 {
            for (i, units) in UNITS.iter().enumerate() {
                let task = task_by_id(&project, id);
                let field = format!("Duration{n}");
                assert_eq!(
                    task.name.as_deref(),
                    Some(format!("{field} - Task {i}").as_str()),
                    "{name}"
                );
                let CustomFieldValue::Duration(d) = &task.custom_fields[0].value else {
                    panic!("{name} task {id}: not a duration");
                };
                assert_eq!(task.custom_fields.len(), 1, "{name} task {id}");
                assert_eq!(task.custom_fields[0].field, field, "{name} task {id}");
                assert_eq!((d.value, d.units), (1.0, *units), "{name} task {id}");
                id += 1;
            }
        }
    }
}

#[test]
fn outline_code_fields() {
    // TaskOutlineCodesTest: tasks 1-10 have a top-level value, tasks 11-20
    // a second-level one.
    for (name, project) in generated("outlinecodes", &["2010", "2013"]) {
        for n in 1..=10 {
            for (id, path) in [(n, format!("OC{n}A")), (n + 10, format!("OC{n}A.OC{n}B"))] {
                let task = task_by_id(&project, id);
                let field = format!("Outline Code{n}");
                assert_eq!(task.name.as_deref(), Some(field.as_str()), "{name}");
                assert_eq!(
                    values(task),
                    vec![(field.as_str(), &CustomFieldValue::OutlineCode(path))],
                    "{name} task {id}"
                );
            }
        }
    }
}

#[test]
fn text_values_are_not_custom_fields() {
    // Start, finish and duration text are task fields, not custom fields.
    for (name, project) in generated("textvalues", &VERSIONS) {
        for task in &project.tasks {
            assert!(task.custom_fields.is_empty(), "{name} {:?}", task.name);
        }
    }
}

fn field<'t>(task: &'t Task, name: &str) -> &'t CustomField {
    task.custom_fields
        .iter()
        .find(|f| f.field == name)
        .unwrap_or_else(|| panic!("task {:?} has no {name}", task.name))
}

#[test]
fn aliases() {
    if let Some(path) = corpus_file("generated/task-baselines/sf259.mpp") {
        let project = zaf_mpp::read_mpp(path).expect("parse");
        let task = task_by_id(&project, 1);
        for (name, alias, value) in [
            ("Text1", "Pk", "31"),
            ("Text3", "Classe", "Parada"),
            ("Text4", "Especialidade", "67"),
        ] {
            let f = field(task, name);
            assert_eq!(f.alias.as_deref(), Some(alias));
            assert_eq!(f.value, text(value));
        }
        // A field without an alias.
        let task = task_by_id(&project, 5);
        assert_eq!(field(task, "Number2").alias, None);
        assert_eq!(field(task, "Number3").alias.as_deref(), Some("Situação"));
    }
    if let Some(path) = corpus_file("assignment/assignment-deletion/sf248.mpp") {
        let project = zaf_mpp::read_mpp(path).expect("parse");
        // Two tasks have ID 1 here; the named one carries the fields.
        let task = project
            .tasks
            .iter()
            .find(|t| t.name.as_deref() == Some("Task1"))
            .expect("Task1");
        let risk = field(task, "Text22");
        assert_eq!(risk.alias.as_deref(), Some("PTC.RISK"));
        assert_eq!(risk.value, text("LOW"));
        let status = field(task, "Text24");
        assert_eq!(status.alias.as_deref(), Some("PTC.STATUS"));
        assert_eq!(status.value, text("GREEN"));
    }
}

#[test]
fn custom_fields_serialise_in_the_documented_shape() {
    let Some(path) = corpus_file("generated/task-baselines/sf259.mpp") else {
        return;
    };
    let project = zaf_mpp::read_mpp(path).expect("parse");
    let json = serde_json::to_value(&task_by_id(&project, 1).custom_fields[0]).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"field": "Text1", "alias": "Pk", "value": {"type": "text", "value": "31"}})
    );
}

// ---------------------------------------------------------------------
// Lookup table references. No corpus file has a Text, Number or Date
// value picked from a lookup table, so these tests make one: in the
// outline code file, a task's Outline Code1 value is a reference into the
// shared value table, stored exactly as a lookup table reference is
// (marker 0x0701, unique ID, GUID). Relabelling its var-data entry as
// another field makes that field a lookup table reference.
// ---------------------------------------------------------------------

const OUTLINE_CODES_2013: &str =
    "generated/task-outlinecodes/task-outlinecodes-project2013-mpp14.mpp";
const TASK_DIR: &str = "/   114/TBkndTask";

fn read_stream(file: &[u8], path: &str) -> Vec<u8> {
    let mut cf = cfb::CompoundFile::open(Cursor::new(file)).expect("open compound file");
    let mut out = Vec::new();
    cf.open_stream(path)
        .expect("open stream")
        .read_to_end(&mut out)
        .expect("read stream");
    out
}

fn with_streams(file: &[u8], streams: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cf = cfb::CompoundFile::open(Cursor::new(file.to_vec())).expect("open compound file");
    for (path, bytes) in streams {
        let mut stream = cf.create_stream(path).expect("replace stream");
        stream.write_all(bytes).expect("write stream");
    }
    cf.flush().expect("flush compound file");
    cf.into_inner().into_inner()
}

/// VarMeta position of `(unique_id, field_type)` and its Var2Data offset.
fn var_entry(var_meta: &[u8], unique_id: i32, field_type: i16) -> (usize, usize) {
    let count = i32::from_le_bytes(var_meta[8..12].try_into().unwrap()) as usize;
    (0..count)
        .map(|i| 24 + i * 12)
        .find(|&p| {
            i32::from_le_bytes(var_meta[p..p + 4].try_into().unwrap()) == unique_id
                && i16::from_le_bytes(var_meta[p + 8..p + 10].try_into().unwrap()) == field_type
        })
        .map(|p| {
            let offset = i32::from_le_bytes(var_meta[p + 4..p + 8].try_into().unwrap());
            (p, offset as usize)
        })
        .expect("var meta entry")
}

/// The outline code file with task `unique_id`'s Outline Code1 reference
/// relabelled as `field_type` and its unique ID replaced by `target_id`.
fn relabelled(file: &[u8], unique_id: i32, field_type: i16, target_id: i32) -> Vec<u8> {
    let mut var_meta = read_stream(file, &format!("{TASK_DIR}/VarMeta"));
    let mut var_data = read_stream(file, &format!("{TASK_DIR}/Var2Data"));
    let (pos, offset) = var_entry(&var_meta, unique_id, 417);
    var_meta[pos + 8..pos + 10].copy_from_slice(&field_type.to_le_bytes());
    let value = offset + 4;
    assert_eq!(&var_data[value..value + 2], &[0x01, 0x07]);
    var_data[value + 2..value + 6].copy_from_slice(&target_id.to_le_bytes());
    with_streams(
        file,
        &[
            (&format!("{TASK_DIR}/VarMeta"), &var_meta),
            (&format!("{TASK_DIR}/Var2Data"), &var_data),
        ],
    )
}

#[test]
fn lookup_table_references_resolve_to_the_value() {
    let Some(path) = corpus_file(OUTLINE_CODES_2013) else {
        return;
    };
    let file = std::fs::read(path).unwrap();
    // Task 11's Outline Code1 is value 2, "OC1B" (child of "OC1A").
    let read = |field_type: i16, target_id: i32| -> Vec<(String, CustomFieldValue)> {
        let project =
            zaf_mpp::read_mpp_bytes(&relabelled(&file, 11, field_type, target_id)).expect("parse");
        let task = project.tasks.iter().find(|t| t.unique_id == 11).unwrap();
        task.custom_fields
            .iter()
            .map(|f| (f.field.clone(), f.value.clone()))
            .collect()
    };
    // As Text1 (51): the value's own text, not its outline path.
    assert_eq!(read(51, 2), vec![("Text1".into(), text("OC1B"))]);
    // A unique ID of -1 means look the value up by its GUID, as does a
    // unique ID that matches no value.
    assert_eq!(read(51, -1), vec![("Text1".into(), text("OC1B"))]);
    assert_eq!(read(51, 9999), vec![("Text1".into(), text("OC1B"))]);
    // Text11 (317) is read the same way.
    assert_eq!(read(317, 2), vec![("Text11".into(), text("OC1B"))]);
    // A text value does not fit a Number or Date field: left out.
    assert_eq!(read(87, 2), vec![]);
    assert_eq!(read(265, 2), vec![]);
}

// ---------------------------------------------------------------------
// Robustness: corrupting the streams custom fields are read from must
// never panic.
// ---------------------------------------------------------------------

/// Flip each byte of `stream` in turn (every `step`th), and cut it short
/// at every `step`th length, reading the whole file each time.
fn corrupt_stream(file: &[u8], stream: &str, step: usize) {
    let original = read_stream(file, stream);
    for i in (0..original.len()).step_by(step) {
        let mut bytes = original.clone();
        bytes[i] ^= 0xFF;
        let _ = zaf_mpp::read_mpp_bytes(&with_streams(file, &[(stream, &bytes)]));
        let _ = zaf_mpp::read_mpp_bytes(&with_streams(file, &[(stream, &original[..i])]));
    }
}

#[test]
fn corrupted_custom_field_streams_never_panic() {
    for (name, streams) in [
        (
            OUTLINE_CODES_2013,
            &[
                "/   114/TBkndOutlCode/VarMeta",
                "/   114/TBkndOutlCode/Var2Data",
                "/   114/TBkndOutlCode/FixedMeta",
                "/   114/TBkndOutlCode/FixedData",
                "/   114/TBkndOutlCode/Fixed2Meta",
                "/   114/TBkndOutlCode/Fixed2Data",
                "/   114/TBkndTask/Var2Data",
            ][..],
        ),
        (
            "generated/task-baselines/sf259.mpp",
            &["/   114/TBkndTask/Props"][..],
        ),
    ] {
        let Some(path) = corpus_file(name) else {
            return;
        };
        let file = std::fs::read(path).unwrap();
        for stream in streams {
            corrupt_stream(&file, stream, 7);
        }
    }
}

// ---------------------------------------------------------------------
// Values in the shared table with large unique IDs, and text shared by many
// values.
// ---------------------------------------------------------------------

const OUTLINE_CODE_DIR: &str = "/   114/TBkndOutlCode";

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    bytes[at..at + value.len()].copy_from_slice(value);
}

fn i32_at(bytes: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// Give the shared table's value 2 ("OC1B", under "OC1A") the unique ID
/// `new_id`, wherever the 2013 outline code file refers to it.
fn with_value_id(file: &[u8], new_id: u16) -> Vec<u8> {
    let meta = read_stream(file, &format!("{OUTLINE_CODE_DIR}/FixedMeta"));
    let mut fixed = read_stream(file, &format!("{OUTLINE_CODE_DIR}/FixedData"));
    let mut var_meta = read_stream(file, &format!("{OUTLINE_CODE_DIR}/VarMeta"));
    let (pos, _) = var_entry(&var_meta, 2, 22);
    put(&mut var_meta, pos, &i32::from(new_id).to_le_bytes());
    let records = (16..meta.len() - 9)
        .step_by(10)
        .map(|at| i32_at(&meta, at + 4) as usize);
    let mut changed = 0;
    for at in records
        .filter(|at| at + 6 <= fixed.len())
        .collect::<Vec<_>>()
    {
        if fixed[at + 4..at + 6] == [2, 0] {
            put(&mut fixed, at + 4, &new_id.to_le_bytes());
            changed += 1;
        }
    }
    assert_eq!(changed, 1);
    let file = with_streams(
        file,
        &[
            (&format!("{OUTLINE_CODE_DIR}/VarMeta"), &var_meta),
            (&format!("{OUTLINE_CODE_DIR}/FixedData"), &fixed),
        ],
    );
    relabelled(&file, 11, 417, i32::from(new_id))
}

#[test]
fn value_ids_are_unsigned() {
    let Some(path) = corpus_file(OUTLINE_CODES_2013) else {
        return;
    };
    let file = std::fs::read(path).unwrap();
    for id in [32767, 32768, 40000, 65535] {
        let project = zaf_mpp::read_mpp_bytes(&with_value_id(&file, id)).expect("parse");
        let task = project.tasks.iter().find(|t| t.unique_id == 11).unwrap();
        assert_eq!(
            values(task),
            vec![(
                "Outline Code1",
                &CustomFieldValue::OutlineCode("OC1A.OC1B".to_string())
            )],
            "id {id}"
        );
    }
}

/// `len` UTF-16 units of text and a terminator.
fn long_text(len: usize) -> Vec<u8> {
    let mut bytes = b"x\0".repeat(len);
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

/// The outline code file with every value in the shared table naming one
/// long text, and values 1 and 2 each other's parent.
fn long_outline_paths(file: &[u8], len: usize) -> Vec<u8> {
    let meta = read_stream(file, &format!("{OUTLINE_CODE_DIR}/FixedMeta"));
    let mut fixed = read_stream(file, &format!("{OUTLINE_CODE_DIR}/FixedData"));
    let mut var_meta = read_stream(file, &format!("{OUTLINE_CODE_DIR}/VarMeta"));
    let mut var_data = read_stream(file, &format!("{OUTLINE_CODE_DIR}/Var2Data"));
    let text = long_text(len);
    let at = var_data.len() as i32;
    var_data.extend_from_slice(&(text.len() as i32).to_le_bytes());
    var_data.extend_from_slice(&text);
    for pos in (24..var_meta.len() - 11).step_by(12) {
        put(&mut var_meta, pos + 4, &at.to_le_bytes());
    }
    let records: Vec<usize> = (16..meta.len() - 9)
        .step_by(10)
        .map(|at| i32_at(&meta, at + 4) as usize)
        .filter(|at| at + 12 <= fixed.len())
        .collect();
    for at in records {
        if fixed[at + 4..at + 6] == [1, 0] {
            put(&mut fixed, at + 10, &[2, 0]);
        }
    }
    with_streams(
        file,
        &[
            (&format!("{OUTLINE_CODE_DIR}/VarMeta"), &var_meta),
            (&format!("{OUTLINE_CODE_DIR}/Var2Data"), &var_data),
            (&format!("{OUTLINE_CODE_DIR}/FixedData"), &fixed),
        ],
    )
}

/// The flags file with one long alias shared by every flag and text field,
/// and every one of them set on every task.
fn long_aliases(file: &[u8], len: usize) -> Vec<u8> {
    const FLAGS: [i32; 20] = [
        72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 292, 293, 294, 295, 296, 297, 298, 299, 300, 301,
    ];
    const TEXTS: [i32; 30] = [
        51, 54, 57, 60, 63, 66, 67, 68, 69, 70, 317, 318, 319, 320, 321, 322, 323, 324, 325, 326,
        327, 328, 329, 330, 331, 332, 333, 334, 335, 336,
    ];
    let count = (FLAGS.len() + TEXTS.len()) as i32;
    let mut aliases = vec![0u8; 12];
    for id in FLAGS.into_iter().chain(TEXTS) {
        aliases.extend_from_slice(&(0x0B40_0000 | id).to_le_bytes());
        // Stored offsets are 4 less than the real ones.
        aliases.extend_from_slice(&(12 + 8 * count - 4).to_le_bytes());
    }
    aliases.extend_from_slice(&long_text(len));
    let size = (aliases.len() as i32).to_le_bytes();
    put(&mut aliases, 0, &size);
    put(&mut aliases, 8, &count.to_le_bytes());

    let mut props = vec![0u8; 16];
    put(&mut props, 12, &1i16.to_le_bytes());
    props.extend_from_slice(&size);
    props.extend_from_slice(&71_303_169i32.to_le_bytes());
    props.extend_from_slice(&[0u8; 4]);
    props.extend_from_slice(&aliases);

    let mut meta = read_stream(file, &format!("{TASK_DIR}/FixedMeta"));
    for record in (16..meta.len() - 46).step_by(47) {
        for at in [24, 25, 33, 34] {
            meta[record + at] = 0xFF;
        }
    }

    // One short text, named by every text field of every task.
    let mut var_meta = read_stream(file, &format!("{TASK_DIR}/VarMeta"));
    let mut var_data = read_stream(file, &format!("{TASK_DIR}/Var2Data"));
    let at = var_data.len() as i32;
    let text = long_text(1);
    var_data.extend_from_slice(&(text.len() as i32).to_le_bytes());
    var_data.extend_from_slice(&text);
    let entries = i32_at(&var_meta, 8) as usize;
    let mut tasks: Vec<i32> = (0..entries)
        .map(|i| i32_at(&var_meta, 24 + i * 12))
        .collect();
    tasks.sort_unstable();
    tasks.dedup();
    var_meta.truncate(24 + entries * 12);
    for &task in &tasks {
        for id in TEXTS {
            var_meta.extend_from_slice(&task.to_le_bytes());
            var_meta.extend_from_slice(&at.to_le_bytes());
            var_meta.extend_from_slice(&(id as i16).to_le_bytes());
            var_meta.extend_from_slice(&[0, 0]);
        }
    }
    let entries = (entries + tasks.len() * TEXTS.len()) as i32;
    put(&mut var_meta, 8, &entries.to_le_bytes());
    with_streams(
        file,
        &[
            (&format!("{TASK_DIR}/VarMeta"), &var_meta),
            (&format!("{TASK_DIR}/Var2Data"), &var_data),
            (&format!("{TASK_DIR}/Props"), &props),
            (&format!("{TASK_DIR}/FixedMeta"), &meta),
        ],
    )
}

#[test]
fn text_repeated_by_many_values_is_bounded_by_the_file_size() {
    let flags = "generated/task-flags/task-flags-project2013-mpp14.mpp";
    let (Some(codes), Some(flags)) = (corpus_file(OUTLINE_CODES_2013), corpus_file(flags)) else {
        return;
    };
    let codes = std::fs::read(codes).unwrap();
    let flags = std::fs::read(flags).unwrap();

    // Long text that is not repeated much is read in full.
    let project = zaf_mpp::read_mpp_bytes(&long_aliases(&flags, 1000)).expect("aliases");
    let set: Vec<&CustomField> = project
        .tasks
        .iter()
        .flat_map(|t| &t.custom_fields)
        .collect();
    assert!(set.len() >= 1000, "{}", set.len());
    assert!(set
        .iter()
        .all(|f| f.alias.as_ref().map(String::len) == Some(1000)));
    let project = zaf_mpp::read_mpp_bytes(&long_outline_paths(&codes, 100)).expect("paths");
    let task = project.tasks.iter().find(|t| t.unique_id == 11).unwrap();
    let CustomFieldValue::OutlineCode(path) = &task.custom_fields[0].value else {
        panic!("not an outline code");
    };
    assert_eq!(path.len(), 64 * 101 - 1);

    // Repeated past the limit it is refused.
    for file in [
        long_aliases(&flags, 550_000),
        long_outline_paths(&codes, 120_000),
    ] {
        // Not `expect_err`, which would print the whole project.
        let kind = zaf_mpp::read_mpp_bytes(&file).err().map(|e| e.kind());
        assert_eq!(kind, Some("output_too_large"));
    }
}
