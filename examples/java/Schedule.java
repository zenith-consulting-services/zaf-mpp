// Part of zaf-mpp (LGPL-2.1-or-later). Reads a schedule in batches, in Java 22
// or later, with the Foreign Function and Memory API (no JNI).
//
//   cargo build --release
//   java --enable-native-access=ALL-UNNAMED examples/java/Schedule.java \
//       target/release/libzaf_mpp.so schedule.xer
//
// (libzaf_mpp.dylib on macOS, zaf_mpp.dll on Windows.)

import static java.lang.foreign.ValueLayout.ADDRESS;
import static java.lang.foreign.ValueLayout.JAVA_BYTE;
import static java.lang.foreign.ValueLayout.JAVA_INT;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

import java.io.IOException;
import java.io.PrintStream;
import java.lang.foreign.Arena;
import java.lang.foreign.FunctionDescriptor;
import java.lang.foreign.Linker;
import java.lang.foreign.MemorySegment;
import java.lang.foreign.SymbolLookup;
import java.lang.invoke.MethodHandle;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;

public class Schedule {
    /** The functions of the library that this program uses. */
    static final class ZafMpp {
        final MethodHandle abiVersion, open, next, close, freeString;

        ZafMpp(Path library, Arena arena) {
            SymbolLookup symbols = SymbolLookup.libraryLookup(library, arena);
            abiVersion = function(symbols, "zaf_mpp_abi_version", FunctionDescriptor.of(JAVA_INT));
            // size_t is a long on a 64-bit system.
            open = function(symbols, "zaf_mpp_stream_open",
                    FunctionDescriptor.of(ADDRESS, ADDRESS, JAVA_LONG, JAVA_INT));
            next = function(symbols, "zaf_mpp_stream_next", FunctionDescriptor.of(ADDRESS, ADDRESS));
            close = function(symbols, "zaf_mpp_stream_close", FunctionDescriptor.ofVoid(ADDRESS));
            freeString = function(symbols, "zaf_mpp_free_string", FunctionDescriptor.ofVoid(ADDRESS));
        }

        private static MethodHandle function(SymbolLookup symbols, String name, FunctionDescriptor type) {
            return Linker.nativeLinker().downcallHandle(symbols.find(name).orElseThrow(), type);
        }
    }

    /** A schedule that is read in batches. Use it in try-with-resources. */
    static final class Batches implements AutoCloseable {
        private final ZafMpp zaf;
        private MemorySegment stream;

        Batches(ZafMpp zaf, byte[] file, int flags) throws Throwable {
            this.zaf = zaf;
            // The library only needs the file during this call.
            try (Arena arena = Arena.ofConfined()) {
                MemorySegment bytes = arena.allocateFrom(JAVA_BYTE, file);
                stream = (MemorySegment) zaf.open.invokeExact(bytes, (long) file.length, flags);
            }
        }

        /** The next batch, null after the last. */
        String next() throws Throwable {
            MemorySegment text = (MemorySegment) zaf.next.invokeExact(stream);
            if (text.equals(MemorySegment.NULL)) return null;
            try {
                // A pointer from C has no size; the text ends with a NUL.
                String json = text.reinterpret(Long.MAX_VALUE).getString(0);
                if (json.startsWith("{\"error\":")) throw new IOException(json);
                return json;
            } finally {
                zaf.freeString.invokeExact(text);
            }
        }

        @Override
        public void close() {
            try {
                zaf.close.invokeExact(stream); // NULL is allowed
            } catch (Throwable e) {
                throw new AssertionError(e);
            }
            stream = MemorySegment.NULL;
        }
    }

    // A real program would read each batch with a JSON library, such as
    // Jackson or Gson. To need none, this example only looks for keys. That is
    // safe for these few: a quote inside a JSON string is always written as
    // \", so "title": with its quotes can only be a key. And of all that a task
    // holds, only the task itself has an "id", which comes just before its
    // "name".

    /** Where the value of the next `key` starts, or -1. */
    static int valueOf(String json, String key, int from) {
        int at = from < 0 ? -1 : json.indexOf(key, from);
        return at < 0 ? -1 : at + key.length();
    }

    static long numberAt(String json, int at) {
        int end = at;
        while (Character.isDigit(json.charAt(end)) || json.charAt(end) == '-') end++;
        return Long.parseLong(json.substring(at, end));
    }

    /**
     * The JSON string at `at`, or "(no name)" for null. Of the escapes it
     * knows \" and \\, and leaves others as they are.
     */
    static String stringAt(String json, int at) {
        if (at < 0 || json.charAt(at) != '"') return "(no name)";
        StringBuilder value = new StringBuilder();
        for (int i = at + 1; json.charAt(i) != '"'; i++) {
            char next = json.charAt(i + 1);
            if (json.charAt(i) == '\\' && (next == '"' || next == '\\')) i++;
            value.append(json.charAt(i));
        }
        return value.toString();
    }

    public static void main(String[] args) throws Throwable {
        if (args.length != 2) {
            System.err.println("usage: Schedule LIBRARY SCHEDULE");
            System.exit(2);
        }
        PrintStream out = new PrintStream(System.out, true, StandardCharsets.UTF_8);
        try (Arena arena = Arena.ofConfined()) {
            ZafMpp zaf = new ZafMpp(Path.of(args[0]).toAbsolutePath(), arena);
            if ((int) zaf.abiVersion.invokeExact() != 2) {
                throw new IOException("the library has another interface version");
            }
            long tasks = 0;
            int printed = 0;
            boolean first = true;
            // Flags 0: every field is there, so each task has its "name".
            try (Batches batches = new Batches(zaf, Files.readAllBytes(Path.of(args[1])), 0)) {
                for (String json; (json = batches.next()) != null; ) {
                    if (first) {
                        // Only the first batch has the counts and the properties.
                        int counts = valueOf(json, "\"counts\":", 0);
                        tasks = numberAt(json, valueOf(json, "\"tasks\":", counts));
                        out.println("Project: " + stringAt(json, valueOf(json, "\"title\":", 0)));
                        first = false;
                    }
                    int at = valueOf(json, "\"tasks\":[", 0);
                    while (printed < 5 && printed < tasks
                            && (at = valueOf(json, "\"id\":", at)) >= 0) {
                        String name = stringAt(json, valueOf(json, "\"name\":", at));
                        out.println(numberAt(json, at) + ": " + name);
                        printed++;
                    }
                }
            } catch (IOException e) {
                System.err.println(e.getMessage());
                System.exit(1);
            }
            out.println("Tasks: " + tasks);
        }
    }
}
