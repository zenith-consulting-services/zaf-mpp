# Changelog

## 0.5.1

### Changed output

- XER and PMXML: a file with several exported projects now gives the first
  one that has activities. It gave the first one even when that was empty,
  as MPXJ does. Files with one project, and files where no exported project
  has activities, read as before.

## 0.5.0

### Breaking for Rust callers

- `Task` has a new public field, `custom_fields`. Code that builds a `Task`
  with a struct literal must set it.

### Added

- MPP: task custom fields, in `Task::custom_fields` and in the JSON as
  `custom_fields` on each task: Text, Start, Finish, Number, Date, Duration,
  Cost, Flag and Outline Code, each with the alias the user gave the field.
  See the README for the shape. P6 tasks have an empty list. Contributed by
  @christoubia (#8).

### Changed output

- PMXML: an activity with no `TotalFloat` or `FreeFloat` in the file, which
  is how P6 usually writes it, now has both calculated from its remaining
  early and late dates, as in MPXJ 16.12.2, and is critical when its total
  float is within the project's limit. A value in the file is still used as
  it is, and projects that define critical by longest path still use P6's
  own flag. An activity without the dates needed has no float and is not
  critical.
- PMXML: a completed activity has a free float of 0. It had none. Without
  late dates, an activity in progress no longer has a start slack of 0.

### Limits

- MPP: the text and aliases of a file's custom fields may total 16 times the
  size of the file plus 1 MiB: `output_too_large`.

## 0.4.0

### Breaking for Rust callers

- `MppError` has two new variants, `NestingTooDeep` and `OutputTooLarge`,
  and is now `#[non_exhaustive]`: a `match` on it outside this crate needs a
  wildcard arm. Later variants will then not break callers. `MppError::kind`
  returns `nesting_too_deep` and `output_too_large` for the new ones.

### Changed for C and WebAssembly callers

- A null input pointer with a non-zero length is now an error of kind
  `invalid_argument`. It was read as an empty file. Null with length 0 is
  still an empty file. A length larger than any buffer can be is an
  `invalid_argument` error too.
- New error kinds: `invalid_argument`, `nesting_too_deep` and
  `output_too_large`. The interface version, `zaf_mpp_abi_version()`, is 1.

### Changed output

- MPP: deleted assignment records, assignments whose task was not read, and
  repeated assignments of one resource to one task are no longer returned,
  as in MPXJ. Some files therefore give fewer assignments.
- MPP: task milestone and manually scheduled flags are read from the first
  duplicate metadata record, as in MPXJ.
- MPP: a negative name length in a calendar exception ends the exceptions of
  that calendar, as in MPXJ. Exception names are read within their stated
  length, and a day or exception has at most six working periods.
- MPP: fields placed outside their record are absent.
- P6: activity IDs that are also WBS IDs are replaced in file order, as in
  MPXJ, so the same file always gives the same IDs. The order varied from
  run to run before.
- P6: when a WBS ID is repeated, its activities and child WBS are returned
  once.
- P6: the duration of a summary spanning more than 3660 days can differ in
  its last decimal places.
- P6: dates outside the years 1000 to 9999 are read as missing.
- Notes: an invalid RTF hex escape is dropped without the markup after it,
  and a single hex digit before a backslash is read as that digit.

### Limits

Files past these limits are refused with an error. Real schedules stay far
below them.

- 128 levels of nested input (`MAX_NESTING_DEPTH`) and 1024 WBS or task
  outline levels (`MAX_OUTLINE_DEPTH`): `nesting_too_deep`.
- 64 MiB of WBS codes in one file (`MAX_WBS_TEXT_BYTES`): `output_too_large`.
- PMXML: 128 XML namespace declarations in scope at one element and 1024
  attributes on one element: `corrupt`.

### Added

- `zaf_mpp_abi_version`, `zaf_mpp_version`, `zaf_mpp_alloc` and
  `zaf_mpp_dealloc`, the header `include/zaf_mpp.h`, and a WebAssembly build
  (`scripts/build-wasm.sh`).

### Dependencies

- `roxmltree` 0.21.3. It rejects some XML that is not well formed and was
  accepted before, such as character references to surrogates.
