# Changelog

## 0.6.0 (unreleased)

### What you get

- Corrected calendars: Project 2013 and later, repeating exceptions, and XER
  calendars that were silently replaced by a standard week.
- Durations, lag, slack and percent complete as Microsoft Project and P6
  define them, and P6's current baseline from PMXML.
- More of the plan: deadlines, inactive tasks, remaining and planned
  duration, and for P6 activity IDs and types, schedule options, secondary
  constraints, and links to other projects.
- A list of what a file has that was not read, in `unread`.
- Faster reading with much less memory, and large projects in batches over
  the C interface.
- The same bytes every time: one version of the library gives the same
  output for the same file on every platform.

### What changes for callers

- C and WebAssembly: the interface version, `zaf_mpp_abi_version()`, is now
  2. The existing functions and the JSON envelope are as before, but two P6
  fields changed meaning, described under "Changed output": a task's
  `percent_complete`, and `baseline` in PMXML. A host built for version 1
  should refuse this library until it has been checked.
- Rust: `Project`, `ProjectProperties` and `Task` have new public fields,
  listed below. Code that builds one with a struct literal must set them.

### Added

- C and WebAssembly: `zaf_mpp_stream_open`, `zaf_mpp_stream_next` and
  `zaf_mpp_stream_close` give a project in batches of about 1 MiB of JSON, so
  that a large one never exists as a single text. The flag
  `ZAF_MPP_OMIT_EMPTY` leaves out fields that are `null` or `[]`.
- All formats: `Task::remaining_duration` and `physical_percent_complete`;
  `ProjectProperties::baseline_source`, which tells a saved baseline from
  planned dates; and `Project::unread`, counts of what the file has and this
  crate does not read.
- MPP: `Task::deadline`, and `Task::active`, false for an inactive task.
- P6 tasks: `activity_id`, `activity_type`, `percent_complete_type`,
  `secondary_constraint_type` and `secondary_constraint_date`.
- P6 tasks: `planned_duration`, the original duration. Use it to weight
  progress by planned work: `duration` is the duration at completion.
- P6 tasks: `minutes_per_day`, `minutes_per_week` and `minutes_per_month`
  for an activity on a calendar with other hours than the project's.
  Durations and float are in hours as before.
- P6 tasks: `external_early_start` and `external_late_finish`, which stand in
  for links to projects that were not imported.
- P6 properties: `must_finish_by` and `progress_mode` (retained logic,
  progress override or actual dates).
- P6 properties: `lag_calendar`, the calendar relationship lag is measured
  on, and `start_to_start_lag_from`, actual start or early start. Both are
  `null` when the file does not say, and `Unknown` when it has a value this
  crate does not know.
- P6: `Project::other_projects` and `external_links`. Both were dropped.
- P6: `unread` counts expected finish, suspend and resume dates, and for XER
  "calendars that could not be read", in full or in part.

### Changed output

- XER: a project whose critical activities are its longest path now uses
  P6's own flag for it. The setting was compared in the wrong case, and
  such projects were read as critical by float.
- XER: a calendar whose data leaves out the name of its outer record
  (`(0||()(` for `(0||CalendarData()(`) is now read. Its working times and
  exceptions were lost, and it became Monday to Friday, 08:00 to 16:00.
- MPP of Project 2013 and later: calendars were read with the field order of
  Project 2010. Most were lost, and with them their working times and
  exceptions, and resources could have the wrong calendar.
- MPP: repeating calendar exceptions (daily, weekly, monthly, yearly) now
  give every day they fall on. They gave one range from first to last day.
- MPP: durations, slack and lag in days, weeks or months are in the
  project's own day, week and month. They assumed 8 hours, 40 hours and 20
  days.
- MPP: the critical slack limit is in days whatever unit a task's slack is
  in. It was compared with the number alone.
- P6: `percent_complete` follows the activity's percent complete type. It
  was always duration percent complete. Whether an activity is
  critical does not depend on the type.
- P6: a WBS row's `percent_complete` is its duration percent complete as
  Oracle's P6 data dictionary defines it: planned less remaining duration,
  over planned duration, each measured from the first start to the last
  finish of all the work below the row. It was an average of the activities
  by duration. It is a whole number. A row is at 0 when at least as much
  time remains as was planned. Unlike in Oracle's formula it is also at 0
  until an activity has started, and below 100 until every activity has
  finished.
- P6: an activity measured by units that has no actual units is at 0%, even
  when it has finished, as in MPXJ.
- XER: a started activity's `actual_duration` is the working time from its
  actual start to its actual finish, or to the data date while it is in
  progress, less any suspension. `duration` is that plus what remains. They
  came from the planned duration, however long the work had taken.
- PMXML: `actual_duration` is the file's own value when it has one.
- PMXML: `Task::baseline` holds the current baseline project's dates,
  duration, work and cost when the file includes it. An activity that is not
  in the baseline then has none.

### Performance

- XER: fields are borrowed from the file's text until a value is kept, and
  dates, numbers and working time are worked out without intermediate text.
- MPP: fewer searches and copies.
- C and WebAssembly: the JSON is written straight into one buffer.

### Limits

- MPP: the repeating exceptions of a file may give at most 1,000,000 days:
  `corrupt`.
- The limit on MPP custom field text, 16 times the size of the file plus 1
  MiB, now also counts the names of MPP calendar exceptions, and limits the
  names in `other_projects` and `external_links`: `output_too_large`.
- MPP: calendars that share one exception record each get a copy. Each copy
  counts as 256 bytes towards the same limit: `output_too_large`.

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
