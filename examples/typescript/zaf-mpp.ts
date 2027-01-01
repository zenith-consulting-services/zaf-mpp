// Part of zaf-mpp (LGPL-2.1-or-later). Reads a schedule in batches with
// zaf_mpp.wasm. Nothing here is specific to Node, so it also runs in a browser
// (in a Web Worker, so that the page stays responsive):
//
//   const { instance } = await WebAssembly.instantiateStreaming(fetch("zaf_mpp.wasm"));
//   const file = new Uint8Array(await input.files[0].arrayBuffer());
//   for (const batch of readInBatches(instance.exports as unknown as ZafMpp, file)) { ... }

/** The exports of zaf_mpp.wasm used here. Pointers and lengths are i32. */
export interface ZafMpp {
  memory: WebAssembly.Memory;
  zaf_mpp_abi_version(): number;
  zaf_mpp_alloc(len: number): number;
  zaf_mpp_dealloc(ptr: number, len: number): void;
  zaf_mpp_stream_open(bytes: number, len: number, flags: number): number;
  zaf_mpp_stream_next(stream: number): number;
  zaf_mpp_stream_close(stream: number): void;
  zaf_mpp_free_string(text: number): void;
}

/**
 * The fields this example uses; src/model.rs has all. With OMIT_EMPTY a field
 * that is null or an empty list is missing, so those are optional here.
 */
export interface Batch {
  counts?: Record<string, number>; // in the first batch only
  properties?: { title?: string }; // in the first batch only
  tasks?: { id: number; name?: string }[];
}

type Text = { ok: Batch; error?: undefined } | { error: { kind: string; message: string } };

const OMIT_EMPTY = 1;

/**
 * Gives each batch of a schedule. Throws if the file cannot be read. If the
 * module itself throws (a WebAssembly.RuntimeError), make a new instance
 * before the next file.
 */
export function* readInBatches(zaf: ZafMpp, file: Uint8Array): Generator<Batch> {
  if (zaf.zaf_mpp_abi_version() !== 2) throw new Error("the library has another interface version");
  // `>>> 0`: a pointer above 2 GiB is negative as an i32.
  const input = zaf.zaf_mpp_alloc(file.length) >>> 0;
  if (input === 0 && file.length > 0) throw new Error("not enough memory for the file");
  new Uint8Array(zaf.memory.buffer, input, file.length).set(file);
  const stream = zaf.zaf_mpp_stream_open(input, file.length, OMIT_EMPTY) >>> 0;
  zaf.zaf_mpp_dealloc(input, file.length);

  let trapped = false;
  try {
    for (;;) {
      const text = zaf.zaf_mpp_stream_next(stream) >>> 0;
      if (text === 0) return;
      // memory.buffer is replaced when the memory grows: read it each time.
      const memory = new Uint8Array(zaf.memory.buffer);
      const json = new TextDecoder().decode(memory.subarray(text, memory.indexOf(0, text)));
      zaf.zaf_mpp_free_string(text);
      const envelope = JSON.parse(json) as Text;
      if (envelope.error) throw new Error(`${envelope.error.kind}: ${envelope.error.message}`);
      yield envelope.ok;
    }
  } catch (error) {
    trapped = error instanceof WebAssembly.RuntimeError;
    throw error;
  } finally {
    // Also when the caller leaves its loop early. Not after a trap: the module
    // is of no more use then, and a second error would hide the first.
    if (!trapped) zaf.zaf_mpp_stream_close(stream);
  }
}
