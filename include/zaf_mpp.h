/*
 * Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
 * version 2.1 or later.
 *
 * C interface of zaf-mpp, ABI version 2. The same functions are exported by
 * the native library (libzaf_mpp.dylib, libzaf_mpp.so, zaf_mpp.dll) and by
 * zaf_mpp.wasm, where every pointer is a 32-bit offset into the module's
 * exported `memory` and size_t is 32 bits. src/ffi.rs is the implementation
 * and documents the same contract; the two change together.
 *
 * Ownership, in one place:
 *
 *   returned by                   freed by               notes
 *   zaf_mpp_parse_project         zaf_mpp_free_string    exactly once
 *   zaf_mpp_parse                 zaf_mpp_free_string    exactly once
 *   zaf_mpp_stream_next           zaf_mpp_free_string    exactly once
 *   zaf_mpp_stream_open           zaf_mpp_stream_close   exactly once
 *   zaf_mpp_alloc                 zaf_mpp_dealloc        with the same len
 *   zaf_mpp_version               never                  static, read-only
 *   parse input buffer            the caller             borrowed for the call
 *
 * Every pointer the library returns comes from its own allocator. Never pass
 * one to the host's free(), never pass a host pointer to a library free
 * function, and never mix the library's free functions.
 *
 * Results. Each parse call returns a NUL-terminated UTF-8 JSON string:
 *   {"ok": <project>}
 *   {"error": {"kind": "<kind>", "message": "<text>"}}
 * <project> is zaf-mpp's Project model (src/model.rs) in full. <kind> is one
 * of not_a_compound_file, unsupported_version, password_protected, corrupt,
 * io, nesting_too_deep, output_too_large, invalid_argument, panic. Any
 * number inside <project> may be null: a non-finite value (NaN or infinity,
 * which XER and PMXML text can carry) is written as null, so decode every
 * number as "number or null". New project fields and new error kinds may
 * be added without changing the ABI version: ignore unknown fields and
 * treat an unknown kind as a failed parse. Anything else that changes
 * increments the ABI version.
 *
 * README.md describes the fields that need explaining. Two P6 properties,
 * lag_calendar and start_to_start_lag_from, are null when the file does not
 * say and "Unknown" when it has a value the library does not know. A P6 task's
 * external_early_start and external_late_finish are dates or null.
 *
 * One call or batches. zaf_mpp_parse_project returns the whole project as one
 * JSON text: the simplest choice, and fine for most schedules. That text is
 * larger than the parsed project, and for a moment both are in memory. Use
 * the zaf_mpp_stream_ functions when schedules can be very large (tens of
 * thousands of tasks), or where memory is short, as in a browser: they give
 * the same contents in batches of about 1 MiB, and free what they have given.
 *
 *   zaf_mpp_stream *stream = zaf_mpp_stream_open(bytes, len, 0);
 *   char *text;
 *   while ((text = zaf_mpp_stream_next(stream)) != NULL) {
 *       ... read the JSON in text ...
 *       zaf_mpp_free_string(text);
 *   }
 *   zaf_mpp_stream_close(stream);
 *
 * What a batch is. Each text is {"ok": {...}} with some of the project's
 * fields. Append every list to what earlier batches had of it; all batches
 * together are <project>. In order:
 *   format       1. Refuse a value you do not know. It changes only together
 *                with the interface version. In the first batch only, as are
 *                the next two.
 *   counts       how many items each list has in all, {"tasks": 37, ...}
 *   properties   as in <project>
 *   calendars, resources, other_projects, external_links, unread, tasks,
 *   assignments  their items in this order, in as many batches as they need
 * A list that has items is only in the batches that carry some of them, so
 * the first batch may have no tasks. With flags 0 the first batch also has
 * every empty list, as [], so "assignments": [] can come before any tasks.
 * A batch can end one list and begin the next; a small project is one batch.
 * A batch ends after the item that takes it past 1 MiB, or after 5,000 items.
 * An item is never divided, so a task with a huge name is a huge batch.
 *
 * A missing field. With flags 0 the batches together have every field of
 * <project>, and every item has all of its fields. With ZAF_MPP_OMIT_EMPTY, a
 * field of an object is left out if its value is null or [], and for no other
 * reason: a field that is missing from an item, or a list that is in no batch,
 * means exactly null or [].
 * false, 0, "" and {} are always written, and so is every item of a list, so
 * that positions do not change. For example
 *   {"id": 1, "name": null, "active": false, "predecessors": [],
 *    "baselines": [{"cost": null}, {"cost": 5.0}]}
 * becomes
 *   {"id": 1, "active": false, "baselines": [{}, {"cost": 5.0}]}
 * A program must then treat a missing field as it treats null or an empty
 * list; README.md says how in C#, JavaScript and Python.
 *
 * Life of a stream. zaf_mpp_stream_open parses the file and never returns
 * NULL; the input buffer is not needed afterwards. An error (a file that
 * cannot be read, a bad argument, an unknown flag) is the first text that
 * zaf_mpp_stream_next returns, an {"error": ...} as above. After an error or
 * the last batch it returns NULL, however often it is called. An error can in
 * theory follow good batches (a panic); then discard those. Close every
 * stream once, at any point, also before the end. Texts stay valid after the
 * stream is closed.
 *
 * The same bytes every time. For the same file, function and flags, one
 * version of the library returns the same bytes, with the same batch
 * boundaries, in every run and process and on every platform, zaf_mpp.wasm
 * too. Another version may not. This leaves out failures that are not the
 * file's: a panic, out of memory, a len too large for the platform.
 *
 * Version 2 has the functions and result shapes of version 1, and the stream
 * functions. Two P6 fields changed meaning. A task's percent_complete follows
 * the activity's percent complete type (it was always duration percent
 * complete), and on a WBS row it is the row's own duration percent complete
 * (it was an average of its activities). For PMXML a task's baseline is the
 * project's current baseline when the file has it (it was always the planned
 * dates).
 *
 * Handled safely: input NULL with len 0 (an empty file); input NULL with
 * len > 0, or len > PTRDIFF_MAX (invalid_argument, the pointer is not read);
 * any bytes, including invalid UTF-8; free of NULL; next and close of a NULL
 * stream; zaf_mpp_dealloc with a wrong len (ignored, nothing freed);
 * zaf_mpp_alloc(0) or an impossible size (returns NULL).
 *
 * Undefined behaviour (the library cannot detect it): an input pointer not
 * readable for len bytes; changing the input during a call; double free;
 * freeing a pointer the library did not return, or one from another loaded
 * copy of the library; writing to a returned string or to the version string;
 * using a stream after it is closed, or from two threads at the same time.
 *
 * Bounded: input nested deeper than 128 levels, or a WBS hierarchy (as the
 * reader numbers it) deeper than 1024 levels, returns nesting_too_deep, and
 * nothing else in the reader recurses on the structure of the input, so the
 * stack a parse needs does not grow with the input. That holds for release
 * builds; an unoptimised (debug) build needs considerably more stack per
 * level. The WBS codes built for one file total at most 64 MiB
 * (output_too_large past it); a P6 WBS separator is used in full ("." if the
 * project's setting is empty) and counts towards that total. Other text
 * that is stored once and repeated in the output (MPP custom fields and
 * calendar exception names, and the names in other_projects and
 * external_links) totals at most 16 times the file's size plus 1 MiB
 * (output_too_large past it). MPP calendars can share their exceptions, and
 * each copy of one counts as 256 bytes towards that total. The repeating
 * calendar exceptions of an MPP file fall on at most 1,000,000 days in total
 * (corrupt past it). PMXML with more than 128 XML namespace declarations in
 * scope at one element, or more than 1024 attributes on one, returns
 * corrupt. P6 dates outside the years 1000 to 9999 are read as missing.
 *
 * Not caught, and fatal to a native host process: out of memory, which is
 * not a panic. A very large or hostile input can still need a lot of
 * memory, so a host that handles untrusted files should parse them in a
 * separate process, where running out of memory ends only that process
 * (which can also enforce a time limit).
 *
 * Panics. Native builds catch a panic and return {"error": {"kind": "panic"}}.
 * In zaf_mpp.wasm a panic or running out of memory traps the call. Treat any
 * exception a call throws as a failed parse: drop the instance and
 * instantiate the module again before the next call.
 *
 * WebAssembly: pointers and lengths are i32 at the boundary, so a JavaScript
 * host reads a returned pointer as `ptr >>> 0` (above 2 GiB it is negative).
 *
 * Threads. Calls share no state and may run at the same time on different
 * buffers and different streams. One stream can be used by one thread at a
 * time; it may move from one thread to another between calls. A caught panic
 * still writes a line to stderr (Rust's panic hook).
 */

#ifndef ZAF_MPP_H
#define ZAF_MPP_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define ZAF_MPP_ABI_VERSION 2u

/* The library's interface version. Check it before any other call and refuse
 * a library that does not report the version you were built for. */
uint32_t zaf_mpp_abi_version(void);

/* The library's crate version, for example "0.6.0". Static: do not free or
 * modify it. */
const char *zaf_mpp_version(void);

/* Parse an MPP14, Primavera P6 XER or P6 PMXML file held in bytes[0..len),
 * detecting the format from the content. Returns a JSON envelope the caller
 * owns and frees with zaf_mpp_free_string. Returns NULL only if the envelope
 * could not be made into a C string, which the current JSON writer cannot
 * cause; check for it anyway. */
char *zaf_mpp_parse_project(const uint8_t *bytes, size_t len);

/* As zaf_mpp_parse_project, but MPP14 only. */
char *zaf_mpp_parse(const uint8_t *bytes, size_t len);

/* A parsed file that is being read in batches. See "One call or batches". */
typedef struct zaf_mpp_stream zaf_mpp_stream;

/* A flag for zaf_mpp_stream_open: leave out fields that are null or []. See
 * "A missing field". */
#define ZAF_MPP_OMIT_EMPTY 1u

/* Parse a file as zaf_mpp_parse_project does, to read it in batches. flags is
 * 0 or ZAF_MPP_OMIT_EMPTY; any other value is an invalid_argument error.
 * Never NULL: errors come from zaf_mpp_stream_next. Free the stream with
 * zaf_mpp_stream_close. */
zaf_mpp_stream *zaf_mpp_stream_open(const uint8_t *bytes, size_t len, uint32_t flags);

/* The next batch, or the error. The caller owns it and frees it with
 * zaf_mpp_free_string. NULL when there are no more, and for a NULL stream. */
char *zaf_mpp_stream_next(zaf_mpp_stream *stream);

/* Free a stream and what is left in it, at any point. NULL is a no-op. */
void zaf_mpp_stream_close(zaf_mpp_stream *stream);

/* Free a string returned by zaf_mpp_parse_project, zaf_mpp_parse or
 * zaf_mpp_stream_next. NULL is a no-op. */
void zaf_mpp_free_string(char *s);

/* Allocate len bytes inside the library (for a host that cannot pass a
 * pointer to its own memory, such as a WebAssembly host). Uninitialised.
 * Returns NULL for len 0, an impossible len, or out of memory. */
uint8_t *zaf_mpp_alloc(size_t len);

/* Free a buffer from zaf_mpp_alloc. len must be the allocated length; a
 * different len is ignored and nothing is freed. NULL or len 0 is a no-op. */
void zaf_mpp_dealloc(uint8_t *ptr, size_t len);

#ifdef __cplusplus
}
#endif

#endif /* ZAF_MPP_H */
