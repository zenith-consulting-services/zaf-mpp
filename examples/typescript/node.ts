// Part of zaf-mpp (LGPL-2.1-or-later). Runs zaf-mpp.ts in Node 22.18 or later,
// which runs TypeScript as it is.
//
//   scripts/build-wasm.sh
//   node examples/typescript/node.ts target/wasm/zaf_mpp.wasm schedule.xer

import { readFile } from "node:fs/promises";
import { readInBatches, type ZafMpp } from "./zaf-mpp.ts";

const [wasm, schedule] = process.argv.slice(2);
if (!wasm || !schedule) {
  console.error("usage: node node.ts WASM SCHEDULE");
  process.exit(2);
}
const { instance } = await WebAssembly.instantiate(await readFile(wasm), {});
const zaf = instance.exports as unknown as ZafMpp;

let tasks = 0;
try {
  for (const batch of readInBatches(zaf, await readFile(schedule))) {
    // Only the first batch has the properties.
    if (batch.properties) console.log(`Project: ${batch.properties.title ?? "(no name)"}`);
    for (const task of batch.tasks ?? []) {
      if (tasks++ < 5) console.log(`${task.id}: ${task.name ?? "(no name)"}`);
    }
  }
  console.log(`Tasks: ${tasks}`);
} catch (error) {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 1;
}
