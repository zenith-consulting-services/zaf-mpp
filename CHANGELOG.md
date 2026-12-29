# Changelog

## 0.4.0

### Breaking for Rust callers

- `MppError` has two new variants, `NestingTooDeep` and `OutputTooLarge`,
  and is now `#[non_exhaustive]`: a `match` on it outside this crate needs a
  wildcard arm. Later variants will then not break callers. `MppError::kind`
  returns `nesting_too_deep` and `output_too_large` for the new ones.

### Changed for C and WebAssembly callers

- A null input pointer with a non-zero length is now an error of kind
  `invalid_argument`. It was read as an empty file. Null with length 0 is
  still an empty file.
- New error kinds: `invalid_argument`, `nesting_too_deep` and
  `output_too_large`. The interface version, `zaf_mpp_abi_version()`, is 1.

### Changed output

- MPP: deleted assignment records, assignments whose task was not read, and
  repeated assignments of one resource to one task are no longer returned,
  as in MPXJ. Some files therefore give fewer assignments.
- MPP: task milestone and manually scheduled flags are read from the first
  duplicate metadata record, as in MPXJ.
- MPP: an invalid name length in a calendar exception ends the exceptions of
  that calendar, as in MPXJ, and fields placed outside their record are
  absent.
- P6: an empty WBS code separator is read as `.`. Any other separator is
  used in full, as before and as in MPXJ.
- P6: dates outside the years 1000 to 9999 are read as missing.
- Notes: an invalid RTF hex escape is dropped and the rest of the note kept.

### Limits

Files past these limits are refused with an error. Real schedules stay far
below them.

- 128 levels of nested input (`MAX_NESTING_DEPTH`) and 1024 WBS levels
  (`MAX_OUTLINE_DEPTH`): `nesting_too_deep`.
- 64 MiB of WBS codes in one file (`MAX_WBS_TEXT_BYTES`): `output_too_large`.
- PMXML: 128 XML namespace declarations in scope at one element and 1024
  attributes on one element: `corrupt`.

### Added

- `zaf_mpp_parse_project`, `zaf_mpp_abi_version`, `zaf_mpp_version`,
  `zaf_mpp_alloc` and `zaf_mpp_dealloc`, the header `include/zaf_mpp.h`, and
  a WebAssembly build (`scripts/build-wasm.sh`).

### Dependencies

- `roxmltree` 0.21.3. It rejects some XML that is not well formed and was
  accepted before, such as character references to surrogates.
