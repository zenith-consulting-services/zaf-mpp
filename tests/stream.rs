//! Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
//! version 2.1 or later.
//!
//! Tests of the stream calls of the C interface: together the texts are the
//! full output, and a file always gives the same ones. Corpus tests need
//! `scripts/fetch-test-data.sh` and skip without it.

use std::ffi::CStr;
use std::fmt::Write as _;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;

use serde_json::{json, Map, Value};
use zaf_mpp::ffi::{
    zaf_mpp_free_string, zaf_mpp_parse_project, zaf_mpp_stream_close, zaf_mpp_stream_next,
    zaf_mpp_stream_open, ZAF_MPP_OMIT_EMPTY,
};

const MODES: [u32; 2] = [0, ZAF_MPP_OMIT_EMPTY];

/// A text goes past this size by its last item only.
const TEXT_BYTES: usize = 1024 * 1024;

fn take(text: *mut c_char) -> String {
    let owned = unsafe { CStr::from_ptr(text) }.to_str().unwrap().to_owned();
    unsafe { zaf_mpp_free_string(text) };
    owned
}

fn full(bytes: &[u8]) -> String {
    take(unsafe { zaf_mpp_parse_project(bytes.as_ptr(), bytes.len()) })
}

fn texts(bytes: &[u8], flags: u32) -> Vec<String> {
    let stream = unsafe { zaf_mpp_stream_open(bytes.as_ptr(), bytes.len(), flags) };
    assert!(!stream.is_null());
    let mut texts = Vec::new();
    loop {
        let text = unsafe { zaf_mpp_stream_next(stream) };
        if text.is_null() {
            break;
        }
        texts.push(take(text));
    }
    // Null again after the end.
    assert!(unsafe { zaf_mpp_stream_next(stream) }.is_null());
    unsafe { zaf_mpp_stream_close(stream) };
    texts
}

/// Put the texts together as the documentation says: append each list to what
/// came before it.
fn join(texts: &[String]) -> Map<String, Value> {
    let mut project = Map::new();
    for text in texts {
        let text: Value = serde_json::from_str(text).unwrap();
        let Value::Object(ok) = text["ok"].clone() else {
            panic!("not an ok text: {text}");
        };
        for (name, value) in ok {
            match (project.get_mut(&name), value) {
                (Some(Value::Array(all)), Value::Array(more)) => all.extend(more),
                (None, value) => {
                    project.insert(name, value);
                }
                (Some(_), _) => panic!("{name} came twice"),
            }
        }
    }
    project
}

/// Put back what `short` leaves out of `full`. Panics if a missing field is
/// anything but null or `[]`, or if one of those is not missing.
fn put_back(short: &mut Value, full: &Value) {
    match (short, full) {
        (Value::Object(short), Value::Object(full)) => {
            for (name, value) in full {
                let is_empty = value.is_null() || value == &json!([]);
                assert_eq!(short.get(name).is_none(), is_empty, "{name}: {value}");
                put_back(short.entry(name.clone()).or_insert(value.clone()), value);
            }
        }
        (Value::Array(short), Value::Array(full)) => {
            assert_eq!(short.len(), full.len());
            short.iter_mut().zip(full).for_each(|(s, f)| put_back(s, f));
        }
        _ => {}
    }
}

/// Check both kinds of stream against the single call.
fn check(name: &str, bytes: &[u8]) {
    let full = full(bytes);
    if full.starts_with("{\"error\":") {
        for flags in MODES {
            assert_eq!(texts(bytes, flags), [full.as_str()], "{name}");
        }
        return;
    }
    let full = &serde_json::from_str::<Value>(&full).unwrap()["ok"];
    for flags in MODES {
        let texts = texts(bytes, flags);
        let mut joined = join(&texts);
        assert_eq!(joined.remove("format"), Some(json!(1)), "{name}");
        let Some(Value::Object(counts)) = joined.remove("counts") else {
            panic!("{name}: no counts");
        };
        for (list, count) in &counts {
            assert_eq!(full[list].as_array().unwrap().len() as u64, *count);
        }
        let lists = full.as_object().unwrap().values().filter(|v| v.is_array());
        assert_eq!(counts.len(), lists.count(), "{name}: a list has no count");

        let mut joined = Value::Object(joined);
        if flags == ZAF_MPP_OMIT_EMPTY {
            put_back(&mut joined, full);
        }
        assert!(joined == *full, "{name}: flags {flags} gave other contents");
    }
}

/// An XER with `activities` activities in a chain, every second one with an
/// assignment.
fn xer(activities: usize) -> Vec<u8> {
    let mut text = String::from(
        "ERMHDR\t19.12\n%T\tPROJECT\n%F\tproj_id\tproj_short_name\texport_flag\n%R\t1\tP\tY\n\
         %T\tCALENDAR\n%F\tclndr_id\tclndr_name\tdefault_flag\tclndr_data\n\
         %R\t1\tStandard\tY\t(0||CalendarData()((0||DaysOfWeek()((0||2()((0||0(s|08:00|f|16:00)())))))))\n\
         %T\tPROJWBS\n%F\twbs_id\tproj_id\twbs_name\twbs_short_name\n%R\t1\t1\tWhole \u{e9} \"job\"\tP\n\
         %T\tRSRC\n%F\trsrc_id\trsrc_name\n%R\t7\tCrew\n\
         %T\tTASK\n%F\ttask_id\tproj_id\twbs_id\tclndr_id\ttask_code\ttask_name\ttask_type\tstatus_code\
         \ttarget_drtn_hr_cnt\ttarget_start_date\ttarget_end_date\n",
    );
    for i in 1..=activities {
        writeln!(
            text,
            "%R\t{}\t1\t1\t1\tA{i}\tActivity {i}\tTT_Task\tTK_NotStart\t{}.5\t2026-03-02 08:00\t2026-03-02 16:00",
            i + 10,
            i % 9
        )
        .unwrap();
    }
    text.push_str("%T\tTASKPRED\n%F\ttask_pred_id\ttask_id\tpred_task_id\tpred_type\tlag_hr_cnt\n");
    for i in 2..=activities {
        writeln!(text, "%R\t{i}\t{}\t{}\tPR_FS\t0", i + 10, i + 9).unwrap();
    }
    text.push_str("%T\tTASKRSRC\n%F\ttaskrsrc_id\ttask_id\tproj_id\trsrc_id\ttarget_qty\n");
    for i in (1..=activities).step_by(2) {
        writeln!(text, "%R\t{i}\t{}\t1\t7\t{i}", i + 10).unwrap();
    }
    text.push_str("%E\n");
    text.into_bytes()
}

fn corpus_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/mpxj/junit/data")
}

fn corpus() -> Vec<PathBuf> {
    fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    if corpus_root().exists() {
        collect(&corpus_root(), &mut files);
        files.sort();
    } else {
        eprintln!("skipping: corpus not fetched, run scripts/fetch-test-data.sh first");
    }
    files
}

#[test]
fn the_texts_of_generated_files_are_the_full_output() {
    for activities in [0, 1, 50, 3_000] {
        check(&format!("{activities} activities"), &xer(activities));
    }
}

#[test]
fn the_texts_of_corpus_files_are_the_full_output() {
    for path in corpus() {
        check(&path.to_string_lossy(), &std::fs::read(&path).unwrap());
    }
}

/// Calendars and resources come before the tasks that refer to them, and a
/// small file is one text. A list is in a text only if it has items there,
/// but for the empty lists that the first text has without the flag.
#[test]
fn texts_are_in_the_documented_order_and_of_limited_size() {
    assert_eq!(texts(&xer(50), 0).len(), 1);
    for flags in MODES {
        let texts = texts(&xer(3_000), flags);
        assert!(texts.len() > 2, "{}", texts.len());
        let order = [
            "calendars",
            "resources",
            "other_projects",
            "external_links",
            "unread",
            "tasks",
            "assignments",
        ];
        let counts = &serde_json::from_str::<Value>(&texts[0]).unwrap()["ok"]["counts"];
        let empty = order.iter().filter(|name| counts[**name] == 0).count();
        assert!(empty > 0);
        let mut last = 0;
        for (number, text) in texts.iter().enumerate() {
            assert!(text.len() < TEXT_BYTES + 10_000, "{}", text.len());
            let text: Value = serde_json::from_str(text).unwrap();
            let mut items = 0;
            let mut empty_here = 0;
            for (at, name) in order.iter().enumerate() {
                let Some(list) = text["ok"].get(name).and_then(Value::as_array) else {
                    continue;
                };
                items += list.len();
                if list.is_empty() {
                    assert_eq!(counts[name], 0, "{name} has items elsewhere");
                    empty_here += 1;
                } else {
                    assert!(at >= last, "{name} came too late");
                    last = at;
                }
            }
            assert!(items <= 5_000);
            let has_empty = number == 0 && flags == 0;
            assert_eq!(empty_here, if has_empty { empty } else { 0 });
        }
    }
}

/// Long lists before the tasks fill the first text.
#[test]
fn the_first_text_may_have_no_tasks() {
    let crews: String = (7..5_007).map(|i| format!("%R\t{i}\tCrew\n")).collect();
    let bytes = String::from_utf8(xer(3)).unwrap();
    let bytes = bytes.replace("%R\t7\tCrew\n", &crews).into_bytes();
    check("many resources", &bytes);
    for flags in MODES {
        let first: Value = serde_json::from_str(&texts(&bytes, flags)[0]).unwrap();
        assert!(first["ok"].get("tasks").is_none());
        assert_eq!(first["ok"]["counts"]["tasks"], 4);
    }
}

/// An item is never divided: a text that it makes too long has nothing after
/// it.
#[test]
fn a_huge_task_is_sent_whole() {
    let long = "n".repeat(3 * TEXT_BYTES);
    let bytes = String::from_utf8(xer(3)).unwrap();
    let bytes = bytes
        .replace("Activity 2\t", &format!("{long}\t"))
        .into_bytes();
    check("a long name", &bytes);
    for flags in MODES {
        let texts = texts(&bytes, flags);
        assert_eq!(texts.len(), 2);
        assert!(texts[0].len() > long.len() && texts[0].len() < long.len() + 20_000);
        assert!(texts[1].contains("Activity 3"));
    }

    // The last of 500 activities with a link from each of the others.
    let mut bytes = xer(500);
    bytes.extend_from_slice(b"%T\tTASKPRED\n%F\ttask_pred_id\ttask_id\tpred_task_id\tpred_type\n");
    for i in 1..500 {
        bytes.extend_from_slice(format!("%R\t{i}\t510\t{}\tPR_SS\n", i + 10).as_bytes());
    }
    check("many links", &bytes);
}

#[test]
fn a_bad_argument_is_an_error_text_and_then_the_end() {
    let kind = |stream| {
        let text = unsafe { zaf_mpp_stream_next(stream) };
        let text: Value = serde_json::from_str(&take(text)).unwrap();
        assert!(unsafe { zaf_mpp_stream_next(stream) }.is_null());
        assert!(unsafe { zaf_mpp_stream_next(stream) }.is_null());
        unsafe { zaf_mpp_stream_close(stream) };
        text["error"]["kind"].as_str().unwrap().to_owned()
    };
    let file = xer(1);
    unsafe {
        for flags in [2, 3, 4, 1 << 31, u32::MAX] {
            let stream = zaf_mpp_stream_open(file.as_ptr(), file.len(), flags);
            assert_eq!(kind(stream), "invalid_argument", "{flags}");
        }
        for flags in MODES {
            let stream = zaf_mpp_stream_open(ptr::null(), 16, flags);
            assert_eq!(kind(stream), "invalid_argument");
            let dangling = ptr::NonNull::<u8>::dangling().as_ptr();
            let stream = zaf_mpp_stream_open(dangling, usize::MAX, flags);
            assert_eq!(kind(stream), "invalid_argument");
            let stream = zaf_mpp_stream_open(ptr::null(), 0, flags);
            assert_eq!(kind(stream), "unsupported_version");
        }
    }
}

#[test]
fn null_and_early_close_are_allowed() {
    unsafe {
        assert!(zaf_mpp_stream_next(ptr::null_mut()).is_null());
        zaf_mpp_stream_close(ptr::null_mut());
        let file = xer(3_000);
        for read in 0..3 {
            let stream = zaf_mpp_stream_open(file.as_ptr(), file.len(), 0);
            let texts: Vec<_> = (0..read).map(|_| zaf_mpp_stream_next(stream)).collect();
            zaf_mpp_stream_close(stream);
            // A text outlives its stream.
            for text in texts {
                assert!(take(text).starts_with("{\"ok\":{"));
            }
        }
    }
}

/// The single call and both kinds of stream, one line for each: how many
/// texts there are, and the length and FNV-1a 64 hash of all of them, each
/// with its terminating NUL.
fn digests(name: &str, bytes: &[u8]) -> String {
    const FNV_PRIME: u64 = 0x100_0000_01b3;
    let mut lines = String::new();
    let outputs = [
        ("full", vec![full(bytes)]),
        ("stream 0", texts(bytes, 0)),
        ("stream 1", texts(bytes, ZAF_MPP_OMIT_EMPTY)),
    ];
    for (call, texts) in outputs {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut len = 0;
        for text in &texts {
            for &byte in text.as_bytes() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME);
            }
            hash = hash.wrapping_mul(FNV_PRIME); // the NUL
            len += text.len() + 1;
        }
        writeln!(lines, "{name}\t{call}\t{}\t{len}\t{hash:016x}", texts.len()).unwrap();
    }
    lines
}

/// CI runs this on another processor and system than most development
/// machines have. The digests change when the output does.
#[test]
fn a_generated_file_gives_the_same_bytes_on_every_platform() {
    let expected = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/stream_digests.txt");
    let actual = digests("generated", &xer(3_000));
    if std::env::var_os("ZAF_MPP_SNAPSHOT_UPDATE").is_some() {
        std::fs::write(&expected, &actual).unwrap();
    }
    assert_eq!(actual, std::fs::read_to_string(expected).unwrap());
}

fn all_digests() -> String {
    let mut all = digests("generated", &xer(3_000));
    for path in corpus() {
        let name = path.strip_prefix(corpus_root()).unwrap();
        let name = name.to_string_lossy().replace('\\', "/");
        all += &digests(&name, &std::fs::read(&path).unwrap());
    }
    all
}

/// Not a test of its own: writes the digests, and the generated file, into
/// the folder that `ZAF_MPP_STREAM_DIGESTS` names. For the test below to run
/// in another process, and for `scripts/wasm-smoke.mjs` to compare with.
#[test]
fn write_digests() {
    if let Some(dir) = std::env::var_os("ZAF_MPP_STREAM_DIGESTS") {
        let dir = Path::new(&dir);
        std::fs::write(dir.join("digests.tsv"), all_digests()).unwrap();
        std::fs::write(dir.join("generated.xer"), xer(3_000)).unwrap();
    }
}

/// On native targets the reader's maps have new random seeds in every process.
/// None of that may reach the output or move the end of a text.
#[test]
fn every_run_and_every_process_gives_the_same_bytes() {
    let dir = std::env::temp_dir().join(format!("zaf-mpp-digests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Two runs here and one in another process, all at the same time.
    let (first, second, output) = std::thread::scope(|scope| {
        let first = scope.spawn(all_digests);
        let second = scope.spawn(all_digests);
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "write_digests"])
            .env("ZAF_MPP_STREAM_DIGESTS", &dir)
            .output()
            .unwrap();
        (first.join().unwrap(), second.join().unwrap(), output)
    });
    assert!(first == second, "a second run gave other bytes");
    assert!(output.status.success(), "{output:?}");
    let other = std::fs::read_to_string(dir.join("digests.tsv")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(first == other, "another process gave other bytes");
}
