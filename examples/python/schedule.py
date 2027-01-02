"""Part of zaf-mpp (LGPL-2.1-or-later). Reads a schedule in batches, in Python
3.8 or later with its standard library only.

    cargo build --release
    python3 examples/python/schedule.py target/release/libzaf_mpp.so schedule.xer

(libzaf_mpp.dylib on macOS, zaf_mpp.dll on Windows.)
"""

import ctypes
import json
import os
import sys
from pathlib import Path

OMIT_EMPTY = 1


def load(library):
    zaf = ctypes.CDLL(os.path.abspath(library))
    zaf.zaf_mpp_abi_version.restype = ctypes.c_uint32
    zaf.zaf_mpp_stream_open.argtypes = [ctypes.c_char_p, ctypes.c_size_t, ctypes.c_uint32]
    zaf.zaf_mpp_stream_open.restype = ctypes.c_void_p
    zaf.zaf_mpp_stream_next.argtypes = [ctypes.c_void_p]
    # Not c_char_p: ctypes would copy the text and lose the pointer to free.
    zaf.zaf_mpp_stream_next.restype = ctypes.c_void_p
    zaf.zaf_mpp_stream_close.argtypes = [ctypes.c_void_p]
    zaf.zaf_mpp_stream_close.restype = None
    zaf.zaf_mpp_free_string.argtypes = [ctypes.c_void_p]
    zaf.zaf_mpp_free_string.restype = None
    if zaf.zaf_mpp_abi_version() != 2:
        raise RuntimeError("the library has another interface version")
    return zaf


def read_in_batches(zaf, file):
    """Gives each batch as a dict. Raises ValueError if the file cannot be read."""
    stream = zaf.zaf_mpp_stream_open(file, len(file), OMIT_EMPTY)
    try:
        while text := zaf.zaf_mpp_stream_next(stream):
            try:
                envelope = json.loads(ctypes.string_at(text))
            finally:
                zaf.zaf_mpp_free_string(text)
            if "error" in envelope:
                raise ValueError("{kind}: {message}".format(**envelope["error"]))
            yield envelope["ok"]
    finally:
        zaf.zaf_mpp_stream_close(stream)


def main():
    if len(sys.argv) != 3:
        sys.exit("usage: schedule.py LIBRARY SCHEDULE")
    sys.stdout.reconfigure(encoding="utf-8")
    zaf = load(sys.argv[1])
    tasks = 0
    try:
        for batch in read_in_batches(zaf, Path(sys.argv[2]).read_bytes()):
            # Only the first batch has the properties.
            if "properties" in batch:
                # With OMIT_EMPTY a field that is null or an empty list is missing.
                print("Project:", batch["properties"].get("title", "(no name)"))
            for task in batch.get("tasks", []):
                if tasks < 5:
                    print(f"{task['id']}: {task.get('name', '(no name)')}")
                tasks += 1
    except ValueError as error:
        sys.exit(str(error))
    print("Tasks:", tasks)


if __name__ == "__main__":
    main()
