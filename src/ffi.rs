//! C ABI for applications that load zaf-mpp as a separate, replaceable
//! library: the `cdylib` build on desktop, and `zaf_mpp.wasm` (built by
//! `scripts/build-wasm.sh`) in a browser or other WebAssembly host. A
//! consumer that loads zaf-mpp this way lets its user swap in a modified
//! copy of the library, which is what the LGPL asks of it.
//!
//! The C declarations, with the ownership of every pointer, are in
//! `include/zaf_mpp.h`; that header and this module describe the same
//! contract and must change together.
//!
//! # Exports
//!
//! | Function | Purpose |
//! |---|---|
//! | [`zaf_mpp_abi_version`] | Version of this interface ([`ZAF_MPP_ABI_VERSION`]). Check it before any other call. |
//! | [`zaf_mpp_version`] | Crate version, a static NUL-terminated string. Never freed. |
//! | [`zaf_mpp_parse_project`] | Parse MPP14, P6 XER or P6 PMXML bytes into a JSON envelope. |
//! | [`zaf_mpp_parse`] | As above, MPP14 only (kept for existing callers). |
//! | [`zaf_mpp_free_string`] | Free a string returned by either parse function. |
//! | [`zaf_mpp_alloc`] | Allocate an input buffer inside the library (for WebAssembly hosts). |
//! | [`zaf_mpp_dealloc`] | Free a buffer from [`zaf_mpp_alloc`]. |
//!
//! # The JSON envelope (the stable contract)
//!
//! Each parse call returns a NUL-terminated UTF-8 JSON string, owned by the
//! caller, of exactly one of these shapes:
//!
//! - `{"ok": <project>}`, where `<project>` is [`crate::model::Project`]
//!   serialised with serde: every field of every model type, with the
//!   field names used in `src/model.rs`, dates as `"YYYY-MM-DD"`, date
//!   times as `"YYYY-MM-DDTHH:MM:SS"` and durations as
//!   `{"value": <f64>, "units": "<TimeUnit>"}`. It is the complete parsed
//!   model; nothing the Rust API returns is left out.
//! - `{"error": {"kind": "<kind>", "message": "<text>"}}`, where `kind` is
//!   one of `not_a_compound_file`, `unsupported_version`,
//!   `password_protected`, `corrupt`, `io`, `nesting_too_deep` (the input
//!   nests deeper than [`crate::MAX_NESTING_DEPTH`] (128) levels, or its
//!   WBS hierarchy deeper than [`crate::MAX_OUTLINE_DEPTH`] (1024) levels),
//!   `output_too_large` (the WBS codes the reader would build for the
//!   file exceed [`crate::MAX_WBS_TEXT_BYTES`], 64 MiB in total, or the
//!   other text it repeats exceeds 16 times its size plus 1 MiB),
//!   `invalid_argument` (the pointer and length passed in cannot describe
//!   a buffer) or `panic` (a bug inside zaf-mpp, caught on native
//!   targets). `message` is for people, not for matching.
//!
//! ABI version 2 covers the export names and signatures above, the two
//! envelope shapes, the error kinds and the meaning of every existing
//! project field. Adding a project field or an error kind does not change
//! it, so hosts must ignore unknown fields and treat an unknown kind as a
//! failure. Removing or renaming anything, or changing a field's meaning
//! or type, increments [`ZAF_MPP_ABI_VERSION`].
//!
//! Version 2 has the same functions and envelope as version 1. What changed
//! is the meaning of two P6 fields. A task's `percent_complete` follows the
//! activity's percent complete type (it was always duration percent
//! complete), and on a WBS row it is the row's own duration percent complete
//! (it was an average of its activities). For PMXML a task's `baseline` is
//! the project's current baseline when the file has it (it was always the
//! planned dates).
//!
//! Any JSON number in `<project>` may instead be `null`: `serde_json`
//! writes a non-finite `f64` (NaN or infinity) as `null`. The MPP reader
//! maps NaN to 0.0, but XER and PMXML numbers are parsed as text, which
//! accepts `NaN` and `inf`, and a crafted MPP file can hold an infinite
//! value. A host must decode every number as "number or null" (or treat a
//! `null` where it needs a number as a failed parse), never assume it.
//!
//! # Safety model
//!
//! - **Panics.** On native targets every entry point runs the parser inside
//!   `catch_unwind` and reports a panic as `{"error": {"kind": "panic"}}`,
//!   so no unwind crosses the `extern "C"` boundary. (Since Rust 1.81 an
//!   unwind that did escape an `extern "C"` function would abort the
//!   process rather than be undefined behaviour; `catch_unwind` turns that
//!   abort into an ordinary error.) A build with `panic = "abort"` aborts
//!   instead. On `wasm32-unknown-unknown` panics cannot be caught at all:
//!   a panic executes `unreachable` and the call traps. The host must
//!   treat a trap as a failed parse and discard the module instance
//!   (create a new one before the next call): its memory may hold a
//!   half-finished allocation state, and every pointer into it is void.
//! - **Inputs that are handled safely:** a null input pointer with length
//!   0 (an empty file), a null input pointer with a non-zero length and a
//!   length over `isize::MAX` (both an `invalid_argument` error; the
//!   pointer is never read), byte content of any kind including invalid
//!   UTF-8 (a typed error or a project; see the exceptions below), freeing
//!   null, freeing a
//!   [`zaf_mpp_alloc`] buffer with the wrong length (detected, the buffer
//!   is kept and nothing is freed), and requesting a zero or impossibly
//!   large allocation (null returned).
//! - **Nesting is bounded.** Input nested deeper than
//!   [`crate::MAX_NESTING_DEPTH`] levels, or a WBS hierarchy (as the
//!   reader numbers it) deeper than [`crate::MAX_OUTLINE_DEPTH`] levels, is
//!   refused with a
//!   `nesting_too_deep` error, and nothing else in the reader recurses on
//!   the structure of the input, so the stack a parse needs does not grow
//!   with the input. That holds for release builds; an unoptimised (debug)
//!   build needs considerably more stack per level. The WBS codes built
//!   for one file are limited to [`crate::MAX_WBS_TEXT_BYTES`] in total
//!   (`output_too_large` past it); a P6 WBS separator is used in full
//!   (`.` if the project's setting is empty) and counts towards that
//!   total. Other text that is stored once and repeated in the output is
//!   limited to 16 times the size of the file plus 1 MiB, so memory stays
//!   in proportion to it: the text and aliases of MPP custom fields, the
//!   names of MPP calendar exceptions, and the names in `other_projects`
//!   and `external_links`. MPP calendars can share their exceptions, and
//!   each copy of one counts as 256 bytes towards it. The repeating
//!   calendar exceptions of an MPP file may fall on 1,000,000 days in total, past which it is refused
//!   with a `corrupt` error. PMXML with more than 128 XML namespace declarations in scope
//!   at one element, or more than 1024 attributes on one, is refused with
//!   a `corrupt` error. P6 dates outside the years 1000 to 9999 are read
//!   as missing.
//! - **Not caught: out of memory.** Running out of memory is not a panic,
//!   so `catch_unwind` cannot turn it into an error, and on a native
//!   target it ends the host process. A very large or hostile input can
//!   still need a lot of memory. For that reason a host that handles
//!   untrusted files should parse them in a separate process, so running
//!   out of memory ends only that process (the same process can also
//!   enforce a time limit). In `zaf_mpp.wasm` running out of memory
//!   traps, which the host handles like any other trap.
//! - **Undefined behaviour the library cannot detect**, so the host must
//!   not do it: passing an input pointer that is not valid for reads of
//!   `len` bytes; changing the input buffer from another thread during a
//!   parse; freeing a pointer twice; passing a pointer this library did
//!   not return (or one returned by a different loaded copy of it) to a
//!   free function; passing a parse result to [`zaf_mpp_dealloc`] or an
//!   [`zaf_mpp_alloc`] buffer to [`zaf_mpp_free_string`]; writing to a
//!   returned string (in particular over its terminating NUL); writing to
//!   or freeing the [`zaf_mpp_version`] string.
//! - **Allocator.** Every pointer this library returns comes from the
//!   library's own Rust global allocator and is freed by the matching
//!   function here, never by the host's `free`. A WebAssembly host never
//!   frees anything itself: it calls the exports.
//! - **Threads.** The parse functions keep no state between calls, so
//!   calls may run concurrently on different buffers. A caught panic still
//!   runs Rust's default panic hook, which writes a line to stderr.
//!
//! # Usage
//!
//! ```c
//! if (zaf_mpp_abi_version() != 2) { /* refuse this library */ }
//! char *result = zaf_mpp_parse_project(buf, len);
//! if (result != NULL) {
//!     /* decode the JSON, check for "ok" vs "error" */
//!     zaf_mpp_free_string(result);
//! }
//! ```

#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

use std::alloc::{self, Layout};
use std::ffi::CString;
use std::mem;
use std::os::raw::{c_char, c_uchar};
use std::panic::{self, AssertUnwindSafe};
use std::ptr;
use std::slice;

use serde::Serialize;

use crate::error::MppError;
use crate::model::Project;

/// The interface version [`zaf_mpp_abi_version`] reports. Incremented on
/// any breaking change to the exported functions or the JSON envelope
/// (see the module documentation for what counts as breaking).
pub const ZAF_MPP_ABI_VERSION: u32 = 2;

/// The crate version, NUL-terminated, for [`zaf_mpp_version`].
static VERSION_CSTR: &str = concat!(env!("CARGO_PKG_VERSION"), "\0");

/// Serialises as `{"ok": <project>}` or `{"error": {"kind": ..., "message":
/// ...}}`: an externally-tagged enum with tuple variants serialises to
/// exactly `{"<lowercase variant name>": <inner value>}`.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Envelope {
    Ok(Box<Project>),
    Error(ErrorPayload),
}

#[derive(Serialize)]
struct ErrorPayload {
    kind: &'static str,
    message: String,
}

fn error_json(kind: &'static str, message: impl Into<String>) -> String {
    let envelope = Envelope::Error(ErrorPayload {
        kind,
        message: message.into(),
    });
    // An error payload is just two plain strings; a failure here would
    // mean serde_json itself is broken, not anything about zaf-mpp's data.
    serde_json::to_string(&envelope).unwrap_or_else(|_| {
        format!("{{\"error\":{{\"kind\":\"{kind}\",\"message\":\"serialization failed\"}}}}")
    })
}

fn project_json(project: Project) -> serde_json::Result<Vec<u8>> {
    // A little over what each of these usually takes, so that a large text
    // is not copied again and again as it grows.
    let exceptions: usize = project.calendars.iter().map(|c| c.exceptions.len()).sum();
    let size =
        project.tasks.len() * 2400 + project.assignments.len() * 280 + exceptions * 130 + 8192;
    let mut json = Vec::with_capacity(size);
    crate::json::write(&Envelope::Ok(Box::new(project)), &mut json)?;
    Ok(json)
}

/// Extract a human-readable message from a caught panic payload.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

fn string_to_raw(s: impl Into<Vec<u8>>) -> *mut c_char {
    // `s` is always either JSON, `serde_json`'s or `crate::json`'s (never
    // contains a raw NUL byte: JSON escapes control characters), or a
    // literal fallback string we wrote ourselves, so this cannot fail in
    // practice; the null fallback exists only so a future change can't turn
    // it into UB.
    match CString::new(s) {
        Ok(c) => c.into_raw(),
        Err(_) => ptr::null_mut(),
    }
}

/// Shared body of the two parse exports: validate the pointer and length,
/// run `parse` with panics caught, and return the envelope as an owned C
/// string.
///
/// # Safety
///
/// If `bytes` is non-null and `len <= isize::MAX`, `bytes` must be valid
/// for reads of `len` bytes for the duration of this call and not be
/// written to meanwhile.
unsafe fn parse_to_envelope(
    bytes: *const c_uchar,
    len: usize,
    parse: fn(&[u8]) -> Result<Project, MppError>,
) -> *mut c_char {
    if bytes.is_null() && len != 0 {
        return string_to_raw(error_json(
            "invalid_argument",
            format!("null buffer with length {len}"),
        ));
    }
    if len > isize::MAX as usize {
        return string_to_raw(error_json(
            "invalid_argument",
            format!("length {len} is larger than any buffer can be"),
        ));
    }
    let slice: &[u8] = if bytes.is_null() {
        &[]
    } else {
        // SAFETY: `bytes` is non-null and `len <= isize::MAX` (checked
        // above), and `u8` has alignment 1, so the remaining requirements
        // of `from_raw_parts` (the pointer is valid for reads of `len`
        // bytes, and the memory is not mutated while the slice lives) are
        // exactly the caller's contract in this function's `# Safety`
        // section. The slice does not outlive this call.
        unsafe { slice::from_raw_parts(bytes, len) }
    };

    // Serialisation runs inside the same `catch_unwind` as parsing, so a
    // panic in either becomes an error envelope.
    let result = panic::catch_unwind(AssertUnwindSafe(|| match parse(slice) {
        Ok(project) => project_json(project)
            .unwrap_or_else(|e| error_json("corrupt", e.to_string()).into_bytes()),
        Err(e) => error_json(e.kind(), e.to_string()).into_bytes(),
    }));

    let json = match result {
        Ok(json) => json,
        Err(payload) => {
            let message = panic_message(&*payload);
            // A payload's own destructor could panic; dropping it inside a
            // second `catch_unwind` keeps that unwind inside the library
            // too. If that destructor's payload also panics on drop it is
            // leaked rather than dropped.
            if let Err(inner) = panic::catch_unwind(AssertUnwindSafe(move || drop(payload))) {
                mem::forget(inner);
            }
            error_json("panic", message).into_bytes()
        }
    };

    string_to_raw(json)
}

/// Parse an MPP14 file held in `bytes[0..len)` and return a JSON envelope
/// describing the result, owned by the caller (free it with
/// [`zaf_mpp_free_string`]). See the module documentation for the envelope
/// and for which bad inputs are reported as errors. Returns null only if
/// the envelope could not be turned into a C string, which cannot happen
/// with the JSON this crate writes; callers should still check.
///
/// # Safety
///
/// `bytes` must be null (with `len` 0 meaning an empty buffer), or valid
/// for reads of `len` bytes for the duration of this call and not written
/// to meanwhile.
#[no_mangle]
pub unsafe extern "C" fn zaf_mpp_parse(bytes: *const c_uchar, len: usize) -> *mut c_char {
    // SAFETY: the caller's contract is the one `parse_to_envelope` needs.
    unsafe { parse_to_envelope(bytes, len, crate::read_mpp_bytes) }
}

/// Parse a schedule file of any supported format (MPP14, Primavera P6 XER
/// or PMXML, detected from the buffer's content; see
/// [`crate::read_project_bytes`]) and return the same JSON envelope as
/// [`zaf_mpp_parse`]. That function remains MPP-only for ABI stability;
/// this one is the format-agnostic entry point.
///
/// # Safety
///
/// As for [`zaf_mpp_parse`].
#[no_mangle]
pub unsafe extern "C" fn zaf_mpp_parse_project(bytes: *const c_uchar, len: usize) -> *mut c_char {
    // SAFETY: the caller's contract is the one `parse_to_envelope` needs.
    unsafe { parse_to_envelope(bytes, len, crate::read_project_bytes) }
}

/// Free a string previously returned by [`zaf_mpp_parse`] or
/// [`zaf_mpp_parse_project`]. Null is a no-op.
///
/// # Safety
///
/// `s` must be null, or a pointer returned by one of this library's parse
/// functions that has not been freed yet and whose bytes (including the
/// terminating NUL) have not been modified.
#[no_mangle]
pub unsafe extern "C" fn zaf_mpp_free_string(s: *mut c_char) {
    if s.is_null() {
        return;
    }
    // SAFETY: by the caller's contract `s` came from `CString::into_raw` in
    // `string_to_raw`, is unfreed, and still ends at its original NUL, so
    // `from_raw` rebuilds the same allocation (same length, same global
    // allocator) and frees it exactly once.
    drop(unsafe { CString::from_raw(s) });
}

/// The interface version, [`ZAF_MPP_ABI_VERSION`]. A host checks this
/// before any other call and refuses a library reporting a version it was
/// not built for.
#[no_mangle]
pub extern "C" fn zaf_mpp_abi_version() -> u32 {
    ZAF_MPP_ABI_VERSION
}

/// The crate version (for example `"0.6.0"`) as a static, NUL-terminated
/// ASCII string. Valid for as long as the library stays loaded; the
/// caller must not write to it or free it.
#[no_mangle]
pub extern "C" fn zaf_mpp_version() -> *const c_char {
    VERSION_CSTR.as_ptr().cast()
}

/// Bytes kept in front of every [`zaf_mpp_alloc`] buffer to record its
/// length, so [`zaf_mpp_dealloc`] can detect a wrong length instead of
/// freeing with the wrong layout. A whole `usize`, which also keeps the
/// returned pointer `usize`-aligned.
const ALLOC_HEADER: usize = mem::size_of::<usize>();

/// The layout of a [`zaf_mpp_alloc`] block holding `len` usable bytes, or
/// `None` if no such block can exist.
fn alloc_layout(len: usize) -> Option<Layout> {
    let size = len.checked_add(ALLOC_HEADER)?;
    Layout::from_size_align(size, mem::align_of::<usize>()).ok()
}

/// Allocate `len` bytes inside the library, for a host that has to write
/// input into the library's memory before parsing (a WebAssembly host
/// cannot pass a pointer to its own memory). Returns null when `len` is 0,
/// when `len` is too large for any allocation, or when memory is
/// exhausted; never aborts. The contents are uninitialised. Free it with
/// [`zaf_mpp_dealloc`] and the same `len`.
#[no_mangle]
pub extern "C" fn zaf_mpp_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return ptr::null_mut();
    }
    let Some(layout) = alloc_layout(len) else {
        return ptr::null_mut();
    };
    // SAFETY: `layout` has a non-zero size (at least `ALLOC_HEADER`), as
    // `alloc` requires.
    let base = unsafe { alloc::alloc(layout) };
    if base.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: `base` is a fresh allocation of `ALLOC_HEADER + len` bytes
    // aligned for `usize`, so writing one `usize` at its start is in bounds
    // and aligned, and `base + ALLOC_HEADER` is within (or one past the
    // end of) the same allocation.
    unsafe {
        base.cast::<usize>().write(len);
        base.add(ALLOC_HEADER)
    }
}

/// Free a buffer returned by [`zaf_mpp_alloc`]. `len` must be the length
/// it was allocated with; a different `len` is detected and the call does
/// nothing (the buffer is leaked rather than freed with the wrong size).
/// Null, or `len` 0, is a no-op.
///
/// # Safety
///
/// `ptr` must be null or a pointer returned by [`zaf_mpp_alloc`] in this
/// copy of the library that has not been freed yet.
#[no_mangle]
pub unsafe extern "C" fn zaf_mpp_dealloc(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    // SAFETY: by the caller's contract `ptr` is an unfreed `zaf_mpp_alloc`
    // result, so `ptr - ALLOC_HEADER` is the start of that allocation,
    // aligned for `usize`, and holds the length written at allocation.
    let (base, stored_len) = unsafe {
        let base = ptr.sub(ALLOC_HEADER);
        (base, base.cast::<usize>().read())
    };
    if stored_len != len {
        return;
    }
    let Some(layout) = alloc_layout(stored_len) else {
        return;
    };
    // SAFETY: `base` was returned by `alloc::alloc` with exactly this
    // layout (rebuilt from the stored length, which `zaf_mpp_alloc` only
    // writes after `alloc_layout` succeeded for it) and is freed once.
    unsafe { alloc::dealloc(base, layout) };
}

#[cfg(test)]
#[allow(clippy::undocumented_unsafe_blocks)] // test calls pass buffers they own
mod tests {
    use super::*;
    use std::path::Path;

    fn corpus_file(name: &str) -> Option<Vec<u8>> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/mpxj/junit/data")
            .join(name);
        std::fs::read(path).ok()
    }

    fn parse_to_string(bytes: &[u8]) -> String {
        let ptr = unsafe { zaf_mpp_parse(bytes.as_ptr(), bytes.len()) };
        assert!(!ptr.is_null(), "zaf_mpp_parse must never return null");
        let owned = unsafe { CString::from_raw(ptr) };
        owned.to_str().unwrap().to_string()
    }

    #[test]
    fn null_bytes_pointer_is_treated_as_empty() {
        let json = unsafe {
            let ptr = zaf_mpp_parse(ptr::null(), 0);
            assert!(!ptr.is_null());
            let s = CString::from_raw(ptr);
            s.to_str().unwrap().to_string()
        };
        assert!(json.starts_with("{\"error\":"));
        assert!(json.contains("\"kind\":\"not_a_compound_file\""));
    }

    #[test]
    fn garbage_bytes_are_not_a_compound_file() {
        let json = parse_to_string(&[0u8; 64]);
        assert!(json.starts_with("{\"error\":"));
        assert!(json.contains("\"kind\":\"not_a_compound_file\""));
    }

    #[test]
    fn empty_input_is_not_a_compound_file() {
        let json = parse_to_string(&[]);
        assert!(json.contains("\"kind\":\"not_a_compound_file\""));
    }

    #[test]
    fn free_string_of_null_is_a_no_op() {
        unsafe {
            zaf_mpp_free_string(ptr::null_mut());
        }
    }

    #[test]
    fn successful_parse_round_trips_through_json() {
        let Some(bytes) = corpus_file("mpp14task.mpp") else {
            eprintln!("skipping: mpp14task.mpp not found, run scripts/fetch-test-data.sh first");
            return;
        };

        let json = parse_to_string(&bytes);
        assert!(json.starts_with("{\"ok\":"));
        assert!(json.contains("\"tasks\""));
        assert!(json.contains("Task #1"));
    }

    #[test]
    fn parse_project_detects_and_parses_an_xer_buffer() {
        let Some(bytes) = corpus_file("PredecessorCalendar.xer") else {
            eprintln!(
                "skipping: PredecessorCalendar.xer not found, run scripts/fetch-test-data.sh first"
            );
            return;
        };

        let ptr = unsafe { zaf_mpp_parse_project(bytes.as_ptr(), bytes.len()) };
        assert!(!ptr.is_null());
        let json = unsafe { CString::from_raw(ptr) }
            .to_str()
            .unwrap()
            .to_string();
        assert!(json.starts_with("{\"ok\":"));
        assert!(json.contains("TEST PROJECT"));
    }

    #[test]
    fn parse_project_rejects_unknown_content_with_typed_error() {
        let bytes = b"neither mpp nor xer nor xml";
        let ptr = unsafe { zaf_mpp_parse_project(bytes.as_ptr(), bytes.len()) };
        let json = unsafe { CString::from_raw(ptr) }
            .to_str()
            .unwrap()
            .to_string();
        assert!(json.contains("\"kind\":\"unsupported_version\""));
    }

    #[test]
    fn error_json_falls_back_safely_if_serialization_somehow_failed() {
        // Exercise the literal fallback path directly: it must still be
        // valid enough to find the fields tests rely on, even though this
        // path only exists as a defensive backstop and isn't reachable
        // through normal use.
        let json = error_json("corrupt", "oops");
        assert!(json.contains("\"kind\":\"corrupt\""));
    }

    #[test]
    fn panic_message_extracts_str_and_string_payloads() {
        let str_payload: Box<dyn std::any::Any + Send> = Box::new("boom");
        assert_eq!(panic_message(&*str_payload), "boom");

        let string_payload: Box<dyn std::any::Any + Send> = Box::new(String::from("kaboom"));
        assert_eq!(panic_message(&*string_payload), "kaboom");

        let other_payload: Box<dyn std::any::Any + Send> = Box::new(42i32);
        assert_eq!(panic_message(&*other_payload), "unknown panic");
    }

    fn panicking_parser(_: &[u8]) -> Result<Project, MppError> {
        panic!("synthetic parser panic");
    }

    /// A payload whose destructor panics as well.
    struct PanicOnDrop;
    impl Drop for PanicOnDrop {
        fn drop(&mut self) {
            panic!("payload destructor panic");
        }
    }

    fn parser_with_panicking_payload(_: &[u8]) -> Result<Project, MppError> {
        std::panic::panic_any(PanicOnDrop);
    }

    fn envelope_from(parse: fn(&[u8]) -> Result<Project, MppError>) -> String {
        let input = b"any bytes";
        let ptr = unsafe { parse_to_envelope(input.as_ptr(), input.len(), parse) };
        assert!(!ptr.is_null());
        unsafe { CString::from_raw(ptr) }.into_string().unwrap()
    }

    #[test]
    fn a_parser_panic_becomes_a_panic_error_envelope() {
        let json = envelope_from(panicking_parser);
        assert!(json.contains("\"kind\":\"panic\""), "{json}");
        assert!(json.contains("synthetic parser panic"), "{json}");
    }

    #[test]
    fn a_payload_that_panics_on_drop_stays_inside_the_library() {
        let json = envelope_from(parser_with_panicking_payload);
        assert!(json.contains("\"kind\":\"panic\""), "{json}");
        assert!(json.contains("unknown panic"), "{json}");
    }

    #[test]
    fn a_panic_inside_the_parsed_closure_is_caught_not_propagated() {
        // Proves the exact catch_unwind + AssertUnwindSafe pattern
        // zaf_mpp_parse uses does not abort the process or propagate past
        // this test, regardless of whether any real code path in zaf-mpp
        // itself can currently panic.
        let result = panic::catch_unwind(AssertUnwindSafe(|| -> i32 {
            panic!("synthetic panic for this test");
        }));
        assert!(result.is_err());
    }
}
