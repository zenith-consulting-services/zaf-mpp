/* Part of zaf-mpp (LGPL-2.1-or-later). Reads a schedule in batches, in C99.
 *
 *   cargo build --release
 *   cc -Iinclude examples/c/schedule.c -Ltarget/release -lzaf_mpp \
 *      -Wl,-rpath,target/release -o schedule
 *   ./schedule schedule.xer
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "zaf_mpp.h"

/* A real program would read each text with a JSON library, such as cJSON or
 * yyjson. To need none, this example only looks for keys. That is safe for
 * these few: a quote inside a JSON string is always written as \", so
 * "title": with its quotes can only be a key. */
static const char *value_of(const char *json, const char *key) {
    const char *found = strstr(json, key);
    return found == NULL ? NULL : found + strlen(key);
}

/* Prints a JSON string, or "(no name)" for null. Of the escapes it knows \"
 * and \\, and prints others as they are. */
static void print_string(const char *json) {
    if (json == NULL || *json != '"') {
        puts("(no name)");
        return;
    }
    for (json++; *json != '"' && *json != '\0'; json++) {
        if (json[0] == '\\' && (json[1] == '"' || json[1] == '\\')) json++;
        putchar(*json);
    }
    putchar('\n');
}

static uint8_t *read_file(const char *path, size_t *len) {
    FILE *file = fopen(path, "rb");
    if (file == NULL) return NULL;
    uint8_t *bytes = NULL;
    long size;
    if (fseek(file, 0, SEEK_END) == 0 && (size = ftell(file)) >= 0) {
        rewind(file);
        bytes = malloc((size_t)size + 1); /* never 0 bytes */
        if (bytes != NULL) *len = fread(bytes, 1, (size_t)size, file);
    }
    fclose(file);
    return bytes;
}

int main(int argc, char **argv) {
    if (argc != 2) {
        fprintf(stderr, "usage: schedule SCHEDULE\n");
        return 2;
    }
    if (zaf_mpp_abi_version() != ZAF_MPP_ABI_VERSION) {
        fprintf(stderr, "the library has another interface version\n");
        return 2;
    }
    size_t len = 0;
    uint8_t *bytes = read_file(argv[1], &len);
    if (bytes == NULL) {
        fprintf(stderr, "cannot read %s\n", argv[1]);
        return 2;
    }

    /* Flags 0: every field is there, so each task has its "name". */
    zaf_mpp_stream *stream = zaf_mpp_stream_open(bytes, len, 0);
    free(bytes); /* the stream does not need the file any more */

    int first = 1, failed = 0;
    unsigned long tasks = 0, printed = 0;
    char *text;
    while ((text = zaf_mpp_stream_next(stream)) != NULL) {
        if (strncmp(text, "{\"error\":", 9) == 0) {
            fprintf(stderr, "%s\n", text);
            failed = 1;
        } else {
            if (first) {
                /* Only the first batch has the counts and the properties. */
                const char *counts = value_of(text, "\"counts\":");
                const char *count = counts ? value_of(counts, "\"tasks\":") : NULL;
                if (count != NULL) tasks = strtoul(count, NULL, 10);
                printf("Project: ");
                print_string(value_of(text, "\"title\":"));
                first = 0;
            }
            const char *task = value_of(text, "\"tasks\":[");
            while (printed < 5 && printed < tasks && task != NULL &&
                   (task = value_of(task, "{\"unique_id\":")) != NULL) {
                const char *id = value_of(task, "\"id\":");
                if (id == NULL) break;
                printf("%ld: ", strtol(id, NULL, 10));
                print_string(value_of(id, "\"name\":"));
                printed++;
            }
        }
        zaf_mpp_free_string(text);
    }
    zaf_mpp_stream_close(stream);
    if (!failed) printf("Tasks: %lu\n", tasks);
    return failed;
}
