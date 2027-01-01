//! Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
//! version 2.1 or later.
//!
//! Native tests for every export of the C interface in `src/ffi.rs`, called
//! the way a host that loaded the library would call them. Fixture tests
//! need `scripts/fetch-test-data.sh` and skip without it.

use std::ffi::CStr;
use std::os::raw::c_char;
use std::path::Path;
use std::ptr;

use zaf_mpp::ffi::{
    zaf_mpp_abi_version, zaf_mpp_alloc, zaf_mpp_dealloc, zaf_mpp_free_string, zaf_mpp_parse,
    zaf_mpp_parse_project, zaf_mpp_stream_close, zaf_mpp_stream_next, zaf_mpp_stream_open,
    zaf_mpp_version, ZafMppStream, ZAF_MPP_ABI_VERSION, ZAF_MPP_OMIT_EMPTY,
};

fn corpus_file(name: &str) -> Option<Vec<u8>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/mpxj/junit/data")
        .join(name);
    match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(_) => {
            eprintln!(
                "skipping: {} not found, run scripts/fetch-test-data.sh first",
                path.display()
            );
            None
        }
    }
}

/// Take ownership of a returned envelope: copy it out, free it through the
/// library, and decode it.
fn take_envelope(ptr: *mut c_char) -> serde_json::Value {
    assert!(!ptr.is_null(), "parse functions return an envelope");
    let text = unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .expect("envelope is UTF-8")
        .to_string();
    unsafe { zaf_mpp_free_string(ptr) };
    serde_json::from_str(&text).expect("envelope is JSON")
}

fn parse_project(bytes: &[u8]) -> serde_json::Value {
    take_envelope(unsafe { zaf_mpp_parse_project(bytes.as_ptr(), bytes.len()) })
}

fn error_kind(envelope: &serde_json::Value) -> &str {
    envelope["error"]["kind"]
        .as_str()
        .unwrap_or_else(|| panic!("expected an error envelope, got {envelope}"))
}

/// Copy `bytes` into a buffer from `zaf_mpp_alloc`, parse it there and
/// free both, as a WebAssembly host does.
fn parse_via_library_buffer(bytes: &[u8]) -> serde_json::Value {
    let buf = zaf_mpp_alloc(bytes.len());
    assert!(!buf.is_null());
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), buf, bytes.len()) };
    let envelope = take_envelope(unsafe { zaf_mpp_parse_project(buf, bytes.len()) });
    unsafe { zaf_mpp_dealloc(buf, bytes.len()) };
    envelope
}

#[test]
fn abi_version_is_two() {
    assert_eq!(ZAF_MPP_ABI_VERSION, 2);
    assert_eq!(zaf_mpp_abi_version(), ZAF_MPP_ABI_VERSION);
}

#[test]
fn version_is_the_static_crate_version() {
    let first = zaf_mpp_version();
    let text = unsafe { CStr::from_ptr(first) }.to_str().unwrap();
    assert_eq!(text, env!("CARGO_PKG_VERSION"));
    // Static: the same pointer every call, nothing to free.
    assert_eq!(zaf_mpp_version(), first);
}

#[test]
fn alloc_and_dealloc_round_trip() {
    for len in [1usize, 7, 8, 4096, 1 << 20] {
        let buf = zaf_mpp_alloc(len);
        assert!(!buf.is_null(), "alloc({len})");
        assert_eq!(buf as usize % std::mem::align_of::<usize>(), 0);
        unsafe {
            ptr::write_bytes(buf, 0xAB, len);
            assert_eq!(*buf, 0xAB);
            assert_eq!(*buf.add(len - 1), 0xAB);
            zaf_mpp_dealloc(buf, len);
        }
    }
}

#[test]
fn alloc_of_zero_or_impossible_lengths_returns_null() {
    assert!(zaf_mpp_alloc(0).is_null());
    assert!(zaf_mpp_alloc(usize::MAX).is_null());
    assert!(zaf_mpp_alloc(usize::MAX - 4).is_null());
    assert!(zaf_mpp_alloc(isize::MAX as usize).is_null());
}

#[test]
fn dealloc_of_null_or_zero_length_is_a_no_op() {
    unsafe {
        zaf_mpp_dealloc(ptr::null_mut(), 0);
        zaf_mpp_dealloc(ptr::null_mut(), 16);
    }
    let buf = zaf_mpp_alloc(16);
    unsafe {
        zaf_mpp_dealloc(buf, 0); // ignored: the buffer is still live
        *buf = 1;
        zaf_mpp_dealloc(buf, 16);
    }
}

#[test]
fn dealloc_with_the_wrong_length_frees_nothing() {
    let buf = zaf_mpp_alloc(64);
    unsafe {
        zaf_mpp_dealloc(buf, 65);
        zaf_mpp_dealloc(buf, 63);
        zaf_mpp_dealloc(buf, usize::MAX);
        // Still allocated and writable after the rejected frees.
        ptr::write_bytes(buf, 0, 64);
        zaf_mpp_dealloc(buf, 64);
    }
}

#[test]
fn free_string_of_null_is_a_no_op() {
    unsafe { zaf_mpp_free_string(ptr::null_mut()) };
}

#[test]
fn null_pointer_with_zero_length_is_an_empty_file() {
    let envelope = take_envelope(unsafe { zaf_mpp_parse_project(ptr::null(), 0) });
    assert_eq!(error_kind(&envelope), "unsupported_version");
    let envelope = take_envelope(unsafe { zaf_mpp_parse(ptr::null(), 0) });
    assert_eq!(error_kind(&envelope), "not_a_compound_file");
}

#[test]
fn null_pointer_with_a_length_is_an_invalid_argument() {
    for len in [1usize, 4096, usize::MAX] {
        let envelope = take_envelope(unsafe { zaf_mpp_parse_project(ptr::null(), len) });
        assert_eq!(error_kind(&envelope), "invalid_argument");
        let envelope = take_envelope(unsafe { zaf_mpp_parse(ptr::null(), len) });
        assert_eq!(error_kind(&envelope), "invalid_argument");
    }
}

#[test]
fn a_length_no_buffer_can_have_is_rejected_without_reading() {
    // A dangling, non-null pointer: the length check must come before any
    // read, or this test would crash.
    let dangling = ptr::NonNull::<u8>::dangling().as_ptr();
    for len in [isize::MAX as usize + 1, usize::MAX] {
        let envelope = take_envelope(unsafe { zaf_mpp_parse_project(dangling, len) });
        assert_eq!(error_kind(&envelope), "invalid_argument");
        let envelope = take_envelope(unsafe { zaf_mpp_parse(dangling, len) });
        assert_eq!(error_kind(&envelope), "invalid_argument");
    }
}

#[test]
fn garbage_bytes_return_a_typed_error() {
    let envelope = parse_project(&[0u8; 64]);
    assert_eq!(error_kind(&envelope), "unsupported_version");
    let envelope = take_envelope(unsafe { zaf_mpp_parse([0u8; 64].as_ptr(), 64) });
    assert_eq!(error_kind(&envelope), "not_a_compound_file");
    assert!(envelope["error"]["message"].is_string());
}

#[test]
fn truncated_and_corrupted_headers_return_errors_not_crashes() {
    // Each format's magic followed by junk, invalid UTF-8 included.
    let inputs: [&[u8]; 6] = [
        &[0xD0, 0xCF, 0x11, 0xE0],
        &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0xFF, 0xFF],
        b"ERMHDR",
        b"ERMHDR\t19.12\t\xff\xfe\xc3\x28\n%T\tTASK\n%F\t\xff\n%R\t\x80\x81\n",
        b"<",
        b"<?xml version=\"1.0\"?><APIBusinessObjects>\xff\xc3\x28</APIBusinessObjects>",
    ];
    for input in inputs {
        let envelope = parse_project(input);
        assert!(
            envelope.get("error").is_some() || envelope.get("ok").is_some(),
            "{input:?} gave {envelope}"
        );
        assert_ne!(envelope["error"]["kind"], "panic", "{input:?} panicked");
    }
}

#[test]
fn invalid_utf8_input_never_produces_invalid_utf8_output() {
    let bytes: Vec<u8> = (0..=255u8).cycle().take(4096).collect();
    let mut xer = b"ERMHDR\t".to_vec();
    xer.extend_from_slice(&bytes);
    let mut xml = b"<".to_vec();
    xml.extend_from_slice(&bytes);
    for input in [bytes, xer, xml] {
        // take_envelope asserts the output is UTF-8 and valid JSON.
        let envelope = parse_project(&input);
        assert!(envelope.get("error").is_some() || envelope.get("ok").is_some());
    }
}

#[test]
fn parses_an_mpp_fixture() {
    let Some(bytes) = corpus_file("mpp14task.mpp") else {
        return;
    };
    for envelope in [parse_project(&bytes), parse_via_library_buffer(&bytes)] {
        let tasks = envelope["ok"]["tasks"].as_array().expect("ok envelope");
        assert!(tasks.iter().any(|t| t["name"] == "Task #1"));
    }
    let envelope = take_envelope(unsafe { zaf_mpp_parse(bytes.as_ptr(), bytes.len()) });
    assert!(envelope["ok"]["tasks"].is_array());
}

#[test]
fn parses_an_xer_fixture() {
    let Some(bytes) = corpus_file("PredecessorCalendar.xer") else {
        return;
    };
    for envelope in [parse_project(&bytes), parse_via_library_buffer(&bytes)] {
        assert!(envelope["ok"].is_object(), "{envelope}");
        assert!(envelope.to_string().contains("TEST PROJECT"));
    }
    // zaf_mpp_parse stays MPP only.
    let envelope = take_envelope(unsafe { zaf_mpp_parse(bytes.as_ptr(), bytes.len()) });
    assert_eq!(error_kind(&envelope), "not_a_compound_file");
}

/// The envelope carries the whole model: for each fixture format, the
/// project inside `{"ok": ...}` equals the Rust API's project serialised
/// directly, so a JSON consumer sees every field a Rust consumer does.
#[test]
fn ok_envelope_carries_the_complete_project() {
    for name in [
        "mpp14task.mpp",
        "PredecessorCalendar.xer",
        "PredecessorCalendar.xml",
    ] {
        let Some(bytes) = corpus_file(name) else {
            continue;
        };
        let project = zaf_mpp::read_project_bytes(&bytes).expect(name);
        let direct = serde_json::to_value(&project).unwrap();
        let envelope = parse_project(&bytes);
        assert_eq!(envelope["ok"], direct, "{name}");
        assert_eq!(envelope.as_object().unwrap().len(), 1);
    }
}

#[test]
fn returned_strings_are_freed_by_the_library_allocator() {
    // Many parse and free cycles on one thread: a mismatched allocator or a
    // wrong layout on free shows up as a crash under the system allocator.
    let input = b"neither mpp nor xer nor xml";
    for _ in 0..1000 {
        let envelope = parse_project(input);
        assert_eq!(error_kind(&envelope), "unsupported_version");
    }
}

#[test]
fn calls_on_several_threads_at_once_are_independent() {
    let handles: Vec<_> = (0..8)
        .map(|i| {
            std::thread::spawn(move || {
                let input = vec![i as u8; 1024 * (i + 1)];
                for _ in 0..50 {
                    let buf = zaf_mpp_alloc(input.len());
                    unsafe { ptr::copy_nonoverlapping(input.as_ptr(), buf, input.len()) };
                    let ptr = unsafe { zaf_mpp_parse_project(buf, input.len()) };
                    unsafe { zaf_mpp_dealloc(buf, input.len()) };
                    let text = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_owned();
                    unsafe { zaf_mpp_free_string(ptr) };
                    assert!(text.starts_with("{\"error\":"));
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
}

/// `include/zaf_mpp.h` declares exactly the exported functions and the
/// same ABI version as the Rust side.
#[test]
fn c_header_matches_the_exports() {
    let header =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("include/zaf_mpp.h"))
            .unwrap();
    let mut declared: Vec<&str> = header
        .lines()
        .filter(|l| !l.starts_with(' ') && !l.starts_with('#') && l.ends_with(");"))
        .filter_map(|l| l.split('(').next()?.split(['*', ' ']).next_back())
        .collect();
    declared.sort_unstable();
    assert_eq!(
        declared,
        [
            "zaf_mpp_abi_version",
            "zaf_mpp_alloc",
            "zaf_mpp_dealloc",
            "zaf_mpp_free_string",
            "zaf_mpp_parse",
            "zaf_mpp_parse_project",
            "zaf_mpp_stream_close",
            "zaf_mpp_stream_next",
            "zaf_mpp_stream_open",
            "zaf_mpp_version",
        ]
    );
    assert!(header.contains(&format!(
        "#define ZAF_MPP_ABI_VERSION {ZAF_MPP_ABI_VERSION}u"
    )));
    assert!(header.contains(&format!("#define ZAF_MPP_OMIT_EMPTY {ZAF_MPP_OMIT_EMPTY}u")));
    // The Rust signatures match the header's (a change fails to compile).
    let _: extern "C" fn() -> u32 = zaf_mpp_abi_version;
    let _: extern "C" fn() -> *const c_char = zaf_mpp_version;
    let _: unsafe extern "C" fn(*const u8, usize) -> *mut c_char = zaf_mpp_parse_project;
    let _: unsafe extern "C" fn(*const u8, usize) -> *mut c_char = zaf_mpp_parse;
    let _: unsafe extern "C" fn(*const u8, usize, u32) -> *mut ZafMppStream = zaf_mpp_stream_open;
    let _: unsafe extern "C" fn(*mut ZafMppStream) -> *mut c_char = zaf_mpp_stream_next;
    let _: unsafe extern "C" fn(*mut ZafMppStream) = zaf_mpp_stream_close;
    let _: unsafe extern "C" fn(*mut c_char) = zaf_mpp_free_string;
    let _: extern "C" fn(usize) -> *mut u8 = zaf_mpp_alloc;
    let _: unsafe extern "C" fn(*mut u8, usize) = zaf_mpp_dealloc;
}

#[test]
fn nesting_too_deep_envelope() {
    let depth = zaf_mpp::MAX_NESTING_DEPTH + 1;
    let text = format!(
        "<APIBusinessObjects>{}{}</APIBusinessObjects>",
        "<a>".repeat(depth - 1),
        "</a>".repeat(depth - 1)
    );
    for envelope in [
        parse_project(text.as_bytes()),
        parse_via_library_buffer(text.as_bytes()),
    ] {
        assert_eq!(error_kind(&envelope), "nesting_too_deep");
        let message = envelope["error"]["message"].as_str().expect("message");
        assert!(message.contains("nesting too deep"), "{message}");
    }
}
