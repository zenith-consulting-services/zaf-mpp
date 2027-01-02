# zaf-mpp

A pure-Rust, read-only parser for project schedule files: Microsoft
Project MPP14 (Project 2010 through 365) and Primavera P6 exports in both
XER and PMXML form. It is a deliberate port of the read path of
[MPXJ](https://github.com/joniles/mpxj), Jon Iles's Java library for
reading and writing project file formats.

## Scope

Formats:

- **MPP14** — Project 2010, 2013, 2016, 2019, and 365 all save to this
  format. Opening an MPP8, MPP9, or MPP12 file (Project 98 through 2007)
  returns `MppError::UnsupportedVersion` naming the format detected.
- **Primavera P6 XER** — the tab-delimited export produced by every P6
  version.
- **Primavera P6 PMXML** — the `APIBusinessObjects` XML export.

Every format parses into the same `Project` model, so consumers are
format-agnostic. A P6 export containing several projects yields the first
exported one that has activities, or the first exported one when none has.
MPXJ's `read` returns the first exported project even when it has no
activities. The other projects are listed in `other_projects`, and links
between them and the one read in `external_links`.

In scope: project properties, task hierarchy and scheduling fields
(dates, duration, work, percent complete, milestones, constraints, manual
vs auto scheduling, critical path and slack), task dependencies with lag,
resources, resource assignments, baselines 0 through 10, calendar working
time including exceptions, deadlines and inactive tasks (MPP14), and MPP14
task custom fields. For P6 also Activity ID and type, secondary constraint,
"must finish by", how out-of-sequence progress is scheduled, how lag is
measured, and external dates.

`properties.baseline_source` says what baseline 0 is: `Baseline`, saved in
a Microsoft Project file; `BaselineProject`, the project's current baseline
from a PMXML export that includes it; or `PlannedDates`, the activities' own
planned ("target") values, when a P6 file has no baseline. An XER file never
has one. Planned dates are not an agreed baseline.

A P6 activity's `percent_complete` is the one its percent complete type
chooses: duration, physical or units. By units, an activity with no actual
units is at 0%, even when it has finished. Use `actual_finish` to tell
whether an activity has finished.

A P6 WBS row's `percent_complete` is the duration percent complete of
Oracle's P6 data dictionary: planned less remaining duration, over planned
duration, each measured from the first start to the last finish of all the
work below the row. It is not an average of the activities. A row is at 0
when at least as much time remains as was planned. It differs from Oracle's
formula in two ways: it is also at 0 until an activity has started, and it
is below 100 until every activity has finished. To average progress by
planned work, weight activities by `planned_duration`.

Hours become days with `properties.minutes_per_day`, except that a P6
activity on a calendar with other hours has its own `minutes_per_day`,
`minutes_per_week` and `minutes_per_month`. P6 has a setting that makes
every calendar use the same hours. A PMXML file says so, and the three are
then empty; an XER file does not say.

Two P6 schedule options say how lag is measured. `properties.lag_calendar`
is the calendar it runs on: `Predecessor`, `Successor`, `ProjectDefault` or
`TwentyFourHour`. `properties.start_to_start_lag_from` is what the lag of a
start-to-start link counts from when the predecessor started out of sequence:
`ActualStart` or `EarlyStart`. Either is `null` when the file does not say,
and `Unknown` when it has a value this crate does not know. Oracle's help
gives the successor's calendar as the one P6 uses when none was chosen.

A P6 activity's `external_early_start` and `external_late_finish` are what is
left of its links to a project that was not imported with it.

What a file has and this crate does not read is counted in `unread`, where
it can be, for example `{"what": "user field values", "count": 12}`. P6
expected finish, suspend and resume dates are also only counted.
Show a warning for "calendars that could not be read" (XER): those calendars
lack working times or exceptions, so durations worked out from them can be
wrong.

P6 usually leaves float out of a PMXML file. It is then calculated from
the remaining early and late dates in the file, as MPXJ does. Nothing is
rescheduled: an activity without those dates has no float.

Task custom fields (`Task::custom_fields`) are Text1-30, Start1-10,
Finish1-10, Number1-20, Date1-10, Duration1-10, Cost1-10, Flag1-20 and
Outline Code1-10, each with the alias the user gave the field. Only
fields with a value are listed (a flag only when set). A value picked
from a lookup table is resolved to the value itself, and an outline code
to its full path, levels joined with "." (`"OC1A.OC1B"`). In JSON each is
`{"field": "Text1", "alias": "Trade", "value": {"type": "text", "value":
"Concrete"}}`, with value types `text`, `number`, `date`, `duration`,
`cost`, `flag` and `outline_code`.

Out of scope: all write support, enterprise custom fields, resource and
assignment custom fields, views and other presentation data, VBA, and P6
concepts with no MPP counterpart in the model (activity codes, UDFs,
expense items, activity steps, roles, shifts, notebook topics).

## Usage

```rust
// Auto-detects MPP, XER, or PMXML from the file content:
let project = zaf_mpp::read_project("plan.mpp")?;

for task in &project.tasks {
    println!("{}: {:?}", task.id, task.name);
}
```

Per-format entry points (`read_mpp`, `read_xer`, `read_pmxml`) and
`*_bytes` variants for in-memory buffers are also available. All return
`Result<Project, MppError>`.

## Using zaf-mpp as a replaceable library

zaf-mpp has a C interface so an application can load it as a separate
library file that its user can swap for a modified build: the `cdylib`
target on desktop (`libzaf_mpp.dylib`, `libzaf_mpp.so`, `zaf_mpp.dll`)
and `zaf_mpp.wasm` in a browser. The declarations, and who owns every
pointer, are in [`include/zaf_mpp.h`](include/zaf_mpp.h); the rustdoc on
`src/ffi.rs` describes the same contract.

| Export | Purpose |
|---|---|
| `zaf_mpp_abi_version()` | Interface version, currently 2. Check it first and refuse a library with a version you were not built for. |
| `zaf_mpp_version()` | Crate version string, static, never freed. |
| `zaf_mpp_parse_project(bytes, len)` | Parse MPP14, XER or PMXML bytes, format detected from content. |
| `zaf_mpp_parse(bytes, len)` | MPP14 only, kept for existing callers. |
| `zaf_mpp_stream_open(bytes, len, flags)` | Parse as `zaf_mpp_parse_project` does, to read the result in batches. |
| `zaf_mpp_stream_next(stream)` | The next batch as JSON, null after the last one. |
| `zaf_mpp_stream_close(stream)` | Free a stream, at any point. |
| `zaf_mpp_free_string(s)` | Free a JSON text from any of these functions. |
| `zaf_mpp_alloc(len)` / `zaf_mpp_dealloc(ptr, len)` | A buffer inside the library, for hosts that must copy input into its memory (WebAssembly). |

Each parse returns a NUL-terminated JSON string, `{"ok": <project>}` (the
full `Project` model) or `{"error": {"kind": "...", "message": "..."}}`,
where `kind` is one of `not_a_compound_file`, `unsupported_version`,
`password_protected`, `corrupt`, `io`, `nesting_too_deep`,
`output_too_large`, `invalid_argument` or `panic`. That envelope, the error kinds and the
export signatures are the stable contract that the ABI version covers;
new fields and new error kinds can appear without a version change, so
ignore fields you do not know and treat a kind you do not know as a
failed parse. Any number in the project may be `null` (a NaN or infinite
value, which XER and PMXML text can carry), so decode numbers as "number
or null".

### One call or batches

`zaf_mpp_parse_project` returns the whole project as one JSON text. Start
with that: it is the simplest, and fine for most schedules. The JSON of a
very large schedule is larger than the parsed project, though, and both are
in memory at once. If you expect tens of thousands of tasks, or memory is
short, as in a browser (where a text can also be too long for a JavaScript
string), read the project in batches of about 1 MiB:

```c
zaf_mpp_stream *stream = zaf_mpp_stream_open(bytes, len, 0);
char *text;
while ((text = zaf_mpp_stream_next(stream)) != NULL) {
    /* {"ok": {"tasks": [...], ...}} or {"error": {...}} */
    zaf_mpp_free_string(text);
}
zaf_mpp_stream_close(stream);
```

(Rust callers need neither: `read_project_bytes` gives the project itself.)

- **Order.** The first batch has `format`, `counts` (the length of every list,
  for a progress bar) and `properties`. Then come the items of `calendars`,
  `resources`, `other_projects`, `external_links`, `unread`, `tasks` and
  `assignments`, in this order. A list can be divided over batches, and a
  batch can hold parts of several lists: append each to what you have. All
  batches together are what the single call returns.
- **Lists in a batch.** A list that has items is only in the batches that carry
  some of them, so the first batch may have no `tasks`. With flags 0 the first
  batch also has every empty list, as `[]`, so `"assignments": []` can come
  before any tasks.
- **`format`** is 1. Refuse a value you do not know. It changes only together
  with the interface version.
- **Size.** A batch ends after the item that takes it past 1 MiB, or after
  5,000 items. An item is never divided.
- **Ownership.** The file's bytes are only needed during `open`. Free every
  text with `zaf_mpp_free_string`, and close every stream once, before the end
  if you like. Texts outlive their stream; the stream must not be used once it
  is closed.
- **Errors.** `open` always returns a stream. An error is the next text, an
  `{"error": ...}` as above, and then the stream ends. If batches came before
  it, discard them.
- **Threads.** Different streams can be used at the same time. One stream can
  be used by one thread at a time, not always the same one.

Small complete programs, which all print the project's name, its first tasks
and how many there are:

| Language | Example | Uses |
|---|---|---|
| Rust | [`examples/rust`](examples/rust/main.rs) | The crate itself: no JSON and no batches |
| C | [`examples/c`](examples/c/schedule.c) | C99 |
| C++ | [`examples/cpp`](examples/cpp/schedule.cpp) | C++17, with a class that frees everything |
| C# | [`examples/csharp`](examples/csharp/Program.cs) | .NET 8, `SafeHandle`, System.Text.Json |
| Java | [`examples/java`](examples/java/Schedule.java) | Java 22, Foreign Function and Memory API |
| TypeScript | [`examples/typescript`](examples/typescript/zaf-mpp.ts) | `zaf_mpp.wasm`, in a browser or Node 22.18 |
| Python | [`examples/python`](examples/python/schedule.py) | Python 3.8, `ctypes` |

**Flags.** With 0 the batches together have every field that the single call
gives, and every item has all of its fields. With `ZAF_MPP_OMIT_EMPTY` (1) a
field of an object is left out if its value is `null` or `[]`, which makes the
JSON much shorter. Any other flag is an error. The rule is exact: a field that
is missing from an item, or a list that is in no batch, means `null` or `[]`,
and nothing else is left out. `false`, `0`, `""` and `{}` stay, and so does
every item of a list, so positions do not change: the ten `baselines` of a
task are still ten.

```json
{"id": 1, "name": null, "active": false, "predecessors": [], "baselines": [{"cost": null}, {"cost": 5.0}]}
{"id": 1, "active": false, "baselines": [{}, {"cost": 5.0}]}
```

What a program sees for a field that is missing:

| | A value | A list |
|---|---|---|
| C# | System.Text.Json leaves the property at its default. Make it nullable and not `required`. | Give the property an empty list as its initial value. |
| JavaScript | `undefined`, not `null`: compare with `== null`. | `task.predecessors ?? []` |
| Python | `task["name"]` raises `KeyError`: use `task.get("name")`. | `task.get("predecessors", [])` |

**The same bytes every time.** For the same file, call and flags, one version
of this library gives the same bytes and the same batch boundaries, in every
run and process and on every platform, WebAssembly included. So its output can
be compared or cached by hash. Put the version (`zaf_mpp_version()`) in the
key: another version may give other bytes. A panic or running out of memory is
not covered.

### Native and WebAssembly

**Native.** `cargo build --release` produces the `cdylib`. Load it (for
example with `dlopen` or `libloading`), check `zaf_mpp_abi_version()`,
call `zaf_mpp_parse_project` with a pointer to the file bytes, decode the
JSON, then `zaf_mpp_free_string` it. A panic inside zaf-mpp is caught and
returned as an error of kind `panic`. Input nested deeper than
`MAX_NESTING_DEPTH` (128) levels, or a WBS hierarchy (as the reader
numbers it) deeper than `MAX_OUTLINE_DEPTH` (1024) levels, is refused
with an error of kind `nesting_too_deep`, and nothing else in the
reader recurses on the structure of the input, so the stack a parse
needs does not grow with the input. That holds for release builds; an
unoptimised (debug) build needs considerably more stack per level. The
WBS codes built for one file total at most `MAX_WBS_TEXT_BYTES` (64
MiB), past which the error kind is `output_too_large`, and a P6 WBS
separator is used in full (`.` if the project's setting is empty) and
counts towards that total. Other text that is stored once and repeated in
the output (MPP custom fields and calendar exception names, and the names
in `other_projects` and `external_links`) totals at most 16 times the
file's size plus 1 MiB, past which the error kind is `output_too_large`
too. MPP calendars can share their exceptions, and each copy of one counts
as 256 bytes towards that total. Repeating calendar exceptions in an MPP
file give at most 1,000,000 days, past which it is `corrupt`. PMXML with more than 128 XML namespace
declarations in scope at one element, or more than 1024 attributes on
one, is refused with an error of kind `corrupt`. P6 dates outside the
years 1000 to 9999 are read as missing.
Running out of memory is not a panic and ends the process, and a very
large or hostile input can still need a lot of memory. For that reason,
a host that handles untrusted files should parse them in a separate
process, so running out of memory ends only that process (which can
also enforce a time limit).

Only the C interface (`src/ffi.rs`) uses `unsafe`; the compiler refuses it
in the rest of the library.

**WebAssembly.** `scripts/build-wasm.sh` builds `target/wasm/zaf_mpp.wasm`
(no wasm-bindgen; it imports nothing, so instantiate it with an empty
import object). To parse: `zaf_mpp_alloc(n)`, copy the file bytes into
`memory` at that offset, `zaf_mpp_parse_project(ptr, n)`,
`zaf_mpp_dealloc(ptr, n)`, read the NUL-terminated UTF-8 result from
`memory`, then `zaf_mpp_free_string(result)`. Read every returned
pointer as `ptr >>> 0`: wasm32 returns an i32, which JavaScript sees as
negative above 2 GiB. Re-read `memory.buffer` after
each call, because it is replaced when memory grows. A panic cannot be
caught on this target: the call traps, as it does on running out of
memory. Too-deep nesting is not a trap: it returns the
`nesting_too_deep` error like the native library. Treat any exception
from a call as a failed parse, and instantiate the module again before
the next call.
`node scripts/wasm-smoke.mjs` is a working example of both ways to read.

## Install

Add it as a git dependency:

```toml
[dependencies]
zaf-mpp = { git = "https://github.com/zenith-consulting-services/zaf-mpp" }
```

See [`CHANGELOG.md`](CHANGELOG.md) for what changed in each release.

## Testing and benchmarks

```sh
scripts/fetch-test-data.sh   # MPXJ test corpus into tests/data/mpxj (gitignored)
cargo test                   # corpus tests skip cleanly without it
cargo bench --bench read     # warm parse time per input file (divan)
scripts/build-wasm.sh && node scripts/wasm-smoke.mjs   # zaf_mpp.wasm build and smoke test
```

Before a release that changes the C interface, run
`scripts/check-examples.sh`: it builds and runs every example whose tools are
installed, and compares what they print.

`tests/corpus_snapshot.rs` serialises the full parsed output for every
corpus file and compares it with `tests/snapshots/corpus_digests.txt`, so
a change that alters parsed output for any file fails. Set
`ZAF_MPP_SNAPSHOT_UPDATE=1` to regenerate it after an intentional change.

`tests/stream.rs` checks that the batches are together the full output, and
that other runs and processes give the same bytes. To compare WebAssembly
with the native library too:

```sh
mkdir -p target/digests
ZAF_MPP_STREAM_DIGESTS="$PWD/target/digests" cargo test --test stream write_digests
node scripts/wasm-smoke.mjs target/wasm/zaf_mpp.wasm target/digests
```

## Licence

zaf-mpp is a derivative work of MPXJ. All knowledge of the MPP14 binary
format and of the Primavera XER/PMXML formats encoded in this crate,
including block layouts, field maps, table mappings, and format-specific
quirks, comes from the MPXJ source. Credit for that work
belongs to Jon Iles and the MPXJ contributors.

This crate is licensed under the GNU Lesser General Public License,
version 2.1 or later (see `LICENSE`), the same terms as MPXJ itself.

Under LGPL version 3 section 4, an application that loads zaf-mpp as a
separate library can keep its own licence, as long as that licence does
not stop the user modifying zaf-mpp or reverse engineering the
application to debug those modifications. It must also say that it uses
zaf-mpp, include the GPL and LGPL texts, and let the user run it with a
modified zaf-mpp.

## Credits

Format knowledge, field offsets, and block layouts in this crate are
ported from [MPXJ](https://github.com/joniles/mpxj) by Jon Iles and the
MPXJ contributors, originally published by Packwood Software.
