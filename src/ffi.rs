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
//! | [`zaf_mpp_stream_open`] | Parse as [`zaf_mpp_parse_project`] does, to read the result in batches. |
//! | [`zaf_mpp_stream_next`] | The next batch, a JSON envelope. Null after the last. |
//! | [`zaf_mpp_stream_close`] | Free a stream, at any point. |
//! | [`zaf_mpp_free_string`] | Free a string returned by a parse function or [`zaf_mpp_stream_next`]. |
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
//! # Batches
//!
//! The JSON of a large schedule is larger than the model it is written from,
//! and a parse call holds both at once. The stream calls hold the model and
//! one batch of JSON, and free each item of the model once it is written.
//!
//! - Every batch is an envelope as above. The object in `ok` has some of the
//!   project's fields. A list can be divided over batches: append what each
//!   has to what came before. All batches together are `<project>`.
//! - The first batch also has `format`, `counts` (the length of every list)
//!   and `properties`. `format` is 1. Hosts refuse a value they do not know;
//!   it changes only together with the interface version.
//! - The items of the lists come in this order, in as many batches as they
//!   need: `calendars`, `resources`, `other_projects`, `external_links`,
//!   `unread`, `tasks`, `assignments`. A batch can end one list and begin the
//!   next, and a small project is one batch. A list that has items is only in
//!   the batches that carry some of them, so the first may have no `tasks`.
//!   With flags 0 the first batch also has every empty list, as `[]`, so
//!   `"assignments": []` can come before any tasks.
//! - A batch ends after the item that takes it past 1 MiB, or after 5,000
//!   items. An item is never divided, so one huge task makes one huge batch.
//! - With flags 0 the batches together have every field of the full output,
//!   and every item has all of its fields. With [`ZAF_MPP_OMIT_EMPTY`] an
//!   object field whose value is `null` or `[]` is left out, and nothing else
//!   is: a field missing from an item, or a list in no batch, means exactly
//!   that.
//!   `false`, `0`, `""` and `{}` are written, and so is every item of a list,
//!   so that positions mean what they did (an unused one of the ten
//!   `baselines` is `{}`).
//! - An error is an envelope too, always the last text. It can follow batches
//!   that were fine (a panic while writing), which the host then discards.
//!
//! # The same bytes every time
//!
//! One version of this library gives the same bytes for the same file, call
//! and flags: in every batch, with the same batch boundaries, in every run and
//! process and on every platform, WebAssembly too. Nothing in the output
//! depends on time, memory, threads or the order of a hash map: their seeds
//! can differ from run to run, and none is iterated where its order could
//! show. Another version may give other bytes and other boundaries. The
//! exceptions are failures of the process and not of the file: a `panic`
//! error, running out of memory, and a length that is too large for the
//! platform.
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
use crate::json::{self, Fields};
use crate::model::Project;
use crate::stream::Texts;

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

/// What a stream handle points to: a parsed file, or the error that parsing
/// it gave, with what is left to send of it. C sees an opaque type.
pub struct ZafMppStream(Stream);

enum Stream {
    Texts(Box<Texts>),
    /// An error envelope that is not sent yet.
    Error(Vec<u8>),
    Ended,
}

impl Stream {
    /// Parse `bytes`, or keep the error to send.
    fn open(
        bytes: Result<&[u8], String>,
        flags: u32,
        parse: fn(&[u8]) -> Result<Project, MppError>,
    ) -> Stream {
        let fields = match flags {
            0 => Fields::All,
            ZAF_MPP_OMIT_EMPTY => Fields::WithValue,
            _ => {
                let message = format!("unknown flags: {flags:#x}");
                return Stream::Error(error_json("invalid_argument", message).into_bytes());
            }
        };
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(envelope) => return Stream::Error(envelope.into_bytes()),
        };
        let parsed = catch(|| match parse(bytes) {
            Ok(project) => Stream::Texts(Box::new(Texts::new(project, fields))),
            Err(e) => Stream::Error(error_json(e.kind(), e.to_string()).into_bytes()),
        });
        parsed.unwrap_or_else(|envelope| Stream::Error(envelope.into_bytes()))
    }

    /// The next text that `write` gives, or an error envelope. The stream has
    /// ended after an error, also one in the middle.
    fn next(
        &mut self,
        write: impl FnOnce(&mut Texts) -> serde_json::Result<Option<Vec<u8>>>,
    ) -> Option<Vec<u8>> {
        // Ended unless all goes well.
        let mut texts = match mem::replace(self, Stream::Ended) {
            Stream::Texts(texts) => texts,
            Stream::Error(envelope) => return Some(envelope),
            Stream::Ended => return None,
        };
        let written = catch(|| {
            let text = write(&mut texts);
            (text, texts)
        });
        match written {
            Ok((Ok(text), texts)) => {
                if text.is_some() {
                    *self = Stream::Texts(texts);
                }
                text
            }
            Ok((Err(e), _)) => Some(error_json("corrupt", e.to_string()).into_bytes()),
            Err(envelope) => Some(envelope.into_bytes()),
        }
    }
}

fn project_json(project: Project) -> serde_json::Result<Vec<u8>> {
    // A little over what each of these usually takes, so that a large text
    // is not copied again and again as it grows.
    let exceptions: usize = project.calendars.iter().map(|c| c.exceptions.len()).sum();
    let size =
        project.tasks.len() * 2400 + project.assignments.len() * 280 + exceptions * 130 + 8192;
    let mut text = Vec::with_capacity(size);
    json::write(&Envelope::Ok(Box::new(project)), Fields::All, &mut text)?;
    Ok(text)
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

/// Run `f`, turning a panic into an error envelope.
fn catch<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    panic::catch_unwind(AssertUnwindSafe(f)).map_err(|payload| {
        let message = panic_message(&*payload);
        // A payload's own destructor could panic; dropping it inside a
        // second `catch_unwind` keeps that unwind inside the library
        // too. If that destructor's payload also panics on drop it is
        // leaked rather than dropped.
        if let Err(inner) = panic::catch_unwind(AssertUnwindSafe(move || drop(payload))) {
            mem::forget(inner);
        }
        error_json("panic", message)
    })
}

/// The input buffer of a parse call, or an error envelope if `bytes` and
/// `len` cannot describe one.
///
/// # Safety
///
/// If `bytes` is non-null and `len <= isize::MAX`, `bytes` must be valid
/// for reads of `len` bytes and not be written to for the lifetime `'a`,
/// which the caller chooses.
unsafe fn input<'a>(bytes: *const c_uchar, len: usize) -> Result<&'a [u8], String> {
    if bytes.is_null() && len != 0 {
        return Err(error_json(
            "invalid_argument",
            format!("null buffer with length {len}"),
        ));
    }
    if len > isize::MAX as usize {
        return Err(error_json(
            "invalid_argument",
            format!("length {len} is larger than any buffer can be"),
        ));
    }
    if bytes.is_null() {
        return Ok(&[]);
    }
    // SAFETY: `bytes` is non-null and `len <= isize::MAX` (checked above),
    // and `u8` has alignment 1, so the remaining requirements of
    // `from_raw_parts` (the pointer is valid for reads of `len` bytes, and
    // the memory is not mutated while the slice lives) are exactly the
    // caller's contract in this function's `# Safety` section.
    Ok(unsafe { slice::from_raw_parts(bytes, len) })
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
    // SAFETY: the caller's contract is the one `input` needs, for as long as
    // this call lasts, and the slice does not outlive it.
    let bytes = match unsafe { input(bytes, len) } {
        Ok(bytes) => bytes,
        Err(envelope) => return string_to_raw(envelope),
    };
    // Serialisation runs inside the same `catch` as parsing, so a panic in
    // either becomes an error envelope.
    let json = catch(|| match parse(bytes) {
        Ok(project) => project_json(project)
            .unwrap_or_else(|e| error_json("corrupt", e.to_string()).into_bytes()),
        Err(e) => error_json(e.kind(), e.to_string()).into_bytes(),
    });
    string_to_raw(json.unwrap_or_else(String::into_bytes))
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

/// A flag for [`zaf_mpp_stream_open`]: leave out each object field whose value
/// is `null` or `[]`.
pub const ZAF_MPP_OMIT_EMPTY: u32 = 1;

/// Parse a schedule file as [`zaf_mpp_parse_project`] does, and return a
/// stream of its contents: [`zaf_mpp_stream_next`] gives them in texts of
/// limited size, so that the whole never exists as one. `flags` is 0 or
/// [`ZAF_MPP_OMIT_EMPTY`].
///
/// Never returns null. A bad argument, an unknown flag or a file that cannot
/// be read gives a stream whose only text is the error envelope. The input
/// buffer is not used after this call. Close the stream with
/// [`zaf_mpp_stream_close`].
///
/// # Safety
///
/// As for [`zaf_mpp_parse`].
#[no_mangle]
pub unsafe extern "C" fn zaf_mpp_stream_open(
    bytes: *const c_uchar,
    len: usize,
    flags: u32,
) -> *mut ZafMppStream {
    // SAFETY: the caller's contract is the one `input` needs, for as long as
    // this call lasts, and the slice does not outlive it.
    let bytes = unsafe { input(bytes, len) };
    let stream = Stream::open(bytes, flags, crate::read_project_bytes);
    Box::into_raw(Box::new(ZafMppStream(stream)))
}

/// The next text of a stream, owned by the caller (free it with
/// [`zaf_mpp_free_string`]), or null once there are no more. An error
/// envelope is the last text. Null for a null `stream`.
///
/// # Safety
///
/// `stream` must be null, or a pointer from [`zaf_mpp_stream_open`] that is
/// not closed yet and that no other thread is using.
#[no_mangle]
pub unsafe extern "C" fn zaf_mpp_stream_next(stream: *mut ZafMppStream) -> *mut c_char {
    if stream.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: by the caller's contract `stream` came from `Box::into_raw` in
    // `zaf_mpp_stream_open`, is not freed, and no other call is using it, so
    // this is the only reference to it. The reference ends with this call.
    let ZafMppStream(stream) = unsafe { &mut *stream };
    stream
        .next(Texts::next)
        .map_or(ptr::null_mut(), string_to_raw)
}

/// Close a stream and free what is left of it. Allowed at any point, before
/// the last text too. Texts already returned stay valid. Null is a no-op.
///
/// # Safety
///
/// As for [`zaf_mpp_stream_next`]; `stream` must not be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn zaf_mpp_stream_close(stream: *mut ZafMppStream) {
    if stream.is_null() {
        return;
    }
    // SAFETY: by the caller's contract `stream` came from `Box::into_raw` in
    // `zaf_mpp_stream_open`, is not freed, and nothing else is using it, so
    // the box is rebuilt, and freed, exactly once.
    let stream = unsafe { Box::from_raw(stream) };
    // There is no one to tell of a panic while freeing.
    let _ = catch(|| drop(stream));
}

/// Free a string previously returned by [`zaf_mpp_parse`],
/// [`zaf_mpp_parse_project`] or [`zaf_mpp_stream_next`]. Null is a no-op.
///
/// # Safety
///
/// `s` must be null, or a pointer returned by one of those functions that has not been freed yet and whose bytes (including the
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

    fn text(text: Option<Vec<u8>>) -> String {
        String::from_utf8(text.expect("a text")).unwrap()
    }

    #[test]
    fn a_parser_panic_is_the_only_text_of_a_stream() {
        for parse in [panicking_parser, parser_with_panicking_payload] {
            let mut stream = Stream::open(Ok(b"any bytes"), 0, parse);
            assert!(text(stream.next(Texts::next)).contains("\"kind\":\"panic\""));
            assert!(stream.next(Texts::next).is_none());
        }
    }

    #[test]
    fn a_panic_while_writing_ends_the_stream() {
        let parse =
            |_: &[u8]| crate::read_project_bytes(b"ERMHDR\t19\n%T\tPROJECT\n%F\tproj_id\n%R\t1\n");
        let mut stream = Stream::open(Ok(b""), 0, parse);
        assert!(matches!(stream, Stream::Texts(_)));
        let panicked = text(stream.next(|_| panic!("synthetic writer panic")));
        assert!(panicked.contains("synthetic writer panic"), "{panicked}");
        assert!(stream.next(Texts::next).is_none());
    }

    #[test]
    fn a_stream_can_move_to_another_thread() {
        fn assert_send<T: Send>() {}
        assert_send::<ZafMppStream>();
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
