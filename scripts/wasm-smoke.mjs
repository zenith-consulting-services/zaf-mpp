// Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
// version 2.1 or later.
//
// Smoke test for zaf_mpp.wasm, calling it the way a browser host does:
// check the export list and the version calls, copy each test fixture into
// a zaf_mpp_alloc buffer, parse it with zaf_mpp_parse_project, read the
// NUL-terminated JSON result, and free both through the module.
//
// Usage: node scripts/wasm-smoke.mjs [path/to/zaf_mpp.wasm] [digests-dir]
// With a folder that the native library wrote, it also checks that every
// corpus file gives the same bytes here, in one text and in batches:
//   ZAF_MPP_STREAM_DIGESTS=DIR cargo test --test stream write_digests
// Needs: scripts/build-wasm.sh and scripts/fetch-test-data.sh run first.

import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";
import assert from "node:assert/strict";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const wasmPath = process.argv[2] ?? path.join(root, "target/wasm/zaf_mpp.wasm");
const fixtureDir = path.join(root, "tests/data/mpxj/junit/data");
const cargoToml = await readFile(path.join(root, "Cargo.toml"), "utf8");
const crateVersion = cargoToml.match(/^version = "([^"]+)"/m)[1];
const depthSource = await readFile(path.join(root, "src/reader/depth.rs"), "utf8");
const maxNestingDepth = Number(depthSource.match(/MAX_NESTING_DEPTH: usize = (\d+);/)[1]);

const EXPECTED_EXPORTS = [
  "memory",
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
];

const module = await WebAssembly.compile(await readFile(wasmPath));

const exportNames = WebAssembly.Module.exports(module).map((e) => e.name).sort();
assert.deepEqual(exportNames, EXPECTED_EXPORTS, "export list");
assert.deepEqual(WebAssembly.Module.imports(module), [], "the module imports nothing");
assert.equal(
  WebAssembly.Module.customSections(module, "__wasm_bindgen_unstable").length,
  0,
  "no wasm-bindgen section left",
);

const { exports: zaf } = await WebAssembly.instantiate(module, {});

function readCString(ptr) {
  // Re-read memory.buffer on every call: it is replaced when memory grows.
  const bytes = new Uint8Array(zaf.memory.buffer);
  let end = ptr;
  while (bytes[end] !== 0) end++;
  return new TextDecoder("utf-8", { fatal: true }).decode(bytes.subarray(ptr, end));
}

/// Gives `input` to `call` in the module's memory.
function withInput(input, call) {
  const ptr = zaf.zaf_mpp_alloc(input.length) >>> 0; // i32 at the boundary
  assert.notEqual(ptr, 0, "zaf_mpp_alloc returned null");
  new Uint8Array(zaf.memory.buffer, ptr, input.length).set(input);
  const result = call(ptr, input.length) >>> 0;
  zaf.zaf_mpp_dealloc(ptr, input.length);
  assert.notEqual(result, 0, "null returned");
  return result;
}

function takeText(ptr) {
  const json = readCString(ptr);
  zaf.zaf_mpp_free_string(ptr);
  return json;
}

const parseText = (input) => takeText(withInput(input, zaf.zaf_mpp_parse_project));
const parseProject = (input) => JSON.parse(parseText(input));

function streamTexts(input, flags) {
  const stream = withInput(input, (ptr, len) => zaf.zaf_mpp_stream_open(ptr, len, flags));
  const texts = [];
  for (let ptr; (ptr = zaf.zaf_mpp_stream_next(stream) >>> 0) !== 0; ) texts.push(takeText(ptr));
  assert.equal(zaf.zaf_mpp_stream_next(stream), 0, "null after the end");
  zaf.zaf_mpp_stream_close(stream);
  return texts;
}

/// The project that the batches are together.
function joinTexts(texts) {
  const project = {};
  for (const text of texts) {
    for (const [name, value] of Object.entries(JSON.parse(text).ok)) {
      if (name in project) project[name] = project[name].concat(value);
      else project[name] = value;
    }
  }
  assert.equal(project.format, 1);
  for (const [name, count] of Object.entries(project.counts)) {
    assert.equal(project[name]?.length ?? 0, count, `count of ${name}`);
  }
  delete project.format;
  delete project.counts;
  return project;
}

/// What ZAF_MPP_OMIT_EMPTY makes of a value.
function omitEmpty(value) {
  if (Array.isArray(value)) return value.map(omitEmpty);
  if (value === null || typeof value !== "object") return value;
  const kept = Object.entries(value).filter(([, v]) => v !== null && !(Array.isArray(v) && !v.length));
  return Object.fromEntries(kept.map(([name, v]) => [name, omitEmpty(v)]));
}

const abiVersion = zaf.zaf_mpp_abi_version();
assert.equal(abiVersion, 2, "ABI version");
assert.equal(readCString(zaf.zaf_mpp_version() >>> 0), crateVersion, "crate version");
assert.equal(zaf.zaf_mpp_alloc(0), 0, "alloc(0) is null");
assert.equal(zaf.zaf_mpp_alloc(0xffffffff), 0, "impossible alloc is null");

const garbage = parseProject(new Uint8Array(64));
assert.equal(garbage.error?.kind, "unsupported_version", "error envelope on garbage bytes");

// A stream gives errors as its only text, and allows null and early close.
for (const [input, flags, kind] of [
  [new Uint8Array(64), 0, "unsupported_version"],
  [new Uint8Array(64), 2, "invalid_argument"],
]) {
  const texts = streamTexts(input, flags);
  assert.equal(texts.length, 1);
  assert.equal(JSON.parse(texts[0]).error?.kind, kind);
}
assert.equal(zaf.zaf_mpp_stream_next(0), 0);
zaf.zaf_mpp_stream_close(0);
zaf.zaf_mpp_stream_close(
  withInput(new Uint8Array(64), (ptr, len) => zaf.zaf_mpp_stream_open(ptr, len, 0)),
);

// Input nested past the limit is refused with a typed error, not a trap,
// and the same instance keeps working (the fixtures below reuse it).
const encoder = new TextEncoder();
const over = maxNestingDepth + 1;
const deepXml = `<APIBusinessObjects>${"<a>".repeat(over - 1)}${"</a>".repeat(over - 1)}</APIBusinessObjects>`;
assert.equal(parseProject(encoder.encode(deepXml)).error?.kind, "nesting_too_deep", "deep PMXML");
const deepCalendar = `${"(0||a()(".repeat(over)}${"))".repeat(over)}`;
const deepXer = `ERMHDR\t19\r\n%T\tCALENDAR\r\n%F\tclndr_id\tclndr_data\r\n%R\t1\t${deepCalendar}\r\n%E\r\n`;
assert.equal(parseProject(encoder.encode(deepXer)).error?.kind, "nesting_too_deep", "deep XER calendar");

// So are more XML namespace declarations in scope than the reader accepts.
const names = Array.from({ length: 2000 }, (_, i) => ` xmlns:p${i}="u${i}"`).join("");
const manyNames = `<APIBusinessObjects${names}>${'<a xmlns:q="u"/>'.repeat(2000)}</APIBusinessObjects>`;
assert.equal(parseProject(encoder.encode(manyNames)).error?.kind, "corrupt", "namespaces in PMXML");

const nullWithLength = zaf.zaf_mpp_parse_project(0, 16) >>> 0;
assert.equal(JSON.parse(readCString(nullWithLength)).error?.kind, "invalid_argument");
zaf.zaf_mpp_free_string(nullWithLength);

const fixtures = [
  ["mpp14task.mpp", (p) => p.tasks.some((t) => t.name === "Task #1")],
  ["PredecessorCalendar.xer", (p) => JSON.stringify(p).includes("TEST PROJECT")],
  [
    "generated/task-baselines/sf259.mpp",
    (p) =>
      p.tasks.some((t) =>
        t.custom_fields.some(
          (f) => f.field === "Text3" && f.alias === "Classe" && f.value.value === "Parada",
        ),
      ),
  ],
  [
    "generated/task-outlinecodes/task-outlinecodes-project2013-mpp14.mpp",
    (p) =>
      p.tasks.some((t) =>
        t.custom_fields.some(
          (f) => f.value.type === "outline_code" && f.value.value === "OC1A.OC1B",
        ),
      ),
  ],
];
for (const [name, check] of fixtures) {
  let bytes;
  try {
    bytes = await readFile(path.join(fixtureDir, name));
  } catch {
    console.error(`missing fixture ${name}: run scripts/fetch-test-data.sh first`);
    process.exit(1);
  }
  // Twice, so the second parse runs on memory the first one freed.
  for (let i = 0; i < 2; i++) {
    const envelope = parseProject(bytes);
    assert.ok(envelope.ok, `${name}: ${JSON.stringify(envelope.error)}`);
    assert.ok(check(envelope.ok), `${name}: expected content`);
    assert.deepEqual(joinTexts(streamTexts(bytes, 0)), envelope.ok, `${name}: batches`);
    assert.deepEqual(
      joinTexts(streamTexts(bytes, 1)),
      omitEmpty(envelope.ok),
      `${name}: batches without empty fields`,
    );
  }
}

/// As `digests` in tests/stream.rs: the number of texts, their length and the
/// FNV-1a 64 hash of all of them, each with its NUL.
function digest(texts) {
  let [high, low, length] = [0xcbf29ce4, 0x84222325, 0];
  for (const text of texts) {
    const bytes = encoder.encode(`${text}\0`);
    length += bytes.length;
    for (const byte of bytes) {
      low = (low ^ byte) >>> 0;
      const product = low * 0x1b3; // the prime is 2 ** 40 + 0x1b3
      high = (high * 0x1b3 + Math.floor(product / 2 ** 32) + low * 256) % 2 ** 32;
      low = product % 2 ** 32;
    }
  }
  const hex = (n) => n.toString(16).padStart(8, "0");
  return `${texts.length}\t${length}\t${hex(high)}${hex(low)}`;
}

const digestDir = process.argv[3];
if (digestDir) {
  const lines = (await readFile(path.join(digestDir, "digests.tsv"), "utf8")).trimEnd().split("\n");
  for (const line of lines) {
    const [name, call, ...native] = line.split("\t");
    const file =
      name === "generated" ? path.join(digestDir, "generated.xer") : path.join(fixtureDir, name);
    const bytes = await readFile(file);
    const texts =
      call === "full" ? [parseText(bytes)] : streamTexts(bytes, Number(call.split(" ")[1]));
    assert.equal(digest(texts), native.join("\t"), `${name}, ${call}: other bytes than native`);
  }
  console.log(`same bytes as the native library: ${lines.length} outputs`);
}

console.log(
  `zaf_mpp.wasm ok: version ${crateVersion}, ABI ${abiVersion}, exports ${EXPECTED_EXPORTS.join(", ")}`,
);
