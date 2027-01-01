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
 *   zaf_mpp_alloc                 zaf_mpp_dealloc        with the same len
 *   zaf_mpp_version               never                  static, read-only
 *   parse input buffer            the caller             borrowed for the call
 *
 * Every pointer the library returns comes from its own allocator. Never pass
 * one to the host's free(), never pass a host pointer to a library free
 * function, and never mix the two free functions.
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
 * Version 2 has the same functions and result shapes as version 1, but two P6
 * fields changed meaning. A task's percent_complete follows the activity's
 * percent complete type (it was always duration percent complete), and on a
 * WBS row it is the row's own duration percent complete (it was an average of
 * its activities). For PMXML a task's baseline is the project's current
 * baseline when the file has it (it was always the planned dates).
 *
 * Handled safely: input NULL with len 0 (an empty file); input NULL with
 * len > 0, or len > PTRDIFF_MAX (invalid_argument, the pointer is not read);
 * any bytes, including invalid UTF-8; free of NULL; zaf_mpp_dealloc with a
 * wrong len (ignored, nothing freed); zaf_mpp_alloc(0) or an impossible size
 * (returns NULL).
 *
 * Undefined behaviour (the library cannot detect it): an input pointer not
 * readable for len bytes; changing the input during a call; double free;
 * freeing a pointer the library did not return, or one from another loaded
 * copy of the library; writing to a returned string or to the version string.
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
 * Calls keep no state between them and may run concurrently on different
 * buffers. A caught panic still writes a line to stderr (Rust's panic hook).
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

/* Free a string returned by zaf_mpp_parse_project or zaf_mpp_parse. NULL is
 * a no-op. */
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
